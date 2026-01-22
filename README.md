# jjui-pm

A CLI plugin manager for [jjui](https://github.com/idursun/jjui), a TUI for [Jujutsu](https://github.com/jj-vcs/jj) version control. Manages Lua plugins by reading and modifying `~/.config/jjui/config.toml`.

## Installation

```bash
cargo install --path .
```

## Usage

Run `jjui-pm` with no arguments to launch the interactive TUI, or use a subcommand:

```bash
jjui-pm              # Launch interactive TUI
jjui-pm list         # List installed plugins
jjui-pm add <source> # Add a plugin from a local file or GitHub URL
jjui-pm remove <name> # Remove an installed plugin
```

### Adding plugins

```bash
# From a local file
jjui-pm add ./my-plugin.toml

# From a GitHub URL
jjui-pm add https://github.com/owner/repo/blob/main/plugin.toml

# Add to registry without installing
jjui-pm add ./my-plugin.toml --no-install
```

### Enable / Disable

Plugins in the registry can be toggled without removing them:

```bash
jjui-pm enable <name>   # Install a plugin from the registry into config
jjui-pm disable <name>  # Remove from config, keep in registry
```

### Registry management

```bash
jjui-pm registry list [--installed|--available]
jjui-pm registry show <name>
jjui-pm registry add <source>
jjui-pm registry remove <name>
```

### Repository sources

Register GitHub repos to discover and sync plugins:

```bash
jjui-pm repo add owner/repo       # Register and sync a repo
jjui-pm repo list                  # List registered repos
jjui-pm repo remove owner/repo    # Unregister a repo
jjui-pm repo sync [owner/repo]    # Re-fetch plugins from repos
```

### Other commands

```bash
jjui-pm search <repo-url>             # List available plugins in a GitHub repo
jjui-pm reinstall                      # Re-apply all installed plugins to config
jjui-pm rollback <name> <version>      # Roll back a plugin to a previous version
```

## Plugin format

Plugins are TOML files containing `[custom_commands]` sections:

```toml
[custom_commands.my_plugin]
description = "Brief description of what this plugin does"
key = ["m", "p"]
lua = '''
-- Lua code here
'''
```

A `[plugin]` metadata section can group multiple commands under a single plugin name with versioning:

```toml
[plugin]
name = "my-plugin"
description = "A collection of useful commands"
version = "1.0.0"

[custom_commands.command_one]
key = ["c", "o"]
lua = '''
-- ...
'''

[custom_commands.command_two]
key = ["c", "t"]
lua = '''
-- ...
'''
```

## TUI keybindings

| Key | Action |
|-----|--------|
| `j`/`k` or arrows | Navigate plugin list |
| `i` or `Enter` | Inspect selected plugin |
| `a` | Add plugin (enter file path or URL) |
| `d` | Delete selected plugin (with confirmation) |
| `r` | Refresh plugin list |
| `q` | Quit |

**Inspect mode:**

| Key | Action |
|-----|--------|
| `j`/`k` | Scroll Lua code |
| `g`/`G` | Jump to top/bottom |
| `Esc` or `q` | Close |

## Global options

```
--config <path>     Override config file path (default: ~/.config/jjui/config.toml)
--registry <path>   Override registry file path (default: ~/.config/jjui/registry.toml)
```
