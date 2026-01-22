use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use crate::plugin::{InstalledPlugin, PluginMeta};

/// A registered GitHub repository used as a plugin source
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSource {
    pub url: String,
    pub owner: String,
    pub repo: String,
    pub added_at: DateTime<Utc>,
}

/// Registry metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryMeta {
    pub version: String,
}

impl Default for RegistryMeta {
    fn default() -> Self {
        Self {
            version: "2".to_string(),
        }
    }
}

/// A single command within a plugin version
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginCommand {
    pub description: Option<String>,
    pub key: Option<Vec<String>>,
    pub lua: String,
}

/// A versioned snapshot of a plugin
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginVersion {
    pub added_at: DateTime<Utc>,
    pub commands: HashMap<String, PluginCommand>,
}

/// A plugin entry in the registry (v2 format)
/// Groups multiple commands under a single plugin with version history
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryPlugin {
    /// The plugin name (either from [plugin] section or command name for standalone)
    pub name: String,
    /// Human-readable description
    pub description: Option<String>,
    /// Source URL where the plugin was fetched from
    pub source: Option<String>,
    /// Whether the plugin is currently installed in config
    pub installed: bool,
    /// The currently active version
    pub active_version: String,
    /// Version history: version string -> PluginVersion
    pub versions: HashMap<String, PluginVersion>,
}

/// The plugin registry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registry {
    pub meta: RegistryMeta,
    #[serde(default)]
    pub plugins: HashMap<String, RegistryPlugin>,
    #[serde(default)]
    pub repos: HashMap<String, RepoSource>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            meta: RegistryMeta::default(),
            plugins: HashMap::new(),
            repos: HashMap::new(),
        }
    }
}

/// Get the default path to the registry file
pub fn default_registry_path() -> Result<PathBuf> {
    let config_dir = dirs::config_dir().context("Could not determine config directory")?;
    Ok(config_dir.join("jjui").join("registry.toml"))
}

// --- V1 structures for migration ---

