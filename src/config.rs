use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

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

/// List all installed plugins from the config.
/// Supports the new jjui v0.10 [[actions]] + [[bindings]] format.
/// Falls back to reading old [custom_commands] format for migration.
pub fn list_plugins(content: &str) -> Result<Vec<InstalledPlugin>> {
    let mut plugins = Vec::new();

    if content.is_empty() {
        return Ok(plugins);
    }

    let doc: DocumentMut = content.parse().context("Failed to parse config TOML")?;

    // Build a map of name -> (version, source) from marker comments
    let mut sources: std::collections::HashMap<String, (Option<String>, Option<String>)> =
        std::collections::HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if let Some((name, version, source)) = parse_marker(line) {
            sources.insert(name, (version, source));
        }
    }

    // Try new format: [[actions]] + [[bindings]]
    if let Some(actions_item) = doc.get("actions") {
        if let Some(actions) = actions_item.as_array_of_tables() {
            // Build action name -> key mapping from [[bindings]]
            let mut action_keys: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            if let Some(bindings_item) = doc.get("bindings") {
                if let Some(bindings) = bindings_item.as_array_of_tables() {
                    for binding_table in bindings.iter() {
                        let action =
                            binding_table.get("action").and_then(|v| v.as_str());
                        let key = binding_table.get("key").and_then(|v| v.as_str());
                        if let (Some(action), Some(key)) = (action, key) {
                            let keys: Vec<String> =
                                key.split_whitespace().map(String::from).collect();
                            action_keys.insert(action.to_string(), keys);
                        }
                    }
                }
            }

            for action_table in actions.iter() {
                let Some(name) = action_table.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };

                let lua = action_table
                    .get("lua")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let description = action_table
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let key = action_keys.get(name).cloned();
                let (version, source) = sources.get(name).cloned().unwrap_or((None, None));

                plugins.push(InstalledPlugin {
                    name: name.to_string(),
                    description,
                    source,
                    version,
                    key,
                    lua,
                });
            }

            return Ok(plugins);
        }
    }

    // Fall back to old format: [custom_commands] (for migration)
    let Some(custom_commands) = doc.get("custom_commands") else {
        return Ok(plugins);
    };
    let Some(custom_commands) = custom_commands.as_table() else {
        return Ok(plugins);
    };

    for (name, value) in custom_commands.iter() {
        if let Some(table) = value.as_table() {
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

            let (marker_version, source) = sources.get(name).cloned().unwrap_or((None, None));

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

/// Parse a plugin TOML file and extract all action/command names.
/// Supports new [[actions]] format and falls back to old [custom_commands].
pub fn parse_plugin_file(content: &str) -> Result<Vec<(String, String)>> {
    let doc: DocumentMut = content.parse().context("Failed to parse plugin TOML")?;

    let mut commands = Vec::new();

    // Try new format: [[actions]]
    if let Some(actions_item) = doc.get("actions") {
        if let Some(actions) = actions_item.as_array_of_tables() {
            for action_table in actions.iter() {
                if let Some(name) = action_table.get("name").and_then(|v| v.as_str()) {
                    commands.push((name.to_string(), String::new()));
                }
            }
            if !commands.is_empty() {
                return Ok(commands);
            }
        }
    }

    // Fall back to old format: [custom_commands]
    if let Some(custom_commands) = doc.get("custom_commands") {
        if let Some(custom_commands) = custom_commands.as_table() {
            for (name, _value) in custom_commands.iter() {
                commands.push((name.to_string(), String::new()));
            }
            if !commands.is_empty() {
                return Ok(commands);
            }
        }
    }

    anyhow::bail!("No [[actions]] or [custom_commands] section found in plugin file");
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

/// Add plugins from a plugin TOML string to the config.
/// Supports new [[actions]]+[[bindings]] format in plugin_content.
/// Also accepts old [custom_commands] format and converts it automatically.
pub fn add_plugins(
    config_content: &str,
    plugin_content: &str,
    source: Option<&str>,
    version: Option<&str>,
) -> Result<String> {
    let plugin_doc: DocumentMut = plugin_content
        .parse()
        .context("Failed to parse plugin TOML")?;

    // Determine if plugin uses new format ([[actions]]) or old ([custom_commands])
    let uses_new_format = plugin_doc
        .get("actions")
        .and_then(|i| i.as_array_of_tables())
        .map(|a| a.len() > 0)
        .unwrap_or(false);

    if uses_new_format {
        add_plugins_new_format(config_content, &plugin_doc, source, version)
    } else {
        add_plugins_old_format(config_content, &plugin_doc, source, version)
    }
}

/// Add plugins from a new-format plugin file ([[actions]] + [[bindings]])
fn add_plugins_new_format(
    config_content: &str,
    plugin_doc: &DocumentMut,
    source: Option<&str>,
    version: Option<&str>,
) -> Result<String> {
    let plugin_actions = plugin_doc
        .get("actions")
        .and_then(|i| i.as_array_of_tables())
        .ok_or_else(|| anyhow::anyhow!("No [[actions]] entries found in plugin file"))?;

    let plugin_bindings = plugin_doc
        .get("bindings")
        .and_then(|i| i.as_array_of_tables());

    // Parse existing config
    let mut config_doc: DocumentMut = if config_content.is_empty() {
        DocumentMut::new()
    } else {
        config_content
            .parse()
            .context("Failed to parse config TOML")?
    };

    // Get existing action names to check for duplicates
    let existing_action_names: std::collections::HashSet<String> = config_doc
        .get("actions")
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| {
            aot.iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let mut added_names = Vec::new();

    // Add each action from the plugin
    for action_table in plugin_actions.iter() {
        let name = match action_table.get("name").and_then(|v| v.as_str()) {
            Some(n) if !n.is_empty() => n,
            _ => continue,
        };

        if existing_action_names.contains(name) {
            eprintln!("Warning: action '{}' already exists, skipping", name);
            continue;
        }

        // Ensure [[actions]] array exists in config
        if config_doc.get("actions").is_none() {
            config_doc["actions"] = Item::ArrayOfTables(ArrayOfTables::new());
        }

        let aot = config_doc["actions"]
            .as_array_of_tables_mut()
            .context("actions is not an array of tables")?;
        aot.push(action_table.clone());

        added_names.push(name.to_string());
    }

    if added_names.is_empty() {
        anyhow::bail!("No new actions to add (all already exist)");
    }

    // Add bindings for added actions
    if let Some(bindings) = plugin_bindings {
        for binding_table in bindings.iter() {
            let action = binding_table
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !added_names.iter().any(|n| n == action) {
                continue;
            }

            if config_doc.get("bindings").is_none() {
                config_doc["bindings"] = Item::ArrayOfTables(ArrayOfTables::new());
            }

            let baot = config_doc["bindings"]
                .as_array_of_tables_mut()
                .context("bindings is not an array of tables")?;
            baot.push(binding_table.clone());
        }
    }

    // Convert to string and inject marker comments before each added [[actions]] entry
    let mut result = config_doc.to_string();
    for name in &added_names {
        let marker = make_marker(name, version, source);
        result = inject_marker_before_action(&result, name, &marker);
    }

    Ok(result)
}

/// Add plugins from an old-format plugin file ([custom_commands]) converting to new format
fn add_plugins_old_format(
    config_content: &str,
    plugin_doc: &DocumentMut,
    source: Option<&str>,
    version: Option<&str>,
) -> Result<String> {
    let custom_commands = plugin_doc
        .get("custom_commands")
        .and_then(|i| i.as_table())
        .ok_or_else(|| anyhow::anyhow!("No [custom_commands] or [[actions]] section found in plugin file"))?;

    // Parse existing config
    let mut config_doc: DocumentMut = if config_content.is_empty() {
        DocumentMut::new()
    } else {
        config_content
            .parse()
            .context("Failed to parse config TOML")?
    };

    // Get existing action names to check for duplicates
    let existing_action_names: std::collections::HashSet<String> = config_doc
        .get("actions")
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| {
            aot.iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let mut added_names = Vec::new();

    for (cmd_name, cmd_value) in custom_commands.iter() {
        if existing_action_names.contains(cmd_name) {
            eprintln!("Warning: action '{}' already exists, skipping", cmd_name);
            continue;
        }

        let Some(cmd_table) = cmd_value.as_table() else {
            continue;
        };

        // Build new-format [[actions]] entry
        let mut action_table = Table::new();
        action_table.insert("name", toml_edit::value(cmd_name));

        if let Some(desc) = cmd_table.get("description").and_then(|v| v.as_str()) {
            action_table.insert("description", toml_edit::value(desc));
        }

        if let Some(lua) = cmd_table.get("lua").and_then(|v| v.as_str()) {
            action_table.insert("lua", toml_edit::value(lua));
        }

        // Ensure [[actions]] array exists
        if config_doc.get("actions").is_none() {
            config_doc["actions"] = Item::ArrayOfTables(ArrayOfTables::new());
        }

        let aot = config_doc["actions"]
            .as_array_of_tables_mut()
            .context("actions is not an array of tables")?;
        aot.push(action_table);

        // Build [[bindings]] entry from key/key_sequence
        let key_str = extract_key_string(cmd_table);
        if let Some(key_str) = key_str {
            if config_doc.get("bindings").is_none() {
                config_doc["bindings"] = Item::ArrayOfTables(ArrayOfTables::new());
            }

            let mut binding_table = Table::new();
            binding_table.insert("key", toml_edit::value(key_str));
            binding_table.insert("action", toml_edit::value(cmd_name));

            let baot = config_doc["bindings"]
                .as_array_of_tables_mut()
                .context("bindings is not an array of tables")?;
            baot.push(binding_table);
        }

        added_names.push(cmd_name.to_string());
    }

    if added_names.is_empty() {
        anyhow::bail!("No new actions to add (all already exist)");
    }

    // Convert to string and inject marker comments
    let mut result = config_doc.to_string();
    for name in &added_names {
        let marker = make_marker(name, version, source);
        result = inject_marker_before_action(&result, name, &marker);
    }

    Ok(result)
}

/// Extract a space-joined key string from an old-format [custom_commands] table
fn extract_key_string(table: &Table) -> Option<String> {
    // Try key_sequence first (array)
    if let Some(seq) = table.get("key_sequence").and_then(|k| k.as_array()) {
        let keys: Vec<String> = seq
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        if !keys.is_empty() {
            return Some(keys.join(" "));
        }
    }

    // Try key (string or array)
    if let Some(key_item) = table.get("key") {
        if let Some(s) = key_item.as_str() {
            return Some(s.to_string());
        }
        if let Some(arr) = key_item.as_array() {
            let keys: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if !keys.is_empty() {
                return Some(keys.join(" "));
            }
        }
    }

    None
}

/// Inject a marker comment before the [[actions]] entry with the given action name.
/// Finds the pattern `[[actions]]` followed by `name = "action_name"` and inserts
/// the marker comment before the `[[actions]]` line.
fn inject_marker_before_action(content: &str, action_name: &str, marker: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut output = String::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];

        if line.trim() == "[[actions]]" {
            // Look ahead for action name within this block
            let mut j = i + 1;
            let mut found_target = false;

            while j < lines.len() {
                let next_trimmed = lines[j].trim();
                // Stop at next section header
                if next_trimmed.starts_with("[[") || next_trimmed.starts_with('[') {
                    break;
                }
                if let Some(val) = parse_toml_string_field("name", lines[j]) {
                    if val == action_name {
                        found_target = true;
                        break;
                    }
                }
                j += 1;
            }

            if found_target {
                output.push_str(marker);
                output.push('\n');
            }
        }

        output.push_str(line);
        output.push('\n');
        i += 1;
    }

    // Remove trailing newline if original didn't have one
    if !content.ends_with('\n') && output.ends_with('\n') {
        output.pop();
    }

    output
}

/// Parse a TOML string field value from a line like `name = "value"` or `name = 'value'`
fn parse_toml_string_field<'a>(field: &str, line: &'a str) -> Option<&'a str> {
    let line = line.trim();
    let rest = line.strip_prefix(field)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();

    if let Some(inner) = rest.strip_prefix('"') {
        return inner.split_once('"').map(|(v, _)| v);
    }
    if let Some(inner) = rest.strip_prefix('\'') {
        return inner.split_once('\'').map(|(v, _)| v);
    }
    None
}

/// Remove an action (and its bindings) from the config by action name.
/// Removes the [[actions]] entry, all [[bindings]] entries pointing to it,
/// and any jjui-pm marker comments for it.
pub fn remove_plugin(config_content: &str, action_name: &str) -> Result<String> {
    let doc: DocumentMut = config_content
        .parse()
        .context("Failed to parse config TOML")?;

    // Check new format first
    let has_action = doc
        .get("actions")
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| {
            aot.iter()
                .any(|t| t.get("name").and_then(|v| v.as_str()) == Some(action_name))
        })
        .unwrap_or(false);

    // Fall back to old [custom_commands] format
    let has_custom_command = !has_action
        && doc
            .get("custom_commands")
            .and_then(|i| i.as_table())
            .map(|t| t.contains_key(action_name))
            .unwrap_or(false);

    if !has_action && !has_custom_command {
        anyhow::bail!("Plugin '{}' not found in config", action_name);
    }

    let result = if has_action {
        remove_action_from_content(config_content, action_name)
    } else {
        remove_custom_command_from_content(config_content, action_name)
    };

    // Remove marker comments for this action
    let marker_prefix = format!("{} {}", PLUGIN_MARKER_PREFIX, action_name);
    let lines: Vec<&str> = result
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if !trimmed.starts_with(&marker_prefix) {
                return true;
            }
            let rest = &trimmed[marker_prefix.len()..];
            if rest.is_empty() || rest.starts_with('@') || rest.starts_with(' ') {
                return false;
            }
            true
        })
        .collect();

    Ok(lines.join("\n") + "\n")
}

