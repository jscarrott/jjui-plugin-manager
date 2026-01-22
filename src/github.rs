use anyhow::{Context, Result};
use serde::Deserialize;

/// Represents a file in a GitHub repository
#[derive(Debug, Deserialize)]
pub struct GitHubFile {
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub file_type: String,
    pub html_url: Option<String>,
    pub download_url: Option<String>,
}

/// A plugin fetched from a GitHub repository
#[derive(Debug)]
pub struct FetchedPlugin {
    /// The raw TOML content of the plugin file
    pub content: String,
    /// The GitHub page URL for the file (e.g. https://github.com/owner/repo/blob/main/file.toml)
    pub source_url: String,
    /// The filename (e.g. "conventional-commit-config.toml")
    pub filename: String,
}

/// Check if a URL is a raw GitHub content URL
pub fn is_raw_github_url(url: &str) -> bool {
    url.contains("raw.githubusercontent.com") || url.contains("/raw/")
}

/// Check if a URL is a GitHub repository URL
pub fn is_github_repo_url(url: &str) -> bool {
    url.starts_with("https://github.com/") && !url.contains("/blob/") && !url.contains("/raw/")
}

/// Convert a GitHub blob URL to a raw URL
pub fn to_raw_url(url: &str) -> String {
    if is_raw_github_url(url) {
        return url.to_string();
    }

    // Convert github.com/user/repo/blob/branch/path to raw.githubusercontent.com/user/repo/branch/path
    if url.contains("/blob/") {
        return url
            .replace("github.com", "raw.githubusercontent.com")
            .replace("/blob/", "/");
    }

    url.to_string()
}

/// Fetch content from a URL
pub fn fetch_url(url: &str) -> Result<String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("jjui-pm/0.1.0")
        .build()
        .context("Failed to create HTTP client")?;

    let response = client
        .get(url)
        .send()
        .with_context(|| format!("Failed to fetch URL: {}", url))?;

    if !response.status().is_success() {
        anyhow::bail!(
            "HTTP error {}: {}",
            response.status(),
            response.status().canonical_reason().unwrap_or("Unknown")
        );
    }

    response
        .text()
        .with_context(|| format!("Failed to read response from: {}", url))
}

/// Parse a GitHub repo URL to extract owner and repo name
fn parse_github_repo_url(url: &str) -> Result<(String, String)> {
    // URL format: https://github.com/owner/repo or https://github.com/owner/repo/
    let url = url.trim_end_matches('/');
    let parts: Vec<&str> = url.split('/').collect();

    if parts.len() < 5 {
        anyhow::bail!("Invalid GitHub repo URL: {}", url);
    }

    let owner = parts[3].to_string();
    let repo = parts[4].trim_end_matches(".git").to_string();

    Ok((owner, repo))
}

/// List available .toml plugin files in a GitHub repository
pub fn list_repo_plugins(repo_url: &str) -> Result<Vec<GitHubFile>> {
    let (owner, repo) = parse_github_repo_url(repo_url)?;

    // Use GitHub API to list repository contents
    let api_url = format!("https://api.github.com/repos/{}/{}/contents", owner, repo);

    let client = reqwest::blocking::Client::builder()
        .user_agent("jjui-pm/0.1.0")
        .build()
        .context("Failed to create HTTP client")?;

    let response = client
        .get(&api_url)
        .send()
        .with_context(|| format!("Failed to fetch repo contents: {}", api_url))?;

    if !response.status().is_success() {
        anyhow::bail!(
            "GitHub API error {}: {}",
            response.status(),
            response.status().canonical_reason().unwrap_or("Unknown")
        );
    }

    let files: Vec<GitHubFile> = response
        .json()
        .context("Failed to parse GitHub API response")?;

    // Filter for .toml files that look like plugin configs
    let plugin_files: Vec<GitHubFile> = files
        .into_iter()
        .filter(|f| {
            f.file_type == "file"
                && f.name.ends_with(".toml")
                && (f.name.contains("config") || f.name.contains("plugin"))
        })
        .collect();

    Ok(plugin_files)
}

