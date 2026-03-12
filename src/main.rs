mod config;
mod github;
mod plugin;
mod registry;
mod tui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::path::PathBuf;

use registry::{
    add_repo, add_standalone_to_registry, add_to_registry, get_active_commands, get_plugin,
    list_available_plugins, list_installed_plugins, list_registry_plugins, list_repos,
    mark_installed, mark_uninstalled, migrate_from_config, read_registry, remove_from_registry,
    remove_repo, rollback, write_registry, PluginCommand, RepoSource,
};

#[derive(Parser)]
#[command(name = "jjui-pm")]
#[command(about = "Plugin manager for jjui (Jujutsu TUI)", long_about = None)]
struct Cli {
    /// Override config file path (default: ~/.config/jjui/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Override registry file path (default: ~/.config/jjui/registry.toml)
    #[arg(long, global = true)]
    registry: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch interactive TUI (default when no command given)
    Tui,

    /// List installed plugins
    List,

    /// Add a plugin from a local file or GitHub URL
    Add {
        /// Path to local .toml file or GitHub URL
        source: String,
        /// Plugin version (e.g., 1.0.0)
        #[arg(long)]
        version: Option<String>,
        /// Add to registry only, don't install to config
        #[arg(long)]
        no_install: bool,
    },

    /// Remove an installed plugin by name
    Remove {
        /// Plugin name (e.g., commit_feat)
        name: String,
        /// Also remove from registry (complete removal)
        #[arg(long)]
        purge: bool,
    },

    /// Enable a plugin from the registry (install to config)
    Enable {
        /// Plugin name to enable
        name: String,
    },

    /// Disable a plugin (remove from config, keep in registry)
    Disable {
        /// Plugin name to disable
        name: String,
    },

    /// Search for available plugins in a GitHub repository
    Search {
        /// GitHub repository URL
        repo_url: String,
    },

    /// Reinstall all installed plugins (re-applies transformation logic)
    Reinstall,

    /// Rollback a plugin to a previous version
    Rollback {
        /// Plugin name
        name: String,
        /// Version to rollback to
        version: String,
    },

    /// Manage the plugin registry
    #[command(subcommand)]
    Registry(RegistryCommands),

    /// Manage GitHub repository sources
    #[command(subcommand)]
    Repo(RepoSubcommands),
}

#[derive(Subcommand)]
enum RegistryCommands {
    /// List plugins in the registry
    List {
        /// Show only installed plugins
        #[arg(long)]
        installed: bool,
        /// Show only available (not installed) plugins
        #[arg(long)]
        available: bool,
    },

    /// Show details of a plugin in the registry
    Show {
        /// Plugin name
        name: String,
    },

    /// Add a plugin to registry only (don't install)
    Add {
        /// Path to local .toml file or GitHub URL
        source: String,
        /// Plugin version
        #[arg(long)]
        version: Option<String>,
    },

    /// Remove a plugin from the registry
    Remove {
        /// Plugin name
        name: String,
    },
}

#[derive(Subcommand)]
enum RepoSubcommands {
    /// Register a GitHub repo as a plugin source and sync its plugins
    Add {
        /// GitHub repo: owner/repo or https://github.com/owner/repo
        source: String,
    },

    /// List registered repos
    List,

    /// Unregister a repo
    Remove {
        /// Repo key (owner/repo)
        name: String,
    },

    /// Re-sync plugins from registered repo(s)
    Sync {
        /// Specific repo to sync (owner/repo). Syncs all if omitted
        name: Option<String>,
    },
}

/// Global paths configuration
#[derive(Clone)]
pub struct Paths {
    pub config: Option<PathBuf>,
    pub registry: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    let paths = Paths {
        config: cli.config,
        registry: cli.registry,
    };

    match cli.command {
        None | Some(Commands::Tui) => tui::run(paths),
        Some(Commands::List) => cmd_list(&paths),
        Some(Commands::Add {
            source,
            version,
            no_install,
        }) => cmd_add(&paths, &source, version.as_deref(), no_install),
        Some(Commands::Remove { name, purge }) => cmd_remove(&paths, &name, purge),
        Some(Commands::Enable { name }) => cmd_enable(&paths, &name),
        Some(Commands::Disable { name }) => cmd_disable(&paths, &name),
        Some(Commands::Search { repo_url }) => cmd_search(&repo_url),
        Some(Commands::Reinstall) => cmd_reinstall(&paths),
        Some(Commands::Rollback { name, version }) => cmd_rollback(&paths, &name, &version),
        Some(Commands::Registry(reg_cmd)) => match reg_cmd {
            RegistryCommands::List {
                installed,
                available,
            } => cmd_registry_list(&paths, installed, available),
            RegistryCommands::Show { name } => cmd_registry_show(&paths, &name),
            RegistryCommands::Add { source, version } => {
                cmd_registry_add(&paths, &source, version.as_deref())
            }
            RegistryCommands::Remove { name } => cmd_registry_remove(&paths, &name),
        },
        Some(Commands::Repo(repo_cmd)) => match repo_cmd {
            RepoSubcommands::Add { source } => cmd_repo_add(&paths, &source),
            RepoSubcommands::List => cmd_repo_list(&paths),
            RepoSubcommands::Remove { name } => cmd_repo_remove(&paths, &name),
            RepoSubcommands::Sync { name } => cmd_repo_sync(&paths, name.as_deref()),
        },
    }
}