#[derive(Debug, Clone, Deserialize)]
struct V1RegistryPlugin {
    name: String,
    description: Option<String>,
    source: Option<String>,
    version: Option<String>,
    key: Option<Vec<String>>,
    lua: String,
    installed: bool,
    added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
struct V1Registry {
    meta: RegistryMeta,
    #[serde(default)]
    plugins: HashMap<String, V1RegistryPlugin>,
}

/// Migrate a v1 registry to v2 format
/// Groups commands that share a source into a single plugin
fn migrate_v1_to_v2(v1: V1Registry) -> Registry {
    // Group v1 plugins by source URL to detect multi-command plugins
    let mut by_source: HashMap<Option<String>, Vec<&V1RegistryPlugin>> = HashMap::new();
    for plugin in v1.plugins.values() {
        by_source
            .entry(plugin.source.clone())
            .or_default()
            .push(plugin);
    }

    let mut v2_plugins: HashMap<String, RegistryPlugin> = HashMap::new();

    for (_source, group) in by_source {
        if group.len() > 1 && group[0].source.is_some() {
            // Multiple commands sharing a source -> group them as one plugin
            // Use the source URL stem as the plugin name
            let source = group[0].source.as_ref().unwrap();
            let plugin_name = source
                .rsplit('/')
                .next()
                .unwrap_or("unknown")
                .trim_end_matches(".toml")
                .trim_end_matches("-config")
                .trim_end_matches("-plugin")
                .to_string();

            let mut commands = HashMap::new();
            let mut any_installed = false;
            let mut earliest_added = group[0].added_at;

            for p in &group {
                commands.insert(
                    p.name.clone(),
                    PluginCommand {
                        description: p.description.clone(),
                        key: p.key.clone(),
                        lua: p.lua.clone(),
                    },
                );
                if p.installed {
                    any_installed = true;
                }
                if p.added_at < earliest_added {
                    earliest_added = p.added_at;
                }
            }

            let version = group[0]
                .version
                .clone()
                .unwrap_or_else(|| "0.0.0".to_string());
            let mut versions = HashMap::new();
            versions.insert(
                version.clone(),
                PluginVersion {
                    added_at: earliest_added,
                    commands,
                },
            );

            v2_plugins.insert(
                plugin_name.clone(),
                RegistryPlugin {
                    name: plugin_name,
                    description: group[0].description.clone(),
                    source: group[0].source.clone(),
                    installed: any_installed,
                    active_version: version,
                    versions,
                },
            );
        } else {
            // Standalone commands (no source, or single command per source)
            for p in group {
                let version = p.version.clone().unwrap_or_else(|| "0.0.0".to_string());
                let mut commands = HashMap::new();
                commands.insert(
                    p.name.clone(),
                    PluginCommand {
                        description: p.description.clone(),
                        key: p.key.clone(),
                        lua: p.lua.clone(),
                    },
                );
                let mut versions = HashMap::new();
                versions.insert(
                    version.clone(),
                    PluginVersion {
                        added_at: p.added_at,
                        commands,
                    },
                );

                v2_plugins.insert(
                    p.name.clone(),
                    RegistryPlugin {
                        name: p.name.clone(),
                        description: p.description.clone(),
                        source: p.source.clone(),
                        installed: p.installed,
                        active_version: version,
                        versions,
                    },
                );
            }
        }
    }

    Registry {
        meta: RegistryMeta {
            version: "2".to_string(),
        },
        plugins: v2_plugins,
        repos: HashMap::new(),
    }
}

/// Read the registry from disk
/// If override_path is provided, use that instead of the default path
pub fn read_registry(override_path: Option<&PathBuf>) -> Result<Registry> {
    let path = match override_path {
        Some(p) => p.clone(),
        None => default_registry_path()?,
    };
    if !path.exists() {
        return Ok(Registry::default());
    }
    let content = fs::read_to_string(&path)
        .with_context(|| format!("Failed to read registry file: {}", path.display()))?;

    // Check version to determine format
    // Try to extract just the meta version first
    if let Ok(v1) = toml::from_str::<V1Registry>(&content) {
        if v1.meta.version == "1" {
            // Migrate v1 to v2
            let v2 = migrate_v1_to_v2(v1);
            // Write the migrated registry back
            write_registry(override_path, &v2)?;
            return Ok(v2);
        }
    }

    let registry: Registry =
        toml::from_str(&content).with_context(|| "Failed to parse registry TOML")?;
    Ok(registry)
}

/// Write the registry to disk
/// If override_path is provided, use that instead of the default path
pub fn write_registry(override_path: Option<&PathBuf>, registry: &Registry) -> Result<()> {
    let path = match override_path {
        Some(p) => p.clone(),
        None => default_registry_path()?,
    };

    // Ensure parent directory exists
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create config directory: {}", parent.display()))?;
    }

    let content =
        toml::to_string_pretty(registry).with_context(|| "Failed to serialize registry")?;
    fs::write(&path, content)
        .with_context(|| format!("Failed to write registry file: {}", path.display()))?;
    Ok(())
}

/// Add a plugin to the registry with grouped commands
/// If the plugin already exists, adds a new version (or updates commands for existing version)
pub fn add_to_registry(
    registry: &mut Registry,
    plugin_name: &str,
    description: Option<String>,
    source: Option<String>,
    version: String,
    commands: HashMap<String, PluginCommand>,
    installed: bool,
) {
    if let Some(existing) = registry.plugins.get_mut(plugin_name) {
        // Plugin exists, add/update version
        existing.versions.insert(
            version.clone(),
            PluginVersion {
                added_at: Utc::now(),
                commands,
            },
        );
        existing.active_version = version;
        existing.installed = installed;
        if description.is_some() {
            existing.description = description;
        }
        if source.is_some() {
            existing.source = source;
        }
    } else {
        // New plugin
        let mut versions = HashMap::new();
        versions.insert(
            version.clone(),
            PluginVersion {
                added_at: Utc::now(),
                commands,
            },
        );

        let plugin = RegistryPlugin {
            name: plugin_name.to_string(),
            description,
            source,
            installed,
            active_version: version,
            versions,
        };
        registry.plugins.insert(plugin_name.to_string(), plugin);
    }
}

