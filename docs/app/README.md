# Harbor Application Guide

English | [Chinese (zh-CN)](../zh-CN/app/README.md)

Harbor is a Windows-first, GPU-accelerated terminal application featuring a client-server daemon with a resident system tray, vertical tabs with collapsible tab groups (per-group working directory inheritance, Edge-style drag-to-reorder and dwell hover-to-group, and isolated `tab-groups.json` persistence), tabbed split-pane workspaces, configurable shortcuts, TOML live reload, shell-integration workflows, and current-session search.

| I want to… | Read |
| --- | --- |
| Launch Harbor, work with tabs/panes, copy/paste, or search output | [Getting started](getting-started.md) |
| Change fonts, colors, shell launch settings, profiles, or reload rules | [Configuration reference](configuration.md) |
| Look up a command ID, palette behavior, or default shortcut | [Commands and shortcuts](commands.md) |
| Script tabs, groups, panes, input, or capture output from the CLI | [CLI control plane](cli.md) |
| Split, focus, maximize, or close independent panes | [Pane workspaces](panes.md) |
| Export diagnostics, inspect logs, or solve startup/input issues | [Troubleshooting](troubleshooting.md) |
| Choose MSI vs. Portable ZIP, upgrade, or package a Windows build | [Windows releases](releases.md) |

## Scope and boundaries

- **Windows-first:** Harbor provides native Windows ConPTY sessions. Native Unix PTY spawning is not implemented; running WSL or SSH inside Windows sessions is supported within [terminal compatibility boundaries](../terminal/compatibility.md).
- **Opt-in shell integration:** Prompt navigation, command-output copying, and split-pane directory inheritance use standard OSC 133 and local OSC 7 sequences without injecting scripts into your shell profile automatically.
- **Engineering status:** For detailed implementation and verification coverage, see [development progress](../developer/progress.md).

For embedding Harbor's libraries in Rust applications, see the [Widget toolkit guide](../widget/README.md) and [Terminal core guide](../terminal/README.md).