fn cmd_list(paths: &Paths) -> Result<()> {
    let (path, content) = config::read_config(paths.config.as_ref())?;

    if content.is_empty() {
        println!("No config file found at: {}", path.display());
        println!("No plugins installed.");
        return Ok(());
    }

    let plugins = config::list_plugins(&content)?;

    if plugins.is_empty() {
        println!("No plugins installed.");
        return Ok(());
    }

    // Also load registry to show plugin grouping info
    let registry = read_registry(paths.registry.as_ref())?;

    println!("Installed plugins ({}):", plugins.len());
    println!();

    for plugin in plugins {
        let key_str = plugin
            .key
            .map(|k| k.join(" "))
            .unwrap_or_else(|| "-".to_string());

        print!("  {} [{}]", plugin.name, key_str);

        if let Some(version) = &plugin.version {
            print!(" v{}", version);
        }

        // Show which registry plugin this belongs to
        for reg_plugin in registry.plugins.values() {
            if let Some(commands) = get_active_commands(reg_plugin) {
                if commands.contains_key(&plugin.name) && reg_plugin.name != plugin.name {
                    print!(" ({})", reg_plugin.name);
                    break;
                }
            }
        }

        if let Some(source) = &plugin.source {
            print!(" (from {})", source);
        }

        println!();
    }

    Ok(())
}

fn cmd_add(paths: &Paths, source: &str, version: Option<&str>, no_install: bool) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let mut registry = read_registry(paths.registry.as_ref())?;

    // Migrate existing plugins to registry if needed
    if !config_content.is_empty() {
        let existing_plugins = config::list_plugins(&config_content)?;
        migrate_from_config(&mut registry, &existing_plugins);
    }

    // Determine if source is a local file or URL
    let (plugin_content, source_url) = if source.starts_with("http://")
        || source.starts_with("https://")
    {
        // It's a URL - fetch it
        let url = github::to_raw_url(source);
        println!("Fetching plugin from: {}", url);
        let content = github::fetch_url(&url)?;
        (content, Some(source.to_string()))
    } else {
        // It's a local file
        let path = PathBuf::from(source);
        if !path.exists() {
            anyhow::bail!("File not found: {}", source);
        }
        println!("Reading plugin from: {}", path.display());
        let content = std::fs::read_to_string(&path)?;
        (content, None)
    };

    // Check for [plugin] metadata section
    let plugin_meta = config::parse_plugin_meta(&plugin_content)?;

    // Parse the plugin file to extract commands
    let parsed_plugins = parse_plugins_from_content(&plugin_content)?;

    if parsed_plugins.is_empty() {
        anyhow::bail!("No plugins found in source file");
    }

    let mut added_names = Vec::new();

    if let Some(ref meta) = plugin_meta {
        // Grouped plugin with [plugin] section
        let ver = version.unwrap_or(&meta.version).to_string();
        let mut commands = HashMap::new();
        for (name, description, key, lua) in &parsed_plugins {
            commands.insert(
                name.clone(),
                PluginCommand {
                    description: description.clone(),
                    key: key.clone(),
                    lua: lua.clone(),
                },
            );
            added_names.push(name.clone());
        }

        add_to_registry(
            &mut registry,
            &meta.name,
            meta.description.clone(),
            source_url.clone(),
            ver.clone(),
            commands,
            !no_install,
        );

        println!("Plugin: {} v{}", meta.name, ver);
    } else {
        // No [plugin] section: each command is a standalone plugin
        for (name, description, key, lua) in &parsed_plugins {
            add_standalone_to_registry(
                &mut registry,
                name,
                description.clone(),
                source_url.clone(),
                version.map(String::from),
                key.clone(),
                lua.clone(),
                !no_install,
            );
            added_names.push(name.clone());
        }
    }

    // Write registry
    write_registry(paths.registry.as_ref(), &registry)?;

    if no_install {
        println!();
        println!(
            "Added {} command(s) to registry (not installed):",
            added_names.len()
        );
        for name in &added_names {
            println!("  - {}", name);
        }
        println!();
        println!("Use 'jjui-pm enable <name>' to install.");
    } else {
        // Determine version for the marker
        let marker_version = plugin_meta
            .as_ref()
            .map(|m| version.unwrap_or(&m.version))
            .or(version);

        // Add the plugins to config
        let new_config = config::add_plugins(
            &config_content,
            &plugin_content,
            source_url.as_deref(),
            marker_version,
        )?;

        // Write back
        config::write_config(&config_path, &new_config)?;

        println!();
        println!("Added {} command(s):", added_names.len());
        for name in &added_names {
            println!("  - {}", name);
        }
        println!();
        println!("Config updated: {}", config_path.display());
    }

    Ok(())
}

