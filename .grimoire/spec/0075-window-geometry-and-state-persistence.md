# Window Geometry and State Persistence

**Spec ID:** 0075
**Status:** Draft
**Date:** 2026-12-22
**Sources:** GitHub Issue #338, `grimoire-refine` conversation handoff (2026-12-22), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md); affected surfaces: `crates/harbor-config/src/paths.rs`, `src/shell.rs`, `src/backdrop.rs`, `src/chrome.rs`

## Requirements

- **Persist last closed window geometry and maximized state:**
  - Save the window's normal (restored) bounds (position and size) and `maximized` state when the client window closes (via `WindowEvent::CloseRequested`, last-tab close, or `Shell::exiting`).
  - Optionally persist debounced updates after move/resize settles so abrupt exits lose less geometry state.
- **Exclude minimized state and sentinel coordinates:**
  - Never persist minimized state or minimized sentinel coordinates (such as `-32000`).
  - When closed while minimized, persist the pre-minimize normal bounds and whether the window restores maximized so reopening always produces a visible window.
- **Restore before first visible present across all reopen paths:**
  - Restore the saved normal bounds and maximized state when creating a new window via tray double-click, tray "Open / Focus", or launching a fresh Harbor client.
  - Apply geometry and maximized state before the window becomes visible (while `with_visible(false)` is active before first frame present in `src/shell.rs`) to avoid visible jump or flicker.
  - Unmaximizing a window that was restored maximized returns to the saved normal bounds.
- **Validate and fully clamp against connected monitors, work areas, and DPI scaling:**
  - Evaluate saved bounds against the currently connected monitors, work areas, and DPI scaling before applying them.
  - Select the monitor with the largest overlap with the saved bounds, or fall back to the nearest/primary monitor when completely off-screen.
  - If the saved width or height exceeds the target monitor's work area, shrink it to fit; clamp position so the entire window sits inside the target monitor's work area.
- **Respect storage and instance isolation via dedicated `window-state.json`:**
  - Store geometry in a dedicated `window-state.json` file without modifying `config.toml`, mirroring `tab-groups.json` path resolution:
    - Installed (`InstallMode::Installed` without raw pipe override): `~/.harbor/window-state.json`
    - Portable (`harbor.portable` beside the executable per [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md)): `<exe_dir>/window-state.json`
    - Non-portable Dev, NamedInstance, or raw-pipe override ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)): `~/.harbor/instances/<instance_key>/window-state.json`
- **Resilient fallback and non-fatal I/O:**
  - Missing, unreadable, or malformed `window-state.json` silently falls back to the existing default (`1200×600` logical size in `src/backdrop.rs` and OS default placement) without blocking startup.
  - Save failures are logged and never crash or block shutdown.
- **Always-on behavior and documentation:**
  - Enabled by default with no new `config.toml` toggle in v1.
  - Update user documentation describing `window-state.json` storage and isolation behavior.

## Solution

Keep window geometry persistence client-owned inside `harbor.exe`, aligning with [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) (which places OS window lifecycle in the thin client) and requiring zero `harbor-ipc` wire-protocol changes. Because tray double-click, tray "Open / Focus", and fresh launches all start a new `harbor.exe` window through `Shell::try_resume` when no window is attached, loading and saving `window-state.json` in the client uniformly covers every reopen path. Reuse `harbor-config/src/paths.rs` conventions (mirroring `tab-groups.json` helpers) to resolve Installed, Portable, and Dev/NamedInstance paths.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| State path resolution | `crates/harbor-config/src/paths.rs` → `harbor` client | Executable path, home directory, optional `instance_key` from `PipeEndpoint` | Isolated `window-state.json` path for Installed, Portable, and Dev/NamedInstance/raw-pipe modes without creating files |
| Geometry capture & persistence | `src/shell.rs` → client `window-state.json` module | Live window handle/placement on close (`CloseRequested`, command close, `Shell::exiting`) and optional debounced move/resize | Persisted normal (non-minimized, non-maximized) bounds and `maximized` flag; errors logged without blocking exit |
| Startup restore & work-area validation | Client `window-state.json` module + Win32 monitor/work-area query → `src/shell.rs` / `src/backdrop.rs` | Optional saved state and current connected monitors' work areas / DPI scaling | Fully clamped normal bounds and `maximized` flag applied while hidden before first visible present, or `1200×600` default fallback |

## End-to-End Tests

### Restore normal position and size across tray close and reopen
- **Given:** Harbor is open in a normal (non-maximized) state and moved/resized to a custom position and size.
- **When:** The user closes the window to the resident `harbor-server` tray and reopens via tray double-click, tray "Open / Focus", or a fresh `harbor.exe` launch.
- **Then:** The new window appears directly at the saved position and size without flashing at the default position.

