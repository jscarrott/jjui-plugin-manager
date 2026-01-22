use anyhow::Result;
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::io;

use crate::config;
use crate::registry::{
    self, get_active_commands, mark_installed, mark_uninstalled, migrate_from_config,
    read_registry, remove_from_registry, rollback, write_registry, PluginCommand, Registry,
    RegistryPlugin,
};
use crate::Paths;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    AddPlugin,
    ConfirmRemove,
    ConfirmPurge,
    ConfirmReinstall,
    ConfirmRollback,
    Inspect,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Filter {
    All,
    Installed,
    Available,
}

impl Filter {
    fn next(self) -> Self {
        match self {
            Filter::All => Filter::Installed,
            Filter::Installed => Filter::Available,
            Filter::Available => Filter::All,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Installed => "Installed",
            Filter::Available => "Available",
        }
    }
}

/// A view combining registry plugin data with display info
#[derive(Debug, Clone)]
pub struct PluginView {
    pub name: String,
    pub description: Option<String>,
    pub source: Option<String>,
    pub active_version: String,
    pub version_count: usize,
    pub command_count: usize,
    pub commands: Vec<(String, Option<String>, Option<Vec<String>>, String)>, // name, desc, key, lua
    pub installed: bool,
}

impl From<&RegistryPlugin> for PluginView {
    fn from(p: &RegistryPlugin) -> Self {
        let commands: Vec<_> = get_active_commands(p)
            .map(|cmds| {
                let mut sorted: Vec<_> = cmds.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(b.0));
                sorted
                    .into_iter()
                    .map(|(name, cmd)| {
                        (
                            name.clone(),
                            cmd.description.clone(),
                            cmd.key.clone(),
                            cmd.lua.clone(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        PluginView {
            name: p.name.clone(),
            description: p.description.clone(),
            source: p.source.clone(),
            active_version: p.active_version.clone(),
            version_count: p.versions.len(),
            command_count: commands.len(),
            commands,
            installed: p.installed,
        }
    }
}

pub struct App {
    paths: Paths,
    registry: Registry,
    plugins: Vec<PluginView>,
    list_state: ListState,
    mode: Mode,
    filter: Filter,
    input: String,
    message: Option<(String, bool)>, // (message, is_error)
    should_quit: bool,
    scroll_offset: u16,
    /// Available versions for rollback dialog
    rollback_versions: Vec<String>,
    rollback_selected: usize,
}

impl App {
    pub fn new(paths: Paths) -> Result<Self> {
        let mut registry = read_registry(paths.registry.as_ref())?;

        // Migrate existing config plugins to registry if needed
        let (_, config_content) = config::read_config(paths.config.as_ref())?;
        if !config_content.is_empty() {
            let config_plugins = config::list_plugins(&config_content)?;
            migrate_from_config(&mut registry, &config_plugins);
            write_registry(paths.registry.as_ref(), &registry)?;
        }

        let plugins = Self::filter_plugins(&registry, Filter::All);
        let mut list_state = ListState::default();
        if !plugins.is_empty() {
            list_state.select(Some(0));
        }

        Ok(Self {
            paths,
            registry,
            plugins,
            list_state,
            mode: Mode::Normal,
            filter: Filter::All,
            input: String::new(),
            message: None,
            should_quit: false,
            scroll_offset: 0,
            rollback_versions: Vec::new(),
            rollback_selected: 0,
        })
    }

    fn filter_plugins(registry: &Registry, filter: Filter) -> Vec<PluginView> {
        let mut plugins: Vec<PluginView> = registry
            .plugins
            .values()
            .filter(|p| match filter {
                Filter::All => true,
                Filter::Installed => p.installed,
                Filter::Available => !p.installed,
            })
            .map(PluginView::from)
            .collect();
        plugins.sort_by(|a, b| a.name.cmp(&b.name));
        plugins
    }

    fn refresh(&mut self) -> Result<()> {
        self.registry = read_registry(self.paths.registry.as_ref())?;

        // Also sync with config to update installed status
        let (_, config_content) = config::read_config(self.paths.config.as_ref())?;
        if !config_content.is_empty() {
            let config_plugins = config::list_plugins(&config_content)?;
            migrate_from_config(&mut self.registry, &config_plugins);
            write_registry(self.paths.registry.as_ref(), &self.registry)?;
        }

        self.plugins = Self::filter_plugins(&self.registry, self.filter);

        // Adjust selection if needed
        if self.plugins.is_empty() {
            self.list_state.select(None);
        } else if let Some(selected) = self.list_state.selected() {
            if selected >= self.plugins.len() {
                self.list_state.select(Some(self.plugins.len() - 1));
            }
        } else {
            self.list_state.select(Some(0));
        }
        Ok(())
    }

    fn apply_filter(&mut self) {
        self.plugins = Self::filter_plugins(&self.registry, self.filter);
        if self.plugins.is_empty() {
            self.list_state.select(None);
        } else {
            self.list_state.select(Some(0));
        }
    }

    fn selected_plugin(&self) -> Option<&PluginView> {
        self.list_state.selected().and_then(|i| self.plugins.get(i))
    }

    fn next(&mut self) {
        if self.plugins.is_empty() {
            return;
        }
        let i = match self.list_state.selected() {
            Some(i) => {
                if i >= self.plugins.len() - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.list_state.select(Some(i));
    }

    fn previous(&mut self) {
        if self.plugins.is_empty() {
            return;
        }
        let i = match self.list_state.selected() {
            Some(i) => {
                if i == 0 {
                    self.plugins.len() - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.list_state.select(Some(i));
    }

    fn enable_selected(&mut self) -> Result<()> {
        if let Some(plugin) = self.selected_plugin() {
            if plugin.installed {
                self.message = Some((
                    format!("Plugin '{}' is already installed", plugin.name),
                    true,
                ));
                return Ok(());
            }

            let name = plugin.name.clone();
            let (config_path, config_content) = config::read_config(self.paths.config.as_ref())?;

            // Build plugin TOML from registry
            let reg_plugin = self.registry.plugins.get(&name).unwrap();
            let plugin_toml = build_plugin_toml(reg_plugin);

            // Add to config
            let new_config = config::add_plugins(
                &config_content,
                &plugin_toml,
                reg_plugin.source.as_deref(),
                Some(&reg_plugin.active_version),
            )?;
            config::write_config(&config_path, &new_config)?;

            // Mark as installed
            mark_installed(&mut self.registry, &name)?;
            write_registry(self.paths.registry.as_ref(), &self.registry)?;

            self.message = Some((format!("Enabled plugin: {}", name), false));
            self.refresh()?;
        }
        Ok(())
    }

    fn disable_selected(&mut self) -> Result<()> {
        if let Some(plugin) = self.selected_plugin() {
            if !plugin.installed {
                self.message = Some((format!("Plugin '{}' is not installed", plugin.name), true));
                return Ok(());
            }

            let name = plugin.name.clone();
            let (config_path, config_content) = config::read_config(self.paths.config.as_ref())?;

            // Remove all commands from config
            let mut current_config = config_content;
            for (cmd_name, _, _, _) in &plugin.commands {
                if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                    current_config = new_config;
                }
            }
            config::write_config(&config_path, &current_config)?;

            // Mark as uninstalled
            mark_uninstalled(&mut self.registry, &name)?;
            write_registry(self.paths.registry.as_ref(), &self.registry)?;

            self.message = Some((format!("Disabled plugin: {}", name), false));
            self.refresh()?;
        }
        Ok(())
    }

    fn purge_selected(&mut self) -> Result<()> {
        if let Some(plugin) = self.selected_plugin() {
            let name = plugin.name.clone();

            // If installed, remove all commands from config first
            if plugin.installed {
                let (config_path, config_content) =
                    config::read_config(self.paths.config.as_ref())?;
                let mut current_config = config_content;
                for (cmd_name, _, _, _) in &plugin.commands {
                    if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                        current_config = new_config;
                    }
                }
                config::write_config(&config_path, &current_config)?;
            }

            // Remove from registry
            remove_from_registry(&mut self.registry, &name)?;
            write_registry(self.paths.registry.as_ref(), &self.registry)?;

            self.message = Some((format!("Purged plugin: {}", name), false));
            self.refresh()?;
        }
        Ok(())
    }

    fn reinstall_all(&mut self) -> Result<()> {
        let (config_path, config_content) = config::read_config(self.paths.config.as_ref())?;

        // Get installed plugins from registry
        let installed: Vec<_> = self
            .registry
            .plugins
            .values()
            .filter(|p| p.installed)
            .cloned()
            .collect();

        if installed.is_empty() {
            self.message = Some(("No installed plugins to reinstall".to_string(), true));
            return Ok(());
        }

        let mut current_config = config_content;
        let mut reinstalled = 0;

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
            if let Ok(new_config) = config::add_plugins(
                &current_config,
                &plugin_toml,
                plugin.source.as_deref(),
                Some(&plugin.active_version),
            ) {
                current_config = new_config;
                reinstalled += 1;
            }
        }

        // Write the updated config
        config::write_config(&config_path, &current_config)?;

        self.message = Some((format!("Reinstalled {} plugin(s)", reinstalled), false));
        self.refresh()?;
        Ok(())
    }

    fn rollback_selected(&mut self) -> Result<()> {
        if let Some(plugin) = self.selected_plugin() {
            let name = plugin.name.clone();
            if let Some(version) = self.rollback_versions.get(self.rollback_selected) {
                let version = version.clone();

                let was_installed = plugin.installed;

                // Perform rollback in registry
                rollback(&mut self.registry, &name, &version)?;

                // If installed, reinstall with new version
                if was_installed {
                    let (config_path, config_content) =
                        config::read_config(self.paths.config.as_ref())?;

                    let reg_plugin = self.registry.plugins.get(&name).unwrap();

                    // Remove all commands from all versions
                    let all_cmd_names: Vec<String> = reg_plugin
                        .versions
                        .values()
                        .flat_map(|v| v.commands.keys().cloned())
                        .collect();

                    let mut current_config = config_content;
                    for cmd_name in &all_cmd_names {
                        if let Ok(new_config) = config::remove_plugin(&current_config, cmd_name) {
                            current_config = new_config;
                        }
                    }

                    // Re-add with new active version
                    let plugin_toml = build_plugin_toml(reg_plugin);
                    let new_config = config::add_plugins(
                        &current_config,
                        &plugin_toml,
                        reg_plugin.source.as_deref(),
                        Some(&version),
                    )?;
                    config::write_config(&config_path, &new_config)?;
                }

                write_registry(self.paths.registry.as_ref(), &self.registry)?;

                self.message = Some((
                    format!("Rolled back '{}' to v{}", name, version),
                    false,
                ));
                self.refresh()?;
            }
        }
        Ok(())
    }

    fn add_plugin(&mut self) -> Result<()> {
        let source = self.input.trim();
        if source.is_empty() {
            self.message = Some(("No source provided".to_string(), true));
            return Ok(());
        }

        let (config_path, config_content) = config::read_config(self.paths.config.as_ref())?;

        let result = if source.starts_with("http://") || source.starts_with("https://") {
            let url = crate::github::to_raw_url(source);
            match crate::github::fetch_url(&url) {
                Ok(content) => {
                    // Check for [plugin] metadata
                    let plugin_meta = config::parse_plugin_meta(&content).ok().flatten();

                    // Add to registry
                    if let Ok(parsed) = parse_plugins_from_content(&content) {
                        if let Some(ref meta) = plugin_meta {
                            let mut commands = std::collections::HashMap::new();
                            for (name, description, key, lua) in parsed {
                                commands.insert(
                                    name,
                                    PluginCommand {
                                        description,
                                        key,
                                        lua,
                                    },
                                );
                            }
                            registry::add_to_registry(
                                &mut self.registry,
                                &meta.name,
                                meta.description.clone(),
                                Some(source.to_string()),
                                meta.version.clone(),
                                commands,
                                true,
                            );
                        } else {
                            for (name, description, key, lua) in parsed {
                                registry::add_standalone_to_registry(
                                    &mut self.registry,
                                    &name,
                                    description,
                                    Some(source.to_string()),
                                    None,
                                    key,
                                    lua,
                                    true,
                                );
                            }
                        }
                        write_registry(self.paths.registry.as_ref(), &self.registry)?;
                    }
                    let version = plugin_meta.as_ref().map(|m| m.version.as_str());
                    config::add_plugins(&config_content, &content, Some(source), version)
                }
                Err(e) => Err(e),
            }
        } else {
            let path = std::path::PathBuf::from(source);
            if !path.exists() {
                Err(anyhow::anyhow!("File not found: {}", source))
            } else {
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        // Check for [plugin] metadata
                        let plugin_meta = config::parse_plugin_meta(&content).ok().flatten();

                        // Add to registry
                        if let Ok(parsed) = parse_plugins_from_content(&content) {
                            if let Some(ref meta) = plugin_meta {
                                let mut commands = std::collections::HashMap::new();
                                for (name, description, key, lua) in parsed {
                                    commands.insert(
                                        name,
                                        PluginCommand {
                                            description,
                                            key,
                                            lua,
                                        },
                                    );
                                }
                                registry::add_to_registry(
                                    &mut self.registry,
                                    &meta.name,
                                    meta.description.clone(),
                                    None,
                                    meta.version.clone(),
                                    commands,
                                    true,
                                );
                            } else {
                                for (name, description, key, lua) in parsed {
                                    registry::add_standalone_to_registry(
                                        &mut self.registry,
                                        &name,
                                        description,
                                        None,
                                        None,
                                        key,
                                        lua,
                                        true,
                                    );
                                }
                            }
                            write_registry(self.paths.registry.as_ref(), &self.registry)?;
                        }
                        let version = plugin_meta.as_ref().map(|m| m.version.as_str());
                        config::add_plugins(&config_content, &content, None, version)
                    }
                    Err(e) => Err(e.into()),
                }
            }
        };

        match result {
            Ok(new_config) => {
                config::write_config(&config_path, &new_config)?;
                self.message = Some(("Plugin(s) added successfully".to_string(), false));
                self.refresh()?;
            }
            Err(e) => {
                self.message = Some((format!("Error: {}", e), true));
            }
        }

        self.input.clear();
        Ok(())
    }

    fn handle_key(&mut self, key: KeyCode) -> Result<()> {
        match self.mode {
            Mode::Normal => match key {
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Char('j') | KeyCode::Down => self.next(),
                KeyCode::Char('k') | KeyCode::Up => self.previous(),
                KeyCode::Char('e') => {
                    // Enable plugin
                    if self.selected_plugin().is_some() {
                        self.enable_selected()?;
                    }
                }
                KeyCode::Char('d') => {
                    // Disable plugin (with confirmation if installed)
                    if let Some(plugin) = self.selected_plugin() {
                        if plugin.installed {
                            self.mode = Mode::ConfirmRemove;
                        } else {
                            self.message = Some((
                                format!("Plugin '{}' is not installed", plugin.name),
                                true,
                            ));
                        }
                    }
                }
                KeyCode::Char('p') => {
                    // Purge plugin (complete removal)
                    if self.selected_plugin().is_some() {
                        self.mode = Mode::ConfirmPurge;
                    }
                }
                KeyCode::Char('f') => {
                    // Toggle filter
                    self.filter = self.filter.next();
                    self.apply_filter();
                    self.message = Some((format!("Filter: {}", self.filter.label()), false));
                }
                KeyCode::Char('a') => {
                    self.mode = Mode::AddPlugin;
                    self.input.clear();
                }
                KeyCode::Char('r') => {
                    self.refresh()?;
                    self.message = Some(("Refreshed plugin list".to_string(), false));
                }
                KeyCode::Char('R') => {
                    // Reinstall all plugins
                    self.mode = Mode::ConfirmReinstall;
                }
                KeyCode::Char('b') => {
                    // Rollback to previous version
                    if let Some(plugin) = self.selected_plugin() {
                        if plugin.version_count > 1 {
                            // Collect non-active versions
                            if let Some(reg_plugin) = self.registry.plugins.get(&plugin.name) {
                                self.rollback_versions = reg_plugin
                                    .versions
                                    .keys()
                                    .filter(|v| *v != &reg_plugin.active_version)
                                    .cloned()
                                    .collect();
                                self.rollback_versions.sort();
                                self.rollback_versions.reverse(); // newest first
                                if !self.rollback_versions.is_empty() {
                                    self.rollback_selected = 0;
                                    self.mode = Mode::ConfirmRollback;
                                }
                            }
                        } else {
                            self.message = Some((
                                format!("Plugin '{}' has only one version", plugin.name),
                                true,
                            ));
                        }
                    }
                }
                KeyCode::Char('i') | KeyCode::Enter => {
                    if self.selected_plugin().is_some() {
                        self.mode = Mode::Inspect;
                        self.scroll_offset = 0;
                    }
                }
                KeyCode::Char('?') => {
                    self.mode = Mode::Help;
                    self.scroll_offset = 0;
                }
                _ => {}
            },
            Mode::AddPlugin => match key {
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    self.input.clear();
                }
                KeyCode::Enter => {
                    self.add_plugin()?;
                    self.mode = Mode::Normal;
                }
                KeyCode::Backspace => {
                    self.input.pop();
                }
                KeyCode::Char(c) => {
                    self.input.push(c);
                }
                _ => {}
            },
            Mode::ConfirmRemove => match key {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.disable_selected()?;
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.mode = Mode::Normal;
                }
                _ => {}
            },
            Mode::ConfirmPurge => match key {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.purge_selected()?;
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.mode = Mode::Normal;
                }
                _ => {}
            },
            Mode::ConfirmReinstall => match key {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.reinstall_all()?;
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.mode = Mode::Normal;
                }
                _ => {}
            },
            Mode::ConfirmRollback => match key {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.rollback_selected()?;
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if self.rollback_selected < self.rollback_versions.len().saturating_sub(1) {
                        self.rollback_selected += 1;
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.rollback_selected = self.rollback_selected.saturating_sub(1);
                }
                _ => {}
            },
            Mode::Inspect => match key {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    self.scroll_offset = self.scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.scroll_offset = self.scroll_offset.saturating_sub(1);
                }
                KeyCode::Char('g') => {
                    self.scroll_offset = 0;
                }
                KeyCode::Char('G') => {
                    // Scroll to bottom - set a large value, will be clamped in render
                    self.scroll_offset = u16::MAX;
                }
                _ => {}
            },
            Mode::Help => match key {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char('?') => {
                    self.mode = Mode::Normal;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    self.scroll_offset = self.scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.scroll_offset = self.scroll_offset.saturating_sub(1);
                }
                _ => {}
            },
        }
        Ok(())
    }
}