fn cmd_remove(paths: &Paths, name: &str, purge: bool) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let mut registry = read_registry(paths.registry.as_ref())?;

    // Check if this is a plugin name (grouped) or a command name
    let plugin_name = if registry.plugins.contains_key(name) {
        name.to_string()
    } else {
        // Search for a grouped plugin containing this command
        registry
            .plugins
            .values()
            .find(|p| {
                p.versions
                    .values()
                    .any(|v| v.commands.contains_key(name))
            })
            .map(|p| p.name.clone())
            .unwrap_or_else(|| name.to_string())
    };

    // Get all command names for this plugin to remove from config
    let command_names: Vec<String> = if let Some(plugin) = registry.plugins.get(&plugin_name) {
        get_active_commands(plugin)
            .map(|cmds| cmds.keys().cloned().collect())
            .unwrap_or_default()
    } else {
        vec![name.to_string()]
    };

    let mut any_removed = false;

    if !config_content.is_empty() {
        let plugins = config::list_plugins(&config_content)?;
        let mut current_config = config_content.clone();

        for cmd_name in &command_names {
            if plugins.iter().any(|p| p.name == *cmd_name) {
                match config::remove_plugin(&current_config, cmd_name) {
                    Ok(new_config) => {
                        current_config = new_config;
                        any_removed = true;
                        println!("Removed command from config: {}", cmd_name);
                    }
                    Err(_) => {}
                }
            }
        }

        if any_removed {
            config::write_config(&config_path, &current_config)?;
            // Mark as uninstalled in registry
            if registry.plugins.contains_key(&plugin_name) {
                mark_uninstalled(&mut registry, &plugin_name)?;
            }
        }
    }

    if purge {
        // Also remove from registry
        if registry.plugins.contains_key(&plugin_name) {
            remove_from_registry(&mut registry, &plugin_name)?;
            println!("Removed plugin from registry: {}", plugin_name);
        }
    } else if any_removed {
        println!("Plugin kept in registry. Use --purge to remove completely.");
    } else if !registry.plugins.contains_key(&plugin_name) {
        anyhow::bail!("Plugin '{}' not found", name);
    }

    write_registry(paths.registry.as_ref(), &registry)?;

    Ok(())
}

fn cmd_enable(paths: &Paths, name: &str) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let mut registry = read_registry(paths.registry.as_ref())?;

    // Check if plugin exists in registry
    let plugin = get_plugin(&registry, name)
        .ok_or_else(|| anyhow::anyhow!("Plugin '{}' not found in registry", name))?;

    if plugin.installed {
        println!("Plugin '{}' is already installed.", name);
        return Ok(());
    }

    // Build plugin content to add to config (all commands from active version)
    let plugin_toml = build_plugin_toml(plugin);

    // Add to config
    let new_config = config::add_plugins(
        &config_content,
        &plugin_toml,
        plugin.source.as_deref(),
        Some(&plugin.active_version),
    )?;
    config::write_config(&config_path, &new_config)?;

    // Mark as installed in registry
    mark_installed(&mut registry, name)?;
    write_registry(paths.registry.as_ref(), &registry)?;

    println!("Enabled plugin: {}", name);
    println!("Config updated: {}", config_path.display());

    Ok(())
}