/// Remove a [[actions]] entry and its [[bindings]] from the config content
fn remove_action_from_content(content: &str, action_name: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut output = String::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed == "[[actions]]" {
            // Collect this block and check if it matches
            let block_start = i;
            let mut j = i + 1;
            let mut is_target = false;

            while j < lines.len() {
                let next_trimmed = lines[j].trim();
                if next_trimmed.starts_with("[[") || next_trimmed.starts_with('[') {
                    break;
                }
                if let Some(val) = parse_toml_string_field("name", lines[j]) {
                    if val == action_name {
                        is_target = true;
                    }
                }
                j += 1;
            }

            if is_target {
                // Skip this entire block
                i = j;
                continue;
            } else {
                // Output this entire block
                for k in block_start..j {
                    output.push_str(lines[k]);
                    output.push('\n');
                }
                i = j;
                continue;
            }
        } else if trimmed == "[[bindings]]" {
            // Check if this binding points to our action
            let block_start = i;
            let mut j = i + 1;
            let mut is_target = false;

            while j < lines.len() {
                let next_trimmed = lines[j].trim();
                if next_trimmed.starts_with("[[") || next_trimmed.starts_with('[') {
                    break;
                }
                if let Some(val) = parse_toml_string_field("action", lines[j]) {
                    if val == action_name {
                        is_target = true;
                    }
                }
                j += 1;
            }

            if is_target {
                // Skip this binding block
                i = j;
                continue;
            } else {
                for k in block_start..j {
                    output.push_str(lines[k]);
                    output.push('\n');
                }
                i = j;
                continue;
            }
        } else {
            output.push_str(line);
            output.push('\n');
            i += 1;
        }
    }

    output
}