/// Resolve a repo input (either "owner/repo" shorthand or a full GitHub URL)
/// Returns (canonical_url, owner, repo)
pub fn resolve_repo_input(input: &str) -> Result<(String, String, String)> {
    let input = input.trim().trim_end_matches('/').trim_end_matches(".git");

    if input.starts_with("https://github.com/") || input.starts_with("http://github.com/") {
        let (owner, repo) = parse_github_repo_url(input)?;
        let url = format!("https://github.com/{}/{}", owner, repo);
        Ok((url, owner, repo))
    } else if input.contains('/') && !input.contains(':') {
        // Shorthand: owner/repo
        let parts: Vec<&str> = input.splitn(2, '/').collect();
        if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
            anyhow::bail!(
                "Invalid repo shorthand '{}'. Expected format: owner/repo",
                input
            );
        }
        let owner = parts[0].to_string();
        let repo = parts[1].to_string();
        let url = format!("https://github.com/{}/{}", owner, repo);
        Ok((url, owner, repo))
    } else {
        anyhow::bail!(
            "Invalid repo source '{}'. Use owner/repo or https://github.com/owner/repo",
            input
        );
    }
}

/// Fetch all plugin files from a GitHub repository, returning their parsed content
pub fn fetch_and_parse_repo_plugins(repo_url: &str) -> Result<Vec<FetchedPlugin>> {
    let files = list_repo_plugins(repo_url)?;

    let mut plugins = Vec::new();

    for file in files {
        let Some(download_url) = file.download_url else {
            continue;
        };

        // Use html_url as the source URL for display/tracking, fall back to download_url
        let source_url = file.html_url.unwrap_or_else(|| download_url.clone());

        match fetch_url(&download_url) {
            Ok(content) => {
                plugins.push(FetchedPlugin {
                    content,
                    source_url,
                    filename: file.name,
                });
            }
            Err(e) => {
                eprintln!("Warning: failed to fetch {}: {}", file.name, e);
            }
        }
    }

    Ok(plugins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_raw_github_url() {
        assert!(is_raw_github_url(
            "https://raw.githubusercontent.com/user/repo/main/file.toml"
        ));
        assert!(!is_raw_github_url("https://github.com/user/repo"));
    }

    #[test]
    fn test_to_raw_url() {
        let blob_url = "https://github.com/user/repo/blob/main/file.toml";
        let expected = "https://raw.githubusercontent.com/user/repo/main/file.toml";
        assert_eq!(to_raw_url(blob_url), expected);
    }

    #[test]
    fn test_parse_github_repo_url() {
        let url = "https://github.com/owner/repo";
        let (owner, repo) = parse_github_repo_url(url).unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_resolve_repo_input_shorthand() {
        let (url, owner, repo) = resolve_repo_input("johns-codes/jjui-plugins").unwrap();
        assert_eq!(url, "https://github.com/johns-codes/jjui-plugins");
        assert_eq!(owner, "johns-codes");
        assert_eq!(repo, "jjui-plugins");
    }

    #[test]
    fn test_resolve_repo_input_full_url() {
        let (url, owner, repo) =
            resolve_repo_input("https://github.com/johns-codes/jjui-plugins").unwrap();
        assert_eq!(url, "https://github.com/johns-codes/jjui-plugins");
        assert_eq!(owner, "johns-codes");
        assert_eq!(repo, "jjui-plugins");
    }

    #[test]
    fn test_resolve_repo_input_trailing_slash() {
        let (url, owner, repo) =
            resolve_repo_input("https://github.com/owner/repo/").unwrap();
        assert_eq!(url, "https://github.com/owner/repo");
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_resolve_repo_input_git_suffix() {
        let (url, owner, repo) =
            resolve_repo_input("https://github.com/jscarrott/jjui-scripts.git").unwrap();
        assert_eq!(url, "https://github.com/jscarrott/jjui-scripts");
        assert_eq!(owner, "jscarrott");
        assert_eq!(repo, "jjui-scripts");
    }

    #[test]
    fn test_resolve_repo_input_invalid() {
        assert!(resolve_repo_input("just-a-name").is_err());
        assert!(resolve_repo_input("").is_err());
        assert!(resolve_repo_input("/repo").is_err());
    }
}