pub fn run(paths: Paths) -> Result<()> {
    // Setup terminal
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Create app and run
    let mut app = App::new(paths)?;
    let res = run_app(&mut terminal, &mut app);

    // Restore terminal
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    res
}

fn run_app(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| ui(f, app))?;

        if let Event::Key(key) = event::read()? {
            if key.kind == KeyEventKind::Press {
                app.handle_key(key.code)?;
            }
        }

        if app.should_quit {
            return Ok(());
        }
    }
}

fn ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Title
            Constraint::Min(5),    // Plugin list
            Constraint::Length(3), // Message/status
            Constraint::Length(1), // Help
        ])
        .split(f.area());

    // Title with filter indicator
    let title = Paragraph::new(format!(
        "jjui Plugin Manager [Filter: {}]",
        app.filter.label()
    ))
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
    .block(Block::default().borders(Borders::ALL));
    f.render_widget(title, chunks[0]);

    // Plugin list - now shows plugin-level entries
    let items: Vec<ListItem> = app
        .plugins
        .iter()
        .map(|p| {
            let status = if p.installed {
                Span::styled("[INSTALLED]", Style::default().fg(Color::Green))
            } else {
                Span::styled("[AVAILABLE]", Style::default().fg(Color::Yellow))
            };

            let version_str = format!(" v{}", p.active_version);

            let cmd_info = format!(
                " ({} cmd{})",
                p.command_count,
                if p.command_count == 1 { "" } else { "s" }
            );

            let ver_count = if p.version_count > 1 {
                format!(" [{} ver]", p.version_count)
            } else {
                String::new()
            };

            let mut lines = vec![Line::from(vec![
                Span::styled(&p.name, Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(version_str, Style::default().fg(Color::Magenta)),
                Span::styled(cmd_info, Style::default().fg(Color::DarkGray)),
                Span::styled(ver_count, Style::default().fg(Color::Blue)),
                Span::raw(" "),
                status,
            ])];

            // Add description on second line if available
            if let Some(ref desc) = p.description {
                lines.push(Line::from(Span::styled(
                    format!("  {}", desc),
                    Style::default().fg(Color::DarkGray),
                )));
            }

            ListItem::new(lines)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("Plugins ({})", app.plugins.len())),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");

    f.render_stateful_widget(list, chunks[1], &mut app.list_state);

    // Message/status area
    let message_block = Block::default().borders(Borders::ALL).title("Status");
    let message_text = if let Some((ref msg, is_error)) = app.message {
        let style = if is_error {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Green)
        };
        Paragraph::new(msg.as_str()).style(style)
    } else {
        Paragraph::new("")
    };
    f.render_widget(message_text.block(message_block), chunks[2]);

    // Help bar
    let help_text = match app.mode {
        Mode::Normal => "?: Help | j/k: Navigate | i: Inspect | e: Enable | d: Disable | p: Purge | b: Rollback | a: Add | R: Reinstall | f: Filter | q: Quit",
        Mode::AddPlugin => "Enter: Confirm | Esc: Cancel",
        Mode::ConfirmRemove => "y: Confirm disable | n/Esc: Cancel",
        Mode::ConfirmPurge => "y: Confirm purge (removes completely) | n/Esc: Cancel",
        Mode::ConfirmReinstall => "y: Reinstall all plugins | n/Esc: Cancel",
        Mode::ConfirmRollback => "j/k: Select version | y/Enter: Confirm | n/Esc: Cancel",
        Mode::Inspect => "j/k: Scroll | g/G: Top/Bottom | Esc/q: Close",
        Mode::Help => "j/k: Scroll | Esc/q/?: Close",
    };
    let help = Paragraph::new(help_text).style(Style::default().fg(Color::DarkGray));
    f.render_widget(help, chunks[3]);

    // Render dialogs
    match app.mode {
        Mode::AddPlugin => render_add_dialog(f, app),
        Mode::ConfirmRemove => render_confirm_dialog(f, app, "Disable", "disable"),
        Mode::ConfirmPurge => render_confirm_dialog(f, app, "Purge", "purge (remove completely)"),
        Mode::ConfirmReinstall => render_reinstall_dialog(f, app),
        Mode::ConfirmRollback => render_rollback_dialog(f, app),
        Mode::Inspect => render_inspect_dialog(f, app),
        Mode::Help => render_help_dialog(f, app),
        Mode::Normal => {}
    }
}

