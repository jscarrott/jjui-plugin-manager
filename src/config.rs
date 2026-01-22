use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;
use toml_edit::{DocumentMut, Item, Table};

use crate::plugin::{make_marker, parse_marker, InstalledPlugin, PluginMeta, PLUGIN_MARKER_PREFIX};

/// Get the default path to the jjui config file
pub fn default_config_path() -> Result<PathBuf> {
    let config_dir = dirs::config_dir().context("Could not determine config directory")?;
    Ok(config_dir.join("jjui").join("config.toml"))
}

/// Read and parse the config file, returning the document
/// If override_path is provided, use that instead of the default path
pub fn read_config(override_path: Option<&PathBuf>) -> Result<(PathBuf, String)> {
    let path = match override_path {
        Some(p) => p.clone(),
        None => default_config_path()?,
    };
    if !path.exists() {
        // Return empty content if file doesn't exist
        return Ok((path, String::new()));
    }
    let content = fs::read_to_string(&path)
        .with_context(|| format!("Failed to read config file: {}", path.display()))?;
    Ok((path, content))
}

/// Write the config content back to the file
pub fn write_config(path: &PathBuf, content: &str) -> Result<()> {
    // Ensure parent directory exists
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create config directory: {}", parent.display()))?;
    }
    fs::write(path, content)
        .with_context(|| format!("Failed to write config file: {}", path.display()))?;
    Ok(())
}

/// List all installed plugins from the config
pub fn list_plugins(content: &str) -> Result<Vec<InstalledPlugin>> {
    let mut plugins = Vec::new();

    // Parse the document to find custom_commands sections
    let doc: DocumentMut = content.parse().context("Failed to parse config TOML")?;

    // Get the custom_commands table
    let Some(custom_commands) = doc.get("custom_commands") else {
        return Ok(plugins);
    };
    let Some(custom_commands) = custom_commands.as_table() else {
        return Ok(plugins);
    };

    // Build a map of plugin names to (version, source) from marker comments
    let mut sources: std::collections::HashMap<String, (Option<String>, Option<String>)> =
        std::collections::HashMap::new();

    // Scan for marker comments in the raw content
    for line in content.lines() {
        let line = line.trim();
        if let Some((name, version, source)) = parse_marker(line) {
            sources.insert(name, (version, source));
        }
    }

    // Iterate through custom_commands entries
    for (name, value) in custom_commands.iter() {
        if let Some(table) = value.as_table() {
            // Read key from either "key" (single string or array) or "key_sequence" (array)
            let key = table
                .get("key_sequence")
                .and_then(|k| {
                    k.as_array().map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                })
                .or_else(|| {
                    table.get("key").and_then(|k| {
                        if let Some(s) = k.as_str() {
                            Some(vec![s.to_string()])
                        } else {
                            k.as_array().map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect()
                            })
                        }
                    })
                });

            let lua = table
                .get("lua")
                .and_then(|l| l.as_str().map(String::from));

            let description = table
                .get("description")
                .and_then(|d| d.as_str().map(String::from));

            let (marker_version, source) = sources
                .get(name)
                .cloned()
                .unwrap_or((None, None));

            // Prefer marker version, fallback to TOML table field
            let version = marker_version.or_else(|| {
                table
                    .get("version")
                    .and_then(|v| v.as_str().map(String::from))
            });

            plugins.push(InstalledPlugin {
                name: name.to_string(),
                description,
                source,
                version,
                key,
                lua,
            });
        }
    }

    Ok(plugins)
}

/// Parse a plugin TOML file and extract all custom_commands sections
pub fn parse_plugin_file(content: &str) -> Result<Vec<(String, String)>> {
    let doc: DocumentMut = content.parse().context("Failed to parse plugin TOML")?;

    let mut commands = Vec::new();

    // Get the custom_commands table
    let Some(custom_commands) = doc.get("custom_commands") else {
        anyhow::bail!("No [custom_commands] section found in plugin file");
    };
    let Some(custom_commands) = custom_commands.as_table() else {
        anyhow::bail!("[custom_commands] is not a table");
    };

    // Extract each command
    for (name, _value) in custom_commands.iter() {
        commands.push((name.to_string(), String::new()));
    }

    Ok(commands)
}

/// Parse the [plugin] metadata section from a plugin TOML file
pub fn parse_plugin_meta(content: &str) -> Result<Option<PluginMeta>> {
    let doc: DocumentMut = content.parse().context("Failed to parse plugin TOML")?;

    let Some(plugin_section) = doc.get("plugin") else {
        return Ok(None);
    };
    let Some(plugin_table) = plugin_section.as_table() else {
        return Ok(None);
    };

    let name = plugin_table
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("[plugin] section missing 'name' field"))?
        .to_string();

    let version = plugin_table
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("[plugin] section missing 'version' field"))?
        .to_string();

    let description = plugin_table
        .get("description")
        .and_then(|v| v.as_str())
        .map(String::from);

    Ok(Some(PluginMeta {
        name,
        version,
        description,
    }))
}