/// Add a single standalone command as its own plugin in the registry
pub fn add_standalone_to_registry(
    registry: &mut Registry,
    name: &str,
    description: Option<String>,
    source: Option<String>,
    version: Option<String>,
    key: Option<Vec<String>>,
    lua: String,
    installed: bool,
) {
    let ver = version.unwrap_or_else(|| "0.0.0".to_string());
    let mut commands = HashMap::new();
    commands.insert(
        name.to_string(),
        PluginCommand {
            description: description.clone(),
            key,
            lua,
        },
    );
    add_to_registry(registry, name, description, source, ver, commands, installed);
}

/// Mark a plugin as installed in the registry
pub fn mark_installed(registry: &mut Registry, name: &str) -> Result<()> {
    let plugin = registry
        .plugins
        .get_mut(name)
        .with_context(|| format!("Plugin '{}' not found in registry", name))?;
    plugin.installed = true;
    Ok(())
}

/// Mark a plugin as uninstalled in the registry
pub fn mark_uninstalled(registry: &mut Registry, name: &str) -> Result<()> {
    let plugin = registry
        .plugins
        .get_mut(name)
        .with_context(|| format!("Plugin '{}' not found in registry", name))?;
    plugin.installed = false;
    Ok(())
}

/// Remove a plugin from the registry entirely
pub fn remove_from_registry(registry: &mut Registry, name: &str) -> Result<()> {
    registry
        .plugins
        .remove(name)
        .with_context(|| format!("Plugin '{}' not found in registry", name))?;
    Ok(())
}

/// Add a repo source to the registry
pub fn add_repo(registry: &mut Registry, key: &str, source: RepoSource) {
    registry.repos.insert(key.to_string(), source);
}

/// Remove a repo source from the registry
pub fn remove_repo(registry: &mut Registry, key: &str) -> Result<()> {
    registry
        .repos
        .remove(key)
        .with_context(|| format!("Repo '{}' not found in registry", key))?;
    Ok(())
}

/// List all registered repo sources, sorted by key
pub fn list_repos(registry: &Registry) -> Vec<(&String, &RepoSource)> {
    let mut repos: Vec<_> = registry.repos.iter().collect();
    repos.sort_by(|a, b| a.0.cmp(b.0));
    repos
}

/// Get a plugin from the registry
pub fn get_plugin<'a>(registry: &'a Registry, name: &str) -> Option<&'a RegistryPlugin> {
    registry.plugins.get(name)
}

/// Get the active version's commands for a plugin
pub fn get_active_commands(plugin: &RegistryPlugin) -> Option<&HashMap<String, PluginCommand>> {
    plugin
        .versions
        .get(&plugin.active_version)
        .map(|v| &v.commands)
}

/// List all plugins in the registry
pub fn list_registry_plugins(registry: &Registry) -> Vec<&RegistryPlugin> {
    let mut plugins: Vec<_> = registry.plugins.values().collect();
    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    plugins
}

/// List installed plugins from the registry
pub fn list_installed_plugins(registry: &Registry) -> Vec<&RegistryPlugin> {
    let mut plugins: Vec<_> = registry
        .plugins
        .values()
        .filter(|p| p.installed)
        .collect();
    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    plugins
}

/// List available (not installed) plugins from the registry
pub fn list_available_plugins(registry: &Registry) -> Vec<&RegistryPlugin> {
    let mut plugins: Vec<_> = registry
        .plugins
        .values()
        .filter(|p| !p.installed)
        .collect();
    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    plugins
}