fn render_add_dialog(f: &mut Frame, app: &App) {
    let area = centered_rect(60, 20, f.area());
    f.render_widget(Clear, area);

    let block = Block::default()
        .title("Add Plugin")
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Length(2), Constraint::Length(3)])
        .split(inner);

    let label = Paragraph::new("Enter file path or GitHub URL:");
    f.render_widget(label, chunks[0]);

    let input = Paragraph::new(app.input.as_str())
        .style(Style::default().fg(Color::Yellow))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(input, chunks[1]);
}

fn render_confirm_dialog(f: &mut Frame, app: &App, action: &str, action_desc: &str) {
    let area = centered_rect(50, 20, f.area());
    f.render_widget(Clear, area);

    let plugin_name = app
        .selected_plugin()
        .map(|p| p.name.as_str())
        .unwrap_or("unknown");

    let text = vec![
        Line::from(""),
        Line::from(vec![
            Span::raw(format!("{} plugin ", action)),
            Span::styled(plugin_name, Style::default().fg(Color::Yellow)),
            Span::raw("?"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            format!("Press 'y' to {}, 'n' to cancel", action_desc),
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let block = Block::default()
        .title(format!("Confirm {}", action))
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let paragraph = Paragraph::new(text).block(block);
    f.render_widget(paragraph, area);
}

fn render_reinstall_dialog(f: &mut Frame, app: &App) {
    let area = centered_rect(50, 25, f.area());
    f.render_widget(Clear, area);

    let installed_count = app.registry.plugins.values().filter(|p| p.installed).count();

    let text = vec![
        Line::from(""),
        Line::from("Reinstall all installed plugins?"),
        Line::from(""),
        Line::from(vec![
            Span::raw("This will re-apply transformation logic to "),
            Span::styled(
                format!("{}", installed_count),
                Style::default().fg(Color::Yellow),
            ),
            Span::raw(" plugin(s)."),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Press 'y' to reinstall, 'n' to cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let block = Block::default()
        .title("Reinstall All")
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let paragraph = Paragraph::new(text).block(block);
    f.render_widget(paragraph, area);
}

fn render_rollback_dialog(f: &mut Frame, app: &App) {
    let area = centered_rect(50, 30, f.area());
    f.render_widget(Clear, area);

    let plugin_name = app
        .selected_plugin()
        .map(|p| p.name.as_str())
        .unwrap_or("unknown");

    let active_version = app
        .selected_plugin()
        .map(|p| p.active_version.as_str())
        .unwrap_or("?");

    let mut text = vec![
        Line::from(""),
        Line::from(vec![
            Span::raw("Rollback "),
            Span::styled(plugin_name, Style::default().fg(Color::Yellow)),
            Span::raw(format!(" (current: v{})", active_version)),
        ]),
        Line::from(""),
        Line::from("Select version:"),
        Line::from(""),
    ];

    for (i, ver) in app.rollback_versions.iter().enumerate() {
        let style = if i == app.rollback_selected {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let prefix = if i == app.rollback_selected {
            "> "
        } else {
            "  "
        };
        text.push(Line::from(Span::styled(
            format!("{}v{}", prefix, ver),
            style,
        )));
    }

    text.push(Line::from(""));
    text.push(Line::from(Span::styled(
        "j/k: select | y/Enter: confirm | n/Esc: cancel",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .title("Rollback Version")
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let paragraph = Paragraph::new(text).block(block);
    f.render_widget(paragraph, area);
}

fn render_inspect_dialog(f: &mut Frame, app: &App) {
    let area = centered_rect(80, 80, f.area());
    f.render_widget(Clear, area);

    let plugin = match app.selected_plugin() {
        Some(p) => p,
        None => return,
    };

    let status_text = if plugin.installed {
        "INSTALLED"
    } else {
        "AVAILABLE"
    };

    let block = Block::default()
        .title(format!("Plugin: {} [{}]", plugin.name, status_text))
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let inner = block.inner(area);
    f.render_widget(block, area);

    // Build all content as lines for scrolling
    let mut all_lines: Vec<Line> = Vec::new();

    // Info section
    let source_str = plugin
        .source
        .as_ref()
        .map(|s| s.as_str())
        .unwrap_or("(local/unknown)");

    let desc_str = plugin
        .description
        .as_ref()
        .map(|s| s.as_str())
        .unwrap_or("(no description)");

    let status_style = if plugin.installed {
        Style::default().fg(Color::Green)
    } else {
        Style::default().fg(Color::Yellow)
    };

    all_lines.push(Line::from(vec![
        Span::styled("Name:    ", Style::default().fg(Color::Cyan)),
        Span::raw(&plugin.name),
    ]));
    all_lines.push(Line::from(vec![
        Span::styled("Status:  ", Style::default().fg(Color::Cyan)),
        Span::styled(status_text, status_style),
    ]));
    all_lines.push(Line::from(vec![
        Span::styled("Desc:    ", Style::default().fg(Color::Cyan)),
        Span::raw(desc_str),
    ]));
    all_lines.push(Line::from(vec![
        Span::styled("Version: ", Style::default().fg(Color::Cyan)),
        Span::raw(format!(
            "{} ({} version{})",
            &plugin.active_version,
            plugin.version_count,
            if plugin.version_count == 1 { "" } else { "s" }
        )),
    ]));
    all_lines.push(Line::from(vec![
        Span::styled("Source:  ", Style::default().fg(Color::Cyan)),
        Span::styled(source_str, Style::default().fg(Color::Yellow)),
    ]));
    all_lines.push(Line::from(vec![
        Span::styled("Commands:", Style::default().fg(Color::Cyan)),
        Span::raw(format!(" {}", plugin.command_count)),
    ]));
    all_lines.push(Line::from(""));

    // Commands section
    for (cmd_name, cmd_desc, cmd_key, cmd_lua) in &plugin.commands {
        let key_str = cmd_key
            .as_ref()
            .map(|k| k.join(" "))
            .unwrap_or_else(|| "-".to_string());

        all_lines.push(Line::from(Span::styled(
            format!("Command: {} [{}]", cmd_name, key_str),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));

        if let Some(desc) = cmd_desc {
            all_lines.push(Line::from(Span::styled(
                format!("  {}", desc),
                Style::default().fg(Color::DarkGray),
            )));
        }

        all_lines.push(Line::from(""));

        // Lua code with line numbers
        for (i, line) in cmd_lua.lines().enumerate() {
            all_lines.push(Line::from(vec![
                Span::styled(
                    format!("{:4} ", i + 1),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::raw(line),
            ]));
        }

        all_lines.push(Line::from(""));
    }

    let total_lines = all_lines.len() as u16;
    let visible_height = inner.height;
    let max_scroll = total_lines.saturating_sub(visible_height);
    let scroll_offset = app.scroll_offset.min(max_scroll);

    let content = Paragraph::new(all_lines)
        .scroll((scroll_offset, 0))
        .wrap(Wrap { trim: false });

    f.render_widget(content, inner);
}

fn render_help_dialog(f: &mut Frame, app: &App) {
    let area = centered_rect(70, 80, f.area());
    f.render_widget(Clear, area);

    let block = Block::default()
        .title("Help - jjui Plugin Manager")
        .borders(Borders::ALL)
        .style(Style::default().bg(Color::Black));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let help_content = vec![
        Line::from(Span::styled(
            "Navigation",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  j / Down  ", Style::default().fg(Color::Yellow)),
            Span::raw("Move down in the plugin list"),
        ]),
        Line::from(vec![
            Span::styled("  k / Up    ", Style::default().fg(Color::Yellow)),
            Span::raw("Move up in the plugin list"),
        ]),
        Line::from(vec![
            Span::styled("  i / Enter ", Style::default().fg(Color::Yellow)),
            Span::raw("Inspect selected plugin (view details and code)"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Plugin Management",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  e         ", Style::default().fg(Color::Yellow)),
            Span::raw("Enable plugin (install to config)"),
        ]),
        Line::from(vec![
            Span::styled("  d         ", Style::default().fg(Color::Yellow)),
            Span::raw("Disable plugin (remove from config, keep in registry)"),
        ]),
        Line::from(vec![
            Span::styled("  p         ", Style::default().fg(Color::Yellow)),
            Span::raw("Purge plugin (remove from config and registry)"),
        ]),
        Line::from(vec![
            Span::styled("  a         ", Style::default().fg(Color::Yellow)),
            Span::raw("Add plugin from file or URL"),
        ]),
        Line::from(vec![
            Span::styled("  b         ", Style::default().fg(Color::Yellow)),
            Span::raw("Rollback to a previous version"),
        ]),
        Line::from(vec![
            Span::styled("  R         ", Style::default().fg(Color::Yellow)),
            Span::raw("Reinstall all plugins (re-apply transformations)"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Filtering & Refresh",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  f         ", Style::default().fg(Color::Yellow)),
            Span::raw("Toggle filter (All -> Installed -> Available)"),
        ]),
        Line::from(vec![
            Span::styled("  r         ", Style::default().fg(Color::Yellow)),
            Span::raw("Refresh plugin list from disk"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Other",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  ?         ", Style::default().fg(Color::Yellow)),
            Span::raw("Show this help"),
        ]),
        Line::from(vec![
            Span::styled("  q         ", Style::default().fg(Color::Yellow)),
            Span::raw("Quit"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Plugin States",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [INSTALLED]  ", Style::default().fg(Color::Green)),
            Span::raw("Plugin is in jjui config (active)"),
        ]),
        Line::from(vec![
            Span::styled("  [AVAILABLE]  ", Style::default().fg(Color::Yellow)),
            Span::raw("Plugin is in registry but not installed"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "CLI Commands",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("  jjui-pm list                  List installed plugins"),
        Line::from("  jjui-pm add <file|url>        Add and install plugin"),
        Line::from("  jjui-pm enable <name>         Enable plugin from registry"),
        Line::from("  jjui-pm disable <name>        Disable plugin (keep in registry)"),
        Line::from("  jjui-pm remove <name>         Remove from config"),
        Line::from("  jjui-pm remove <name> --purge Remove from config and registry"),
        Line::from("  jjui-pm reinstall             Reinstall all plugins"),
        Line::from("  jjui-pm rollback <name> <ver> Rollback to a previous version"),
        Line::from("  jjui-pm registry list         List all registry plugins"),
        Line::from("  jjui-pm registry show <name>  Show plugin details"),
        Line::from(""),
        Line::from(Span::styled(
            "Testing Options",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("  --config <path>    Override config file path"),
        Line::from("  --registry <path>  Override registry file path"),
    ];

    let total_lines = help_content.len() as u16;
    let visible_height = inner.height;
    let max_scroll = total_lines.saturating_sub(visible_height);
    let scroll_offset = app.scroll_offset.min(max_scroll);

    let help = Paragraph::new(help_content)
        .scroll((scroll_offset, 0))
        .wrap(Wrap { trim: false });

    f.render_widget(help, inner);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

/// Parse plugins from TOML content
fn parse_plugins_from_content(
    content: &str,
) -> Result<Vec<(String, Option<String>, Option<Vec<String>>, String)>> {
    use toml_edit::DocumentMut;

    let doc: DocumentMut = content.parse()?;

    let Some(custom_commands) = doc.get("custom_commands") else {
        anyhow::bail!("No [custom_commands] section found");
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

            let key = table.get("key").and_then(|k| {
                k.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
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

/// Build TOML content for all commands in a plugin's active version
fn build_plugin_toml(plugin: &RegistryPlugin) -> String {
    use std::fmt::Write;

    let mut toml = String::new();

    let Some(commands) = get_active_commands(plugin) else {
        return toml;
    };

    let mut cmd_names: Vec<_> = commands.keys().collect();
    cmd_names.sort();

    for cmd_name in cmd_names {
        let cmd = &commands[cmd_name];

        writeln!(toml, "[custom_commands.{}]", cmd_name).unwrap();

        if let Some(ref desc) = cmd.description {
            writeln!(toml, "description = \"{}\"", desc.replace('"', "\\\"")).unwrap();
        }

        if let Some(ref key) = cmd.key {
            let key_str: Vec<String> = key.iter().map(|k| format!("\"{}\"", k)).collect();
            writeln!(toml, "key = [{}]", key_str.join(", ")).unwrap();
        }

        writeln!(toml, "lua = '''").unwrap();
        write!(toml, "{}", cmd.lua).unwrap();
        if !cmd.lua.ends_with('\n') {
            writeln!(toml).unwrap();
        }
        writeln!(toml, "'''").unwrap();
        writeln!(toml).unwrap();
    }

    toml
}