fn cmd_disable(paths: &Paths, name: &str) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let mut registry = read_registry(paths.registry.as_ref())?;

    if config_content.is_empty() {
        anyhow::bail!("No config file found");
    }

    let plugins = config::list_plugins(&config_content)?;

    // Determine if name is a plugin name or command name
    let plugin_name = if registry.plugins.contains_key(name) {
        name.to_string()
    } else {
        // Check if it's a command name in config
        if plugins.iter().any(|p| p.name == name) {
            // Find the registry plugin that owns this command
            registry
                .plugins
                .values()
                .find(|p| {
                    p.versions
                        .values()
                        .any(|v| v.commands.contains_key(name))
                })
                .map(|p| p.name.clone())
                .unwrap_or_else(|| name.to_string())
        } else {
            anyhow::bail!("Plugin '{}' is not installed", name);
        }
    };

    // Get all command names for this plugin
    let command_names: Vec<String> = if let Some(plugin) = registry.plugins.get(&plugin_name) {
        get_active_commands(plugin)
            .map(|cmds| cmds.keys().cloned().collect())
            .unwrap_or_default()
    } else {
        vec![name.to_string()]
    };

    // Ensure plugin is in registry before disabling
    if !registry.plugins.contains_key(&plugin_name) {
        // Add standalone to registry first
        if let Some(installed_plugin) = plugins.iter().find(|p| p.name == name) {
            add_standalone_to_registry(
                &mut registry,
                name,
                installed_plugin.description.clone(),
                installed_plugin.source.clone(),
                installed_plugin.version.clone(),
                installed_plugin.key.clone(),
                installed_plugin.lua.clone().unwrap_or_default(),
                true,
            );
        }
    }

    // Remove all commands from config
    let mut current_config = config_content;
    for cmd_name in &command_names {
        if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
            current_config = new_config;
        }
    }
    config::write_config(&config_path, &current_config)?;

    // Mark as uninstalled in registry
    mark_uninstalled(&mut registry, &plugin_name)?;
    write_registry(paths.registry.as_ref(), &registry)?;

    println!("Disabled plugin: {}", plugin_name);
    println!(
        "Plugin kept in registry. Use 'jjui-pm enable {}' to re-enable.",
        plugin_name
    );

    Ok(())
}

fn cmd_search(repo_url: &str) -> Result<()> {
    if !github::is_github_repo_url(repo_url) {
        anyhow::bail!(
            "Invalid GitHub repository URL. Expected format: https://github.com/owner/repo"
        );
    }

    println!("Searching for plugins in: {}", repo_url);
    println!();

    let files = github::list_repo_plugins(repo_url)?;

    if files.is_empty() {
        println!("No plugin files found in repository.");
        println!("(Looking for .toml files with 'config' or 'plugin' in the name)");
        return Ok(());
    }

    println!("Available plugin files:");
    println!();

    for file in files {
        println!("  {}", file.name);
        if let Some(url) = file.download_url {
            println!("    jjui-pm add {}", url);
        }
        println!();
    }

    Ok(())
}

fn cmd_reinstall(paths: &Paths) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let registry = read_registry(paths.registry.as_ref())?;

    // Get list of installed plugins from registry
    let installed = list_installed_plugins(&registry);

    if installed.is_empty() {
        println!("No installed plugins to reinstall.");
        return Ok(());
    }

    println!("Reinstalling {} plugin(s)...", installed.len());
    println!();

    let mut current_config = config_content;
    let mut reinstalled = Vec::new();

    for plugin in &installed {
        // Remove all commands from config
        if let Some(commands) = get_active_commands(plugin) {
            for cmd_name in commands.keys() {
                if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                    current_config = new_config;
                }
            }
        }

        // Build plugin TOML and re-add
        let plugin_toml = build_plugin_toml(plugin);
        match config::add_plugins(
            &current_config,
            &plugin_toml,
            plugin.source.as_deref(),
            Some(&plugin.active_version),
        ) {
            Ok(new_config) => {
                current_config = new_config;
                reinstalled.push(plugin.name.clone());
                println!("  + {}", plugin.name);
            }
            Err(e) => {
                eprintln!("  x {} - {}", plugin.name, e);
            }
        }
    }

    // Write the updated config
    config::write_config(&config_path, &current_config)?;

    println!();
    println!(
        "Reinstalled {} plugin(s). Config updated: {}",
        reinstalled.len(),
        config_path.display()
    );

    Ok(())
}

fn cmd_rollback(paths: &Paths, name: &str, version: &str) -> Result<()> {
    let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
    let mut registry = read_registry(paths.registry.as_ref())?;

    let was_installed = registry
        .plugins
        .get(name)
        .map(|p| p.installed)
        .unwrap_or(false);

    // Perform the rollback in registry
    rollback(&mut registry, name, version)?;

    // If the plugin was installed, reinstall with the rolled-back version
    if was_installed {
        let plugin = registry.plugins.get(name).unwrap();

        // Remove old commands from config
        // We need to check all versions' commands since we don't know which were installed
        let all_command_names: Vec<String> = plugin
            .versions
            .values()
            .flat_map(|v| v.commands.keys().cloned())
            .collect();

        let mut current_config = config_content;
        for cmd_name in &all_command_names {
            if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                current_config = new_config;
            }
        }

        // Re-add with new active version
        let plugin_toml = build_plugin_toml(plugin);
        let new_config = config::add_plugins(
            &current_config,
            &plugin_toml,
            plugin.source.as_deref(),
            Some(version),
        )?;
        config::write_config(&config_path, &new_config)?;

        println!("Rolled back plugin '{}' to version {}", name, version);
        println!("Config updated: {}", config_path.display());
    } else {
        println!(
            "Rolled back plugin '{}' to version {} (not installed)",
            name, version
        );
    }

    write_registry(paths.registry.as_ref(), &registry)?;

    Ok(())
}