/// Remove a [custom_commands.NAME] entry from the config content (old format)
fn remove_custom_command_from_content(content: &str, plugin_name: &str) -> String {
    let mut doc: DocumentMut = match content.parse() {
        Ok(d) => d,
        Err(_) => return content.to_string(),
    };

    if let Some(custom_commands) = doc.get_mut("custom_commands") {
        if let Some(commands_table) = custom_commands.as_table_mut() {
            commands_table.remove(plugin_name);
        }
    }

    doc.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_toml_string_field() {
        assert_eq!(
            parse_toml_string_field("name", r#"name = "my_action""#),
            Some("my_action")
        );
        assert_eq!(
            parse_toml_string_field("action", r#"  action = "foo""#),
            Some("foo")
        );
        assert_eq!(parse_toml_string_field("name", "key = \"x\""), None);
    }

    #[test]
    fn test_list_plugins_new_format() {
        let content = r#"
[[actions]]
name = "my_action"
description = "A test action"
lua = "print('hello')"

[[bindings]]
key = "m a"
action = "my_action"
"#;
        let plugins = list_plugins(content).unwrap();
        assert_eq!(plugins.len(), 1);
        let p = &plugins[0];
        assert_eq!(p.name, "my_action");
        assert_eq!(p.description, Some("A test action".to_string()));
        assert_eq!(p.lua, Some("print('hello')".to_string()));
        assert_eq!(p.key, Some(vec!["m".to_string(), "a".to_string()]));
    }

    #[test]
    fn test_list_plugins_new_format_no_binding() {
        let content = r#"
[[actions]]
name = "my_action"
lua = "print('hello')"
"#;
        let plugins = list_plugins(content).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].key, None);
    }

    #[test]
    fn test_list_plugins_old_format_fallback() {
        let content = r#"
[custom_commands.commit_feat]
description = "feat commit"
key = ["C", "f"]
lua = "print('feat')"
"#;
        let plugins = list_plugins(content).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "commit_feat");
        assert_eq!(plugins[0].key, Some(vec!["C".to_string(), "f".to_string()]));
    }

    #[test]
    fn test_add_plugins_new_format() {
        let plugin_content = r#"
[[actions]]
name = "test_action"
description = "Test"
lua = "print('test')"

[[bindings]]
key = "t a"
action = "test_action"
"#;
        let result = add_plugins("", plugin_content, None, None).unwrap();
        assert!(result.contains("[[actions]]"));
        assert!(result.contains(r#"name = "test_action""#));
        assert!(result.contains("[[bindings]]"));
        assert!(result.contains(r#"key = "t a""#));
    }

    #[test]
    fn test_add_plugins_new_format_with_marker() {
        let plugin_content = r#"
[[actions]]
name = "my_action"
lua = "code"

[[bindings]]
key = "m"
action = "my_action"
"#;
        let result = add_plugins("", plugin_content, Some("https://example.com"), Some("1.0.0")).unwrap();
        assert!(result.contains("# jjui-pm: my_action@1.0.0 from https://example.com"));
        assert!(result.contains("[[actions]]"));
    }

    #[test]
    fn test_add_plugins_old_format_converts_to_new() {
        let plugin_content = r#"
[custom_commands.my_cmd]
description = "My command"
key = ["m", "c"]
lua = "print('cmd')"
"#;
        let result = add_plugins("", plugin_content, None, None).unwrap();
        // Should write new format to config
        assert!(result.contains("[[actions]]"));
        assert!(result.contains(r#"name = "my_cmd""#));
        assert!(result.contains("[[bindings]]"));
        assert!(result.contains(r#"key = "m c""#));
    }

    #[test]
    fn test_add_plugins_duplicate_skipped() {
        let existing_config = r#"
[[actions]]
name = "existing_action"
lua = "old code"
"#;
        let plugin_content = r#"
[[actions]]
name = "existing_action"
lua = "new code"
"#;
        let result = add_plugins(existing_config, plugin_content, None, None);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("No new actions"));
    }

    #[test]
    fn test_remove_plugin_new_format() {
        let content = r#"limit = 0

[[actions]]
name = "keep_me"
lua = "keep"

[[actions]]
name = "remove_me"
lua = "remove"

[[bindings]]
key = "k"
action = "keep_me"

[[bindings]]
key = "r"
action = "remove_me"
"#;
        let result = remove_plugin(content, "remove_me").unwrap();
        assert!(!result.contains("remove_me"));
        assert!(result.contains("keep_me"));
        assert!(result.contains(r#"key = "k""#));
        assert!(!result.contains(r#"key = "r""#));
    }

    #[test]
    fn test_remove_plugin_not_found() {
        let content = r#"
[[actions]]
name = "some_action"
lua = "code"
"#;
        let result = remove_plugin(content, "nonexistent");
        assert!(result.is_err());
    }

    #[test]
    fn test_list_plugins_with_markers() {
        let content = r#"limit = 0

# jjui-pm: my_action@1.2.0 from https://example.com/plugin.toml
[[actions]]
name = "my_action"
lua = "code"
"#;
        let plugins = list_plugins(content).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].version, Some("1.2.0".to_string()));
        assert_eq!(
            plugins[0].source,
            Some("https://example.com/plugin.toml".to_string())
        );
    }

    #[test]
    fn test_inject_marker_before_action() {
        let content = "[[actions]]\nname = \"foo\"\nlua = \"bar\"\n";
        let result = inject_marker_before_action(content, "foo", "# jjui-pm: foo@1.0");
        assert_eq!(
            result,
            "# jjui-pm: foo@1.0\n[[actions]]\nname = \"foo\"\nlua = \"bar\"\n"
        );
    }

    #[test]
    fn test_inject_marker_only_targets_correct_action() {
        let content =
            "[[actions]]\nname = \"bar\"\nlua = \"b\"\n\n[[actions]]\nname = \"foo\"\nlua = \"f\"\n";
        let result = inject_marker_before_action(content, "foo", "# jjui-pm: foo");
        assert!(result.contains("# jjui-pm: foo\n[[actions]]\nname = \"foo\""));
        assert!(!result.contains("# jjui-pm: foo\n[[actions]]\nname = \"bar\""));
    }
}