/// Rollback a plugin to a previous version
pub fn rollback(registry: &mut Registry, name: &str, version: &str) -> Result<()> {
    let plugin = registry
        .plugins
        .get_mut(name)
        .with_context(|| format!("Plugin '{}' not found in registry", name))?;

    if !plugin.versions.contains_key(version) {
        let available: Vec<&String> = plugin.versions.keys().collect();
        anyhow::bail!(
            "Version '{}' not found for plugin '{}'. Available versions: {:?}",
            version,
            name,
            available
        );
    }

    plugin.active_version = version.to_string();
    Ok(())
}

/// Migrate existing config plugins to registry
/// This is called on first run to populate the registry from existing config
pub fn migrate_from_config(registry: &mut Registry, plugins: &[InstalledPlugin]) {
    for plugin in plugins {
        // Find if this command belongs to an existing grouped plugin
        let existing_plugin = registry.plugins.values().find(|p| {
            p.versions.values().any(|v| v.commands.contains_key(&plugin.name))
        });

        if let Some(existing) = existing_plugin {
            // Plugin command already in registry via a grouped plugin, mark installed
            let name = existing.name.clone();
            if let Some(p) = registry.plugins.get_mut(&name) {
                p.installed = true;
            }
        } else if !registry.plugins.contains_key(&plugin.name) {
            // New standalone plugin
            add_standalone_to_registry(
                registry,
                &plugin.name,
                plugin.description.clone(),
                plugin.source.clone(),
                plugin.version.clone(),
                plugin.key.clone(),
                plugin.lua.clone().unwrap_or_default(),
                true,
            );
        } else {
            // Plugin exists by name, just mark as installed
            if let Some(existing) = registry.plugins.get_mut(&plugin.name) {
                existing.installed = true;
            }
        }
    }
}