fn cmd_registry_list(paths: &Paths, installed_only: bool, available_only: bool) -> Result<()> {
    let registry = read_registry(paths.registry.as_ref())?;

    let plugins = if installed_only {
        list_installed_plugins(&registry)
    } else if available_only {
        list_available_plugins(&registry)
    } else {
        list_registry_plugins(&registry)
    };

    if plugins.is_empty() {
        let filter = if installed_only {
            "installed "
        } else if available_only {
            "available "
        } else {
            ""
        };
        println!("No {}plugins in registry.", filter);
        return Ok(());
    }

    let title = if installed_only {
        "Installed plugins"
    } else if available_only {
        "Available plugins"
    } else {
        "Registry plugins"
    };

    println!("{} ({}):", title, plugins.len());
    println!();

    for plugin in plugins {
        let status = if plugin.installed {
            "[INSTALLED]"
        } else {
            "[AVAILABLE]"
        };

        let cmd_count = get_active_commands(plugin)
            .map(|c| c.len())
            .unwrap_or(0);

        print!(
            "  {} {} v{} ({} cmd{})",
            plugin.name,
            status,
            plugin.active_version,
            cmd_count,
            if cmd_count == 1 { "" } else { "s" }
        );

        if plugin.versions.len() > 1 {
            print!(" [{} versions]", plugin.versions.len());
        }

        println!();

        if let Some(ref desc) = plugin.description {
            println!("    {}", desc);
        }
    }

    Ok(())
}

fn cmd_registry_show(paths: &Paths, name: &str) -> Result<()> {
    let registry = read_registry(paths.registry.as_ref())?;

    let plugin = get_plugin(&registry, name)
        .ok_or_else(|| anyhow::anyhow!("Plugin '{}' not found in registry", name))?;

    println!("Plugin: {}", plugin.name);
    println!();

    let status = if plugin.installed {
        "Installed"
    } else {
        "Available (not installed)"
    };
    println!("  Status:         {}", status);

    if let Some(ref desc) = plugin.description {
        println!("  Description:    {}", desc);
    }

    println!("  Active version: {}", plugin.active_version);

    if let Some(ref source) = plugin.source {
        println!("  Source:         {}", source);
    }

    // Show all versions
    println!();
    println!("  Versions:");
    let mut versions: Vec<_> = plugin.versions.iter().collect();
    versions.sort_by(|a, b| b.1.added_at.cmp(&a.1.added_at));
    for (ver, pv) in &versions {
        let active = if *ver == &plugin.active_version {
            " (active)"
        } else {
            ""
        };
        println!(
            "    {} - added {}{} ({} commands)",
            ver,
            pv.added_at.format("%Y-%m-%d %H:%M:%S UTC"),
            active,
            pv.commands.len()
        );
    }

    // Show commands in active version
    if let Some(commands) = get_active_commands(plugin) {
        println!();
        println!("  Commands (v{}):", plugin.active_version);
        let mut cmd_names: Vec<_> = commands.keys().collect();
        cmd_names.sort();
        for cmd_name in cmd_names {
            let cmd = &commands[cmd_name];
            let key_str = cmd
                .key
                .as_ref()
                .map(|k| k.join(" "))
                .unwrap_or_else(|| "-".to_string());
            print!("    {} [{}]", cmd_name, key_str);
            if let Some(ref desc) = cmd.description {
                print!(" - {}", desc);
            }
            println!();
        }

        // Show Lua for each command
        println!();
        for cmd_name in commands.keys() {
            let cmd = &commands[cmd_name];
            println!("  Lua code ({}):", cmd_name);
            println!("  ---");
            for (i, line) in cmd.lua.lines().enumerate() {
                println!("  {:4} {}", i + 1, line);
            }
            println!("  ---");
            println!();
        }
    }

    Ok(())
}

fn cmd_registry_add(paths: &Paths, source: &str, version: Option<&str>) -> Result<()> {
    // This is equivalent to `add --no-install`
    cmd_add(paths, source, version, true)
}