/// Add plugins from a plugin TOML string to the config
pub fn add_plugins(
    config_content: &str,
    plugin_content: &str,
    source: Option<&str>,
    version: Option<&str>,
) -> Result<String> {
    // Parse the plugin file to get the custom_commands
    let plugin_doc: DocumentMut = plugin_content
        .parse()
        .context("Failed to parse plugin TOML")?;

    let Some(custom_commands) = plugin_doc.get("custom_commands") else {
        anyhow::bail!("No [custom_commands] section found in plugin file");
    };
    let Some(plugin_commands) = custom_commands.as_table() else {
        anyhow::bail!("[custom_commands] is not a table");
    };

    // Parse existing config
    let mut config_doc: DocumentMut = if config_content.is_empty() {
        DocumentMut::new()
    } else {
        config_content
            .parse()
            .context("Failed to parse config TOML")?
    };

    // Ensure custom_commands table exists
    if config_doc.get("custom_commands").is_none() {
        config_doc["custom_commands"] = Item::Table(Table::new());
    }

    let config_commands = config_doc["custom_commands"]
        .as_table_mut()
        .context("custom_commands is not a table")?;

    // Track added plugins for the result
    let mut added_names = Vec::new();

    // Add each plugin command
    for (name, value) in plugin_commands.iter() {
        if config_commands.contains_key(name) {
            eprintln!("Warning: plugin '{}' already exists, skipping", name);
            continue;
        }

        // Clone the value and transform key -> key/key_sequence based on array length
        let mut new_value = value.clone();
        if let Some(table) = new_value.as_table_mut() {
            if let Some(key_item) = table.remove("key") {
                if let Some(arr) = key_item.as_array() {
                    if arr.len() == 1 {
                        // Single key: use `key = "x"`
                        if let Some(single_key) = arr.get(0).and_then(|v| v.as_str()) {
                            table.insert("key", toml_edit::value(single_key));
                        }
                    } else {
                        // Multiple keys: use `key_sequence = ["x", "y"]`
                        table.insert("key_sequence", key_item);
                    }
                }
            }
        }

        config_commands.insert(name, new_value);
        added_names.push(name.to_string());
    }

    if added_names.is_empty() {
        anyhow::bail!("No new plugins to add (all already exist)");
    }

    // Convert back to string and add marker comments
    let mut result = config_doc.to_string();

    // Add marker comments before each added plugin section
    for name in &added_names {
        let section_marker = format!("[custom_commands.{}]", name);
        let marker_comment = format!("{}\n{}", make_marker(name, version, source), section_marker);
        result = result.replace(&section_marker, &marker_comment);
    }

    Ok(result)
}

/// Remove a plugin by name from the config
pub fn remove_plugin(config_content: &str, plugin_name: &str) -> Result<String> {
    let mut doc: DocumentMut = config_content
        .parse()
        .context("Failed to parse config TOML")?;

    // Check if plugin exists
    let Some(custom_commands) = doc.get_mut("custom_commands") else {
        anyhow::bail!("No custom_commands section in config");
    };
    let Some(commands_table) = custom_commands.as_table_mut() else {
        anyhow::bail!("custom_commands is not a table");
    };

    if !commands_table.contains_key(plugin_name) {
        anyhow::bail!("Plugin '{}' not found in config", plugin_name);
    }

    // Remove the plugin
    commands_table.remove(plugin_name);

    // Convert to string and remove marker comments for this plugin
    let result = doc.to_string();

    // Remove marker comments associated with this plugin
    // Must handle "# jjui-pm: name", "# jjui-pm: name@version", "# jjui-pm: name from ..."
    let marker_prefix = format!("{} {}", PLUGIN_MARKER_PREFIX, plugin_name);
    let lines: Vec<&str> = result
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if !trimmed.starts_with(&marker_prefix) {
                return true;
            }
            // Check that what follows the name is '@', ' ', or end-of-string
            // This prevents matching "name_extra" when looking for "name"
            let rest = &trimmed[marker_prefix.len()..];
            if rest.is_empty() || rest.starts_with('@') || rest.starts_with(' ') {
                return false; // This is our marker, filter it out
            }
            true // Not our marker (e.g., "name_extra")
        })
        .collect();

    Ok(lines.join("\n") + "\n")
}
