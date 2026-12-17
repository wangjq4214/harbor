# ⚓ Harbor

English | [Chinese (zh-CN)](README.zh-CN.md)

Harbor is a Windows-first, GPU-accelerated terminal emulator written in Rust with `winit`, `wgpu`, DirectWrite text rendering, bundled ConPTY, a client-server daemon with a resident Windows system tray, and a declarative widget runtime.

[Download & Install](#download-and-install) · [User Guide](docs/app/README.md) · [Configuration](docs/app/configuration.md) · [Widget Toolkit](docs/widget/README.md) · [Terminal Core](docs/terminal/README.md) · [Documentation Index](docs/README.md)

---

## Highlights

- **Damage-aware GPU rendering:** Built on `wgpu` and DirectWrite with font fallback, color emoji presentation, Nerd Font icons, procedural box drawing, synchronized-output scheduling, and Windows Acrylic / liquid-glass overlay materials.
- **Client-server & resident system tray:** A background daemon (`harbor-server`) owns ConPTY child sessions, screen state, and a resident Windows system tray icon so closing the window does not terminate running shells.
- **Tabbed pane workspaces:** Split panes horizontally or vertically (`Ctrl+Shift+D` / `Ctrl+Shift+E`), focus, drag dividers, maximize/restore, and manage independent tabs.
- **Shell integration workflows:** Bounded OSC 133 prompt navigation (`Ctrl+Shift+Up` / `Down`), unwrapped command-output copy (`Ctrl+Shift+O`), tab-rail exit-status badges, and split-only validated local OSC 7 working-directory inheritance.
- **Rich input & protocol support:** Traditional VT, SGR/modern decorations, multi-encoding mouse reporting, focus reporting, bracketed paste with multiline confirmation, OSC 8 hyperlinks, host-authorized OSC 52 clipboard writes, plus transport-gated Kitty keyboard protocol and static Kitty graphics.
- **Command Palette, profiles & search:** Searchable command palette (`Ctrl+Shift+P`), named session profiles with Quick Save, and bounded current-session literal search (`Ctrl+Shift+F`) with match highlights and wraparound navigation.
- **Live TOML configuration:** Hot-reloaded user settings and keybindings on save (with manual retry via `Ctrl+Shift+R`) and non-mutating startup/reload recovery.
- **Built-in diagnostics:** Headless `harbor --diagnostics`, Command Palette diagnostic bundle export, bounded rolling logs (`harbor.log`), and redacted crash reports (`crash-*.log`).

> Harbor focuses on delivering a fast, reliable daily-use Windows terminal. Native Unix PTY spawning remains unimplemented (`crates/harbor-pty/src/unix.rs` is a stub); WSL and SSH inside Windows sessions are supported within documented [compatibility boundaries](docs/terminal/compatibility.md).

## Download and Install

Prebuilt Windows x64 preview packages are published on [GitHub Releases](https://github.com/wangjq4214/harbor/releases):

| Format | Filename | Best for |
| --- | --- | --- |
| **Windows Installer** | `harbor-<version>-windows-x64.msi` | Standard per-user or all-users installation with Start Menu and Uninstall entries; reads `~/.harbor/config.toml` |
| **Portable ZIP** | `harbor-<version>-windows-x64-portable.zip` | Self-contained directory with `harbor.portable`; reads `config.toml` next to `harbor.exe` |

> **Note on code signing:** Preview packages are currently **unsigned** and may trigger a Windows SmartScreen or unknown-publisher prompt. Verify the download source on GitHub Releases before running.

Keep `harbor.exe` together with its adjacent `conpty/` runtime directory (and `harbor-server.exe` when installed/extracted). See the [Windows release and upgrade guide](docs/app/releases.md) for scope, upgrades, and portable isolation rules.

## Quick Start & Configuration

### Common shortcuts

| Action | Default shortcut |
| --- | --- |
| New tab | `Ctrl+T` |
| Split left / right | `Ctrl+Shift+D` |
| Split top / bottom | `Ctrl+Shift+E` |
| Maximize / restore pane | `Ctrl+Shift+M` |
| Close pane / close tab | `Ctrl+W` / `Ctrl+Shift+W` |
| Command palette | `Ctrl+Shift+P` |
| Search in session | `Ctrl+Shift+F` |
| Previous / next prompt (OSC 133) | `Ctrl+Shift+Up` / `Ctrl+Shift+Down` |
| Copy last command output | `Ctrl+Shift+O` |
| Reload configuration | `Ctrl+Shift+R` |

See [Commands and shortcuts](docs/app/commands.md) for the full command catalog and keybinding grammar.

### Configuration file

- **Standard / MSI installs:** `~/.harbor/config.toml`
- **Portable ZIP:** `config.toml` in the same directory as the `harbor.exe` + `harbor.portable` marker

Start by copying [`config.example.toml`](config.example.toml) to your config path. Settings reload automatically on save; see the [Configuration reference](docs/app/configuration.md) for all options and live vs. restart behavior.

## Build from Source

Building and running an operational PTY session currently requires Windows (x64 MSVC toolchain and Visual Studio C++ build tools):

```powershell
./scripts/setup/fetch_conpty.ps1
cargo run
```

To build unsigned local Windows x64 MSI / Portable ZIP packages (`target/dist/`):

```powershell
./scripts/packaging/package_windows.ps1
# Or Portable ZIP only (no WiX / .NET SDK required):
./scripts/packaging/package_windows.ps1 -Format Zip
```

For contributor architecture notes, shared Cargo cache helpers, WASDK binding regeneration, testing suites, and hot-reload workflows, see the [Developer guide](docs/developer/README.md).

## Reusable Library Crates

Harbor's core subsystems are structured as pre-1.0 workspace libraries you can embed via path/revision dependencies:

- [`harbor-widget`](crates/harbor-widget/README.md) ([guide](docs/widget/README.md)) — declarative component tree, pull-based signals, flex layout, input routing, `wgpu` rendering, and optional `winit` window hosting.
- [`harbor-terminal`](crates/harbor-terminal/README.md) ([guide](docs/terminal/README.md)) — incremental VT/ANSI parser, terminal state & reflow, PTY I/O, input encoding, scheduling, and optional `wgpu` renderer.

## Documentation

- **End users:** [Application guide](docs/app/README.md) · [Getting started](docs/app/getting-started.md) · [Configuration](docs/app/configuration.md) · [Commands](docs/app/commands.md) · [Pane workspaces](docs/app/panes.md) · [Troubleshooting](docs/app/troubleshooting.md)
- **Embedders:** [Widget toolkit](docs/widget/README.md) · [Terminal core](docs/terminal/README.md) · [VT reference](docs/terminal/vt.md) · [Compatibility](docs/terminal/compatibility.md) · [Security](docs/terminal/security.md)
- **Contributors:** [Developer guide](docs/developer/README.md) · [Documentation index](docs/README.md)

## License

Harbor is licensed under the terms in [`LICENSE`](LICENSE).