fn cmd_registry_remove(paths: &Paths, name: &str) -> Result<()> {
    let mut registry = read_registry(paths.registry.as_ref())?;

    if !registry.plugins.contains_key(name) {
        anyhow::bail!("Plugin '{}' not found in registry", name);
    }

    let plugin = registry.plugins.get(name).unwrap();
    if plugin.installed {
        anyhow::bail!(
            "Plugin '{}' is currently installed. Use 'jjui-pm disable {}' first.",
            name,
            name
        );
    }

    remove_from_registry(&mut registry, name)?;
    write_registry(paths.registry.as_ref(), &registry)?;

    println!("Removed plugin from registry: {}", name);

    Ok(())
}

fn cmd_repo_add(paths: &Paths, source: &str) -> Result<()> {
    let (url, owner, repo) = github::resolve_repo_input(source)?;
    let key = format!("{}/{}", owner, repo);

    let mut registry = read_registry(paths.registry.as_ref())?;

    if registry.repos.contains_key(&key) {
        println!("Repo '{}' is already registered. Use 'repo sync' to re-fetch.", key);
        return Ok(());
    }

    println!("Registering repo: {} ({})", key, url);
    println!();

    // Fetch plugins from the repo
    let fetched = github::fetch_and_parse_repo_plugins(&url)?;

    if fetched.is_empty() {
        println!("No plugin files found in repository.");
        println!("(Looking for .toml files with 'config' or 'plugin' in the name)");
    }

    let mut plugin_count = 0;
    for fp in &fetched {
        match sync_fetched_plugin(&mut registry, fp) {
            Ok(result) => {
                for name in &result.synced_names {
                    println!("  + {}", name);
                }
                plugin_count += result.synced_names.len();
            }
            Err(e) => {
                eprintln!("  x {} - {}", fp.filename, e);
            }
        }
    }

    // Register the repo source
    add_repo(
        &mut registry,
        &key,
        RepoSource {
            url,
            owner,
            repo,
            added_at: chrono::Utc::now(),
        },
    );

    write_registry(paths.registry.as_ref(), &registry)?;

    println!();
    println!(
        "Registered repo '{}' with {} plugin(s) added to registry.",
        key, plugin_count
    );
    println!("Use 'jjui-pm enable <name>' to install a plugin.");

    Ok(())
}

fn cmd_repo_list(paths: &Paths) -> Result<()> {
    let registry = read_registry(paths.registry.as_ref())?;
    let repos = list_repos(&registry);

    if repos.is_empty() {
        println!("No repos registered.");
        println!();
        println!("Use 'jjui-pm repo add owner/repo' to register a GitHub repo.");
        return Ok(());
    }

    println!("Registered repos ({}):", repos.len());
    println!();

    for (key, source) in &repos {
        // Count plugins that came from this repo
        let plugin_count = registry
            .plugins
            .values()
            .filter(|p| {
                p.source
                    .as_ref()
                    .map(|s| s.starts_with(&source.url))
                    .unwrap_or(false)
            })
            .count();

        println!("  {} ({} plugin{})", key, plugin_count, if plugin_count == 1 { "" } else { "s" });
        println!("    {}", source.url);
        println!(
            "    Added: {}",
            source.added_at.format("%Y-%m-%d %H:%M:%S UTC")
        );
        println!();
    }

    Ok(())
}

fn cmd_repo_remove(paths: &Paths, name: &str) -> Result<()> {
    let mut registry = read_registry(paths.registry.as_ref())?;

    remove_repo(&mut registry, name)?;
    write_registry(paths.registry.as_ref(), &registry)?;

    println!("Removed repo: {}", name);
    println!("Note: plugins from this repo remain in the registry.");

    Ok(())
}

