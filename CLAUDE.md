# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

jjui-pm is a CLI plugin manager for jjui (a TUI for Jujutsu version control). It manages Lua plugins by reading/modifying `~/.config/jjui/config.toml`.

## Build and Test Commands

```bash
cargo build --release    # Build release binary
cargo test               # Run unit tests
cargo run -- <command>   # Run during development
```

## Architecture

```
src/
├── main.rs      # CLI entry point (clap), command handlers
├── config.rs    # TOML config parsing/modification (toml_edit)
├── github.rs    # GitHub API/raw file fetching (reqwest), repo resolution/sync
├── plugin.rs    # Plugin metadata structures, marker comment parsing
└── tui.rs       # Interactive TUI (ratatui/crossterm)
```

**Key design decisions:**
- Uses `toml_edit` to preserve formatting and comments when modifying config
- Tracks plugin sources via marker comments: `# jjui-pm: plugin-name from source-url`
- Plugins use jjui v0.10+ format: `[[actions]]` entries with `name`, `lua`, optional `description`, plus separate `[[bindings]]` entries linking `key` → `action`
- Old `[custom_commands.NAME]` format (pre-v0.10) is still read for backward compatibility but converted to new format on write
- GitHub repos can be registered as plugin sources (`RepoSource` in registry) and synced to discover plugins

## Plugin Format (jjui v0.10+)

```toml
[plugin]
name = "my_plugin"
version = "1.0.0"
description = "Brief description"

[[actions]]
name = "my_action"
description = "What this action does"
lua = '''
-- Lua code here
'''

[[bindings]]
key = "m p"
action = "my_action"
```

Keys in `[[bindings]]` are space-separated strings (e.g. `"m p"` for a two-key sequence, `"m"` for a single key).

## CLI Commands

- (no args) or `tui` - Launch interactive TUI
- `list` - List installed plugins from config
- `add <file.toml|url>` - Add plugin from local file or GitHub URL
- `remove <name>` - Remove plugin by name
- `enable <name>` - Install a plugin from the registry into config
- `disable <name>` - Remove a plugin from config, keep in registry
- `search <repo-url>` - List available plugins in a GitHub repo
- `reinstall` - Re-apply all installed plugins to config
- `rollback <name> <version>` - Roll back a plugin to a previous version
- `registry list [--installed|--available]` - List plugins in the registry
- `registry show <name>` - Show plugin details from the registry
- `registry add <source>` - Add a plugin to registry without installing
- `registry remove <name>` - Remove a plugin from the registry
- `repo add <owner/repo|url>` - Register a GitHub repo and sync its plugins
- `repo list` - List registered repos
- `repo remove <owner/repo>` - Unregister a repo (plugins remain in registry)
- `repo sync [owner/repo]` - Re-fetch plugins from one or all registered repos

## TUI Keybindings

**Normal mode:**
- `j/k` or arrows - Navigate plugin list
- `i` or Enter - Inspect selected plugin (view details and Lua code)
- `a` - Add plugin (enter file path or URL)
- `d` - Delete selected plugin (with confirmation)
- `r` - Refresh plugin list
- `q` - Quit

**Inspect mode:**
- `j/k` - Scroll Lua code
- `g/G` - Jump to top/bottom
- `Esc` or `q` - Close
