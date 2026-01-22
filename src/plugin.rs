use serde::{Deserialize, Serialize};

/// Represents an installed plugin with its metadata
#[derive(Debug, Clone)]
pub struct InstalledPlugin {
    /// The plugin name (from custom_commands.NAME)
    pub name: String,
    /// Human-readable description of the plugin
    pub description: Option<String>,
    /// Source URL where the plugin was installed from (if tracked)
    pub source: Option<String>,
    /// Plugin version
    pub version: Option<String>,
    /// The key binding for the command
    pub key: Option<Vec<String>>,
    /// The Lua code for the plugin
    pub lua: Option<String>,
}

/// Plugin metadata parsed from a plugin TOML file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginCommand {
    pub key: Option<Vec<String>>,
    pub lua: String,
}

/// Metadata from the [plugin] section of a plugin TOML file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginMeta {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
}

/// Marker comment format for tracking plugin sources
pub const PLUGIN_MARKER_PREFIX: &str = "# jjui-pm:";

/// Parse a marker comment to extract plugin name, version, and source
pub fn parse_marker(comment: &str) -> Option<(String, Option<String>, Option<String>)> {
    let comment = comment.trim();
    if !comment.starts_with(PLUGIN_MARKER_PREFIX) {
        return None;
    }

    let rest = comment.strip_prefix(PLUGIN_MARKER_PREFIX)?.trim();

    // Format: "name@version from source-url" or "name from source-url" or "name@version" or "name"
    let (name_part, source) = if let Some((np, src)) = rest.split_once(" from ") {
        (np.trim(), Some(src.trim().to_string()))
    } else {
        (rest, None)
    };

    // Split name_part on '@' for version
    if let Some((name, version)) = name_part.split_once('@') {
        Some((name.to_string(), Some(version.to_string()), source))
    } else {
        Some((name_part.to_string(), None, source))
    }
}

/// Generate a marker comment for a plugin
pub fn make_marker(name: &str, version: Option<&str>, source: Option<&str>) -> String {
    let name_ver = match version {
        Some(v) => format!("{}@{}", name, v),
        None => name.to_string(),
    };
    match source {
        Some(src) => format!("{} {} from {}", PLUGIN_MARKER_PREFIX, name_ver, src),
        None => format!("{} {}", PLUGIN_MARKER_PREFIX, name_ver),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_marker_with_source() {
        let marker = "# jjui-pm: commit_feat from https://github.com/user/repo/file.toml";
        let result = parse_marker(marker);
        assert_eq!(
            result,
            Some((
                "commit_feat".to_string(),
                None,
                Some("https://github.com/user/repo/file.toml".to_string())
            ))
        );
    }

    #[test]
    fn test_parse_marker_without_source() {
        let marker = "# jjui-pm: commit_feat";
        let result = parse_marker(marker);
        assert_eq!(result, Some(("commit_feat".to_string(), None, None)));
    }

    #[test]
    fn test_parse_marker_invalid() {
        let marker = "# some other comment";
        let result = parse_marker(marker);
        assert_eq!(result, None);
    }

    #[test]
    fn test_parse_marker_with_version_and_source() {
        let marker = "# jjui-pm: commit_feat@1.2.0 from https://example.com/plugin.toml";
        let result = parse_marker(marker);
        assert_eq!(
            result,
            Some((
                "commit_feat".to_string(),
                Some("1.2.0".to_string()),
                Some("https://example.com/plugin.toml".to_string())
            ))
        );
    }

    #[test]
    fn test_parse_marker_with_version_no_source() {
        let marker = "# jjui-pm: commit_feat@1.0.0";
        let result = parse_marker(marker);
        assert_eq!(
            result,
            Some((
                "commit_feat".to_string(),
                Some("1.0.0".to_string()),
                None
            ))
        );
    }

    #[test]
    fn test_make_marker_with_source() {
        let marker = make_marker("commit_feat", None, Some("https://example.com/plugin.toml"));
        assert_eq!(
            marker,
            "# jjui-pm: commit_feat from https://example.com/plugin.toml"
        );
    }

    #[test]
    fn test_make_marker_without_source() {
        let marker = make_marker("commit_feat", None, None);
        assert_eq!(marker, "# jjui-pm: commit_feat");
    }

    #[test]
    fn test_make_marker_with_version_and_source() {
        let marker = make_marker(
            "commit_feat",
            Some("1.2.0"),
            Some("https://example.com/plugin.toml"),
        );
        assert_eq!(
            marker,
            "# jjui-pm: commit_feat@1.2.0 from https://example.com/plugin.toml"
        );
    }

    #[test]
    fn test_make_marker_with_version_no_source() {
        let marker = make_marker("commit_feat", Some("1.0.0"), None);
        assert_eq!(marker, "# jjui-pm: commit_feat@1.0.0");
    }
}