fn cmd_repo_sync(paths: &Paths, name: Option<&str>) -> Result<()> {
    let mut registry = read_registry(paths.registry.as_ref())?;

    let repos_to_sync: Vec<(String, String)> = if let Some(name) = name {
        let source = registry
            .repos
            .get(name)
            .with_context(|| format!("Repo '{}' not found. Use 'repo list' to see registered repos.", name))?;
        vec![(name.to_string(), source.url.clone())]
    } else {
        registry
            .repos
            .iter()
            .map(|(k, v)| (k.clone(), v.url.clone()))
            .collect()
    };

    if repos_to_sync.is_empty() {
        println!("No repos registered. Use 'jjui-pm repo add owner/repo' first.");
        return Ok(());
    }

    let mut all_updated: Vec<UpdatedPlugin> = Vec::new();

    for (key, url) in &repos_to_sync {
        println!("Syncing {}...", key);

        match github::fetch_and_parse_repo_plugins(url) {
            Ok(fetched) => {
                let mut count = 0;
                for fp in &fetched {
                    match sync_fetched_plugin(&mut registry, fp) {
                        Ok(result) => {
                            for name in &result.synced_names {
                                println!("  + {}", name);
                            }
                            count += result.synced_names.len();
                            all_updated.extend(result.updated_plugins);
                        }
                        Err(e) => {
                            eprintln!("  x {} - {}", fp.filename, e);
                        }
                    }
                }
                println!("  {} plugin(s) synced.", count);
            }
            Err(e) => {
                eprintln!("  Error syncing {}: {}", key, e);
            }
        }
        println!();
    }

    write_registry(paths.registry.as_ref(), &registry)?;
    println!("Registry updated.");

    // Auto-update config for installed plugins that changed
    if !all_updated.is_empty() {
        let (config_path, config_content) = config::read_config(paths.config.as_ref())?;
        let mut current_config = config_content;

        for updated in &all_updated {
            let Some(reg_plugin) = registry.plugins.get(&updated.plugin_name) else {
                continue;
            };

            // Remove old commands from config
            for cmd_name in &updated.old_command_names {
                if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                    current_config = new_config;
                }
            }

            // Re-add with new version
            let plugin_toml = build_plugin_toml(reg_plugin);
            match config::add_plugins(
                &current_config,
                &plugin_toml,
                reg_plugin.source.as_deref(),
                Some(updated.new_version.as_str()),
            ) {
                Ok(new_config) => {
                    current_config = new_config;
                    println!("Updated: {} -> v{}", updated.plugin_name, updated.new_version);
                }
                Err(e) => {
                    eprintln!(
                        "Failed to update {} in config: {}",
                        updated.plugin_name, e
                    );
                }
            }
        }

        config::write_config(&config_path, &current_config)?;
        println!("Config updated.");
    }

    Ok(())
}

/// Information about a plugin that was updated during sync
struct UpdatedPlugin {
    /// The registry plugin name
    plugin_name: String,
    /// Command names from the old version (to remove from config)
    old_command_names: Vec<String>,
    /// The new version string
    new_version: String,
}

/// Result of syncing a fetched plugin
struct SyncResult {
    /// Command names that were synced
    synced_names: Vec<String>,
    /// Plugins that changed and need config update (only for installed plugins)
    updated_plugins: Vec<UpdatedPlugin>,
}

/// Sync a single fetched plugin file into the registry.
/// Returns a SyncResult with synced names and any plugins that need config updates.
fn sync_fetched_plugin(
    registry: &mut registry::Registry,
    fp: &github::FetchedPlugin,
) -> Result<SyncResult> {
    let plugin_meta = config::parse_plugin_meta(&fp.content)?;
    let parsed = parse_plugins_from_content(&fp.content)?;

    if parsed.is_empty() {
        anyhow::bail!("No commands found");
    }

    let mut names = Vec::new();
    let mut updated_plugins = Vec::new();

    if let Some(ref meta) = plugin_meta {
        // Grouped plugin — detect changes by version string
        let mut commands = HashMap::new();
        for (name, description, key, lua) in &parsed {
            commands.insert(
                name.clone(),
                PluginCommand {
                    description: description.clone(),
                    key: key.clone(),
                    lua: lua.clone(),
                },
            );
            names.push(name.clone());
        }

        // Capture old state before updating
        let old_state = get_plugin(registry, &meta.name).map(|p| {
            let old_cmd_names: Vec<String> = get_active_commands(p)
                .map(|cmds| cmds.keys().cloned().collect())
                .unwrap_or_default();
            (p.installed, p.active_version.clone(), old_cmd_names)
        });

        let installed = old_state
            .as_ref()
            .map(|(inst, _, _)| *inst)
            .unwrap_or(false);

        add_to_registry(
            registry,
            &meta.name,
            meta.description.clone(),
            Some(fp.source_url.clone()),
            meta.version.clone(),
            commands,
            installed,
        );

        // Check if version changed for an installed plugin
        if let Some((was_installed, old_version, old_cmd_names)) = old_state {
            if was_installed && old_version != meta.version {
                updated_plugins.push(UpdatedPlugin {
                    plugin_name: meta.name.clone(),
                    old_command_names: old_cmd_names,
                    new_version: meta.version.clone(),
                });
            }
        }
    } else {
        // Standalone commands — detect changes by lua content
        for (name, description, key, lua) in &parsed {
            // Capture old state before updating
            let old_state = get_plugin(registry, name).map(|p| {
                let old_lua = get_active_commands(p)
                    .and_then(|cmds| cmds.get(name))
                    .map(|cmd| cmd.lua.clone())
                    .unwrap_or_default();
                (p.installed, old_lua, p.active_version.clone())
            });

            let installed = old_state
                .as_ref()
                .map(|(inst, _, _)| *inst)
                .unwrap_or(false);

            add_standalone_to_registry(
                registry,
                name,
                description.clone(),
                Some(fp.source_url.clone()),
                None,
                key.clone(),
                lua.clone(),
                installed,
            );
            names.push(name.clone());

            // Check if lua content changed for an installed plugin
            if let Some((was_installed, old_lua, _old_version)) = old_state {
                if was_installed && old_lua != *lua {
                    let new_version = registry
                        .plugins
                        .get(name)
                        .map(|p| p.active_version.clone())
                        .unwrap_or_else(|| "0.0.0".to_string());
                    updated_plugins.push(UpdatedPlugin {
                        plugin_name: name.clone(),
                        old_command_names: vec![name.clone()],
                        new_version,
                    });
                }
            }
        }
    }

    Ok(SyncResult {
        synced_names: names,
        updated_plugins,
    })
}