/// Get the metadata needed to reconstruct a plugin's [plugin] section
#[allow(dead_code)]
pub fn get_plugin_meta(plugin: &RegistryPlugin) -> Option<PluginMeta> {
    // Only return meta for multi-command plugins (not standalone)
    let commands = get_active_commands(plugin)?;
    if commands.len() <= 1 {
        // Check if the single command name matches the plugin name
        if let Some(cmd_name) = commands.keys().next() {
            if cmd_name == &plugin.name {
                return None; // standalone
            }
        }
    }
    Some(PluginMeta {
        name: plugin.name.clone(),
        version: plugin.active_version.clone(),
        description: plugin.description.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_default() {
        let registry = Registry::default();
        assert_eq!(registry.meta.version, "2");
        assert!(registry.plugins.is_empty());
    }

    #[test]
    fn test_add_to_registry() {
        let mut registry = Registry::default();
        let mut commands = HashMap::new();
        commands.insert(
            "test_cmd".to_string(),
            PluginCommand {
                description: Some("Test description".to_string()),
                key: Some(vec!["t".to_string(), "p".to_string()]),
                lua: "print('hello')".to_string(),
            },
        );
        add_to_registry(
            &mut registry,
            "test_plugin",
            Some("Test description".to_string()),
            Some("https://example.com".to_string()),
            "1.0.0".to_string(),
            commands,
            true,
        );

        assert_eq!(registry.plugins.len(), 1);
        let plugin = registry.plugins.get("test_plugin").unwrap();
        assert_eq!(plugin.name, "test_plugin");
        assert_eq!(plugin.description, Some("Test description".to_string()));
        assert_eq!(plugin.active_version, "1.0.0");
        assert!(plugin.installed);
        assert!(plugin.versions.contains_key("1.0.0"));
        assert_eq!(plugin.versions["1.0.0"].commands.len(), 1);
    }

    #[test]
    fn test_add_standalone_to_registry() {
        let mut registry = Registry::default();
        add_standalone_to_registry(
            &mut registry,
            "test_plugin",
            Some("Test description".to_string()),
            Some("https://example.com".to_string()),
            Some("1.0.0".to_string()),
            Some(vec!["t".to_string(), "p".to_string()]),
            "print('hello')".to_string(),
            true,
        );

        assert_eq!(registry.plugins.len(), 1);
        let plugin = registry.plugins.get("test_plugin").unwrap();
        assert_eq!(plugin.name, "test_plugin");
        assert_eq!(plugin.active_version, "1.0.0");
        assert!(plugin.installed);
    }

    #[test]
    fn test_add_new_version() {
        let mut registry = Registry::default();
        let mut commands_v1 = HashMap::new();
        commands_v1.insert(
            "cmd1".to_string(),
            PluginCommand {
                description: Some("v1 cmd".to_string()),
                key: Some(vec!["a".to_string()]),
                lua: "v1".to_string(),
            },
        );
        add_to_registry(
            &mut registry,
            "my_plugin",
            Some("My plugin".to_string()),
            None,
            "1.0.0".to_string(),
            commands_v1,
            true,
        );

        let mut commands_v2 = HashMap::new();
        commands_v2.insert(
            "cmd1".to_string(),
            PluginCommand {
                description: Some("v2 cmd".to_string()),
                key: Some(vec!["a".to_string()]),
                lua: "v2".to_string(),
            },
        );
        add_to_registry(
            &mut registry,
            "my_plugin",
            None,
            None,
            "2.0.0".to_string(),
            commands_v2,
            true,
        );

        let plugin = registry.plugins.get("my_plugin").unwrap();
        assert_eq!(plugin.active_version, "2.0.0");
        assert_eq!(plugin.versions.len(), 2);
        assert!(plugin.versions.contains_key("1.0.0"));
        assert!(plugin.versions.contains_key("2.0.0"));
    }

    #[test]
    fn test_mark_installed_uninstalled() {
        let mut registry = Registry::default();
        add_standalone_to_registry(
            &mut registry,
            "test_plugin",
            None,
            None,
            None,
            None,
            "print('hello')".to_string(),
            true,
        );

        mark_uninstalled(&mut registry, "test_plugin").unwrap();
        assert!(!registry.plugins.get("test_plugin").unwrap().installed);

        mark_installed(&mut registry, "test_plugin").unwrap();
        assert!(registry.plugins.get("test_plugin").unwrap().installed);
    }

    #[test]
    fn test_list_plugins() {
        let mut registry = Registry::default();
        add_standalone_to_registry(
            &mut registry,
            "installed_plugin",
            None,
            None,
            None,
            None,
            "lua1".to_string(),
            true,
        );
        add_standalone_to_registry(
            &mut registry,
            "available_plugin",
            None,
            None,
            None,
            None,
            "lua2".to_string(),
            false,
        );

        let all = list_registry_plugins(&registry);
        assert_eq!(all.len(), 2);

        let installed = list_installed_plugins(&registry);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].name, "installed_plugin");

        let available = list_available_plugins(&registry);
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].name, "available_plugin");
    }

    #[test]
    fn test_rollback() {
        let mut registry = Registry::default();
        let mut commands_v1 = HashMap::new();
        commands_v1.insert(
            "cmd1".to_string(),
            PluginCommand {
                description: None,
                key: None,
                lua: "v1".to_string(),
            },
        );
        add_to_registry(
            &mut registry,
            "my_plugin",
            None,
            None,
            "1.0.0".to_string(),
            commands_v1,
            true,
        );

        let mut commands_v2 = HashMap::new();
        commands_v2.insert(
            "cmd1".to_string(),
            PluginCommand {
                description: None,
                key: None,
                lua: "v2".to_string(),
            },
        );
        add_to_registry(
            &mut registry,
            "my_plugin",
            None,
            None,
            "2.0.0".to_string(),
            commands_v2,
            true,
        );

        assert_eq!(
            registry.plugins.get("my_plugin").unwrap().active_version,
            "2.0.0"
        );

        rollback(&mut registry, "my_plugin", "1.0.0").unwrap();
        assert_eq!(
            registry.plugins.get("my_plugin").unwrap().active_version,
            "1.0.0"
        );
    }

    #[test]
    fn test_rollback_nonexistent_version() {
        let mut registry = Registry::default();
        add_standalone_to_registry(
            &mut registry,
            "my_plugin",
            None,
            None,
            Some("1.0.0".to_string()),
            None,
            "lua".to_string(),
            true,
        );

        let result = rollback(&mut registry, "my_plugin", "9.9.9");
        assert!(result.is_err());
    }

    #[test]
    fn test_v1_migration() {
        let v1 = V1Registry {
            meta: RegistryMeta {
                version: "1".to_string(),
            },
            plugins: {
                let mut map = HashMap::new();
                map.insert(
                    "commit_feat".to_string(),
                    V1RegistryPlugin {
                        name: "commit_feat".to_string(),
                        description: Some("feat command".to_string()),
                        source: Some("https://example.com/conventional-commit-config.toml".to_string()),
                        version: Some("1.0.0".to_string()),
                        key: Some(vec!["C".to_string(), "f".to_string()]),
                        lua: "feat lua".to_string(),
                        installed: true,
                        added_at: Utc::now(),
                    },
                );
                map.insert(
                    "commit_fix".to_string(),
                    V1RegistryPlugin {
                        name: "commit_fix".to_string(),
                        description: Some("fix command".to_string()),
                        source: Some("https://example.com/conventional-commit-config.toml".to_string()),
                        version: Some("1.0.0".to_string()),
                        key: Some(vec!["C".to_string(), "x".to_string()]),
                        lua: "fix lua".to_string(),
                        installed: true,
                        added_at: Utc::now(),
                    },
                );
                map
            },
        };

        let v2 = migrate_v1_to_v2(v1);
        assert_eq!(v2.meta.version, "2");
        // Both commands should be grouped under "conventional-commit"
        assert_eq!(v2.plugins.len(), 1);
        let plugin = v2.plugins.get("conventional-commit").unwrap();
        assert_eq!(plugin.active_version, "1.0.0");
        assert!(plugin.installed);
        let commands = get_active_commands(plugin).unwrap();
        assert_eq!(commands.len(), 2);
        assert!(commands.contains_key("commit_feat"));
        assert!(commands.contains_key("commit_fix"));
    }

    #[test]
    fn test_add_repo() {
        let mut registry = Registry::default();
        let source = RepoSource {
            url: "https://github.com/owner/repo".to_string(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            added_at: Utc::now(),
        };
        add_repo(&mut registry, "owner/repo", source);

        assert_eq!(registry.repos.len(), 1);
        let repo = registry.repos.get("owner/repo").unwrap();
        assert_eq!(repo.owner, "owner");
        assert_eq!(repo.repo, "repo");
        assert_eq!(repo.url, "https://github.com/owner/repo");
    }

    #[test]
    fn test_remove_repo() {
        let mut registry = Registry::default();
        let source = RepoSource {
            url: "https://github.com/owner/repo".to_string(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            added_at: Utc::now(),
        };
        add_repo(&mut registry, "owner/repo", source);

        remove_repo(&mut registry, "owner/repo").unwrap();
        assert!(registry.repos.is_empty());
    }

    #[test]
    fn test_remove_repo_not_found() {
        let mut registry = Registry::default();
        let result = remove_repo(&mut registry, "nonexistent/repo");
        assert!(result.is_err());
    }

    #[test]
    fn test_list_repos() {
        let mut registry = Registry::default();
        add_repo(
            &mut registry,
            "b/repo",
            RepoSource {
                url: "https://github.com/b/repo".to_string(),
                owner: "b".to_string(),
                repo: "repo".to_string(),
                added_at: Utc::now(),
            },
        );
        add_repo(
            &mut registry,
            "a/repo",
            RepoSource {
                url: "https://github.com/a/repo".to_string(),
                owner: "a".to_string(),
                repo: "repo".to_string(),
                added_at: Utc::now(),
            },
        );

        let repos = list_repos(&registry);
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].0, "a/repo");
        assert_eq!(repos[1].0, "b/repo");
    }
}