### Restore maximized state and preserve normal bounds on unmaximize
- **Given:** Harbor starts at custom normal bounds and the user maximizes the window.
- **When:** The user closes the window and reopens Harbor, then clicks Restore/Unmaximize.
- **Then:** Harbor reopens maximized, and unmaximizing returns it to the previously saved normal bounds.

### Clamp oversized or off-screen bounds after monitor or DPI changes
- **Given:** `window-state.json` contains bounds located on a disconnected monitor, partially off-screen, or larger than the active monitor's work area.
- **When:** Harbor reopens under the new monitor layout, resolution, or DPI scaling.
- **Then:** Harbor selects the largest-overlap monitor (or nearest/primary monitor if off-screen), shrinks dimensions exceeding the work area, and clamps position so the entire window is visible inside the work area.

### Close while minimized preserves normal bounds and reopens visibly
- **Given:** Harbor is minimized from either a normal window or a maximized window.
- **When:** The user closes the window and reopens Harbor.
- **Then:** No minimized state or sentinel coordinates (e.g., `-32000`) are persisted, and Harbor reopens visibly with the pre-minimize normal bounds (and maximized state when it was maximized before minimizing).

### Portable and dev/named-instance isolation
- **Given:** `~/.harbor/window-state.json` exists with daily-driver bounds.
- **When:** A Portable Harbor instance (`harbor.portable`) or a Dev/NamedInstance/raw-pipe Harbor instance moves, resizes, and closes its window.
- **Then:** Portable writes only `<exe_dir>/window-state.json`, Dev/NamedInstance writes only `~/.harbor/instances/<instance_key>/window-state.json`, and neither mutates `~/.harbor/window-state.json` or `config.toml`.

### Missing or corrupted state file falls back cleanly
- **Given:** `window-state.json` is absent, empty, or contains invalid JSON/values.
- **When:** Harbor launches.
- **Then:** Startup succeeds silently using the default `1200×600` logical size and OS default placement.

## Decisions

- **Choice:** Full work-area clamping on restore (select largest-overlap or nearest/primary monitor, shrink oversized windows to work-area bounds, clamp position so the entire window is visible).
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22) for Issue #338.
- **Choice:** Always enabled by default with no `config.toml` toggle in v1, stored in dedicated `window-state.json`.
  - **Reason/source:** Confirmed during `grimoire-refine` discussion (2026-12-22), matching the dedicated local-state-file pattern of `tab-groups.json` ([ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md)).
- **Choice:** Client-owned persistence in `harbor.exe` with zero `harbor-ipc` changes, using Installed/Portable/Dev-instance path isolation.
  - **Reason/source:** Follows [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md) (client owns window lifecycle), [ADR 0057](../adr/0057-windows-installation-and-portable-isolation.md) (`harbor.portable` isolation), and [ADR 0131](../adr/0131-dev-and-named-instance-server-isolation.md) (`instances/<instance_key>/` isolation).

**Provisional assumptions (low-risk, reversible):**
- Use Win32 `GetWindowPlacement` / `SetWindowPlacement` (or equivalent normal-bounds tracking with work-area coordinate conversion) to capture and restore normal bounds and maximized state cleanly before first visible present.
- Optionally add debounced persistence after move/resize settles in addition to synchronous save on clean close.
- Write `window-state.json` via atomic temp-file replace or safe overwrite, logging and ignoring I/O failures.

## Test Plan

- **Unit tests:**
  - Geometry JSON serialization/deserialization, invalid/corrupted/missing fallback, and rejection of minimized sentinel state.
  - Monitor selection and full work-area clamping (single monitor, disconnected monitor fallback, negative multi-monitor coordinates, partially off-screen, oversized dimensions, and mixed-DPI scaling).
  - Maximized-state restoration metadata (including close-while-minimized preserving `restore_to_maximized` / normal bounds).
  - Path resolution for Installed, Portable (`harbor.portable`), and Dev/NamedInstance/raw-pipe `instance_key`.
- **Windows manual verification evidence:**
  - Move/resize window → close to tray → double-click tray icon → confirm exact position, size, and state restored.
  - Maximize → close to tray → reopen → confirm maximized, then unmaximize → confirm normal bounds restored.
  - Multi-monitor and DPI scaling check (moving between monitors/scales and simulating changed layout).
- **Quality gates:**
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
- **Documentation:**
  - Update user documentation describing `window-state.json` storage and Portable/instance isolation.

## Out of Scope

- Full multi-tab/pane workspace layout and session restoration (tracked in #250).
- Multi-window per-window layout restoration across arbitrary window IDs.
- Adding a `config.toml` configuration toggle for window geometry persistence in v1.
- Changing the `harbor-ipc` wire protocol or moving window geometry persistence into `harbor-server`.
- Restoring windows in a minimized state.