/// Parse plugins from TOML content and extract name, description, key, lua.
/// Supports the new [[actions]]+[[bindings]] format and falls back to old [custom_commands].
fn parse_plugins_from_content(
    content: &str,
) -> Result<Vec<(String, Option<String>, Option<Vec<String>>, String)>> {
    use toml_edit::DocumentMut;

    let doc: DocumentMut = content.parse().context("Failed to parse plugin TOML")?;

    // Try new format: [[actions]] + [[bindings]]
    if let Some(actions_item) = doc.get("actions") {
        if let Some(actions) = actions_item.as_array_of_tables() {
            if actions.len() > 0 {
                // Build action name -> key mapping from [[bindings]]
                let mut action_keys: HashMap<String, Vec<String>> = HashMap::new();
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

                let mut plugins = Vec::new();
                for action_table in actions.iter() {
                    let Some(name) = action_table.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };

                    let description = action_table
                        .get("description")
                        .and_then(|v| v.as_str().map(String::from));

                    let lua = action_table
                        .get("lua")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();

                    let key = action_keys.get(name).cloned();

                    plugins.push((name.to_string(), description, key, lua));
                }

                return Ok(plugins);
            }
        }
    }

    // Fall back to old format: [custom_commands]
    let Some(custom_commands) = doc.get("custom_commands") else {
        anyhow::bail!("No [[actions]] or [custom_commands] section found in plugin file");
    };
    let Some(custom_commands) = custom_commands.as_table() else {
        anyhow::bail!("[custom_commands] is not a table");
    };

    let mut plugins = Vec::new();

    for (name, value) in custom_commands.iter() {
        if let Some(table) = value.as_table() {
            let description = table
                .get("description")
                .and_then(|d| d.as_str().map(String::from));

            // Handle key_sequence (array) and key (string or array)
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
                .and_then(|l| l.as_str())
                .unwrap_or("")
                .to_string();

            plugins.push((name.to_string(), description, key, lua));
        }
    }

    Ok(plugins)
}

/// Build TOML content for all commands in a plugin's active version.
/// Uses the new jjui v0.10 [[actions]]+[[bindings]] format.
fn build_plugin_toml(plugin: &registry::RegistryPlugin) -> String {
    use std::fmt::Write;

    let mut toml = String::new();

    let Some(commands) = get_active_commands(plugin) else {
        return toml;
    };

    // Sort commands for deterministic output
    let mut cmd_names: Vec<_> = commands.keys().collect();
    cmd_names.sort();

    // Write [[actions]] entries
    for cmd_name in &cmd_names {
        let cmd = &commands[*cmd_name];

        writeln!(toml, "[[actions]]").unwrap();
        writeln!(toml, "name = \"{}\"", cmd_name).unwrap();

        if let Some(ref desc) = cmd.description {
            writeln!(toml, "description = \"{}\"", desc.replace('"', "\\\"")).unwrap();
        }

        writeln!(toml, "lua = '''").unwrap();
        write!(toml, "{}", cmd.lua).unwrap();
        if !cmd.lua.ends_with('\n') {
            writeln!(toml).unwrap();
        }
        writeln!(toml, "'''").unwrap();
        writeln!(toml).unwrap();
    }

    // Write [[bindings]] entries for commands that have key bindings
    for cmd_name in &cmd_names {
        let cmd = &commands[*cmd_name];

        if let Some(ref key) = cmd.key {
            if !key.is_empty() {
                writeln!(toml, "[[bindings]]").unwrap();
                writeln!(toml, "key = \"{}\"", key.join(" ")).unwrap();
                writeln!(toml, "action = \"{}\"", cmd_name).unwrap();
                writeln!(toml).unwrap();
            }
        }
    }

    toml
}
