# Window-Shared Render Resources and Lazy Inactive-Tab Lifecycle

**Ticket ID:** T0003
**Source:** [Spec 0066](../../spec/0066-multi-pane-render-memory-optimization.md), [ADR 0125](../../adr/0125-shared-terminal-render-resources-and-lazy-pane-lifecycle.md)
**Status:** Done

## Goal

Wire window-owned `SharedTerminalRenderResources` into `RemotePaneRegistry` (`harbor.exe`) and implement an active-tab-only lazy GPU lifecycle so background tabs retain zero GPU vertex buffers while active panes reconstruct in one frame upon tab activation and share a single atomic swap on font reload/zoom.

## Affected Surfaces

- `src/remote_session/pane_registry.rs` (`RemotePaneRegistry`, `RemotePaneEntry`)
- `src/remote_session.rs`
- `crates/harbor-app/src/terminal_view.rs` (`TerminalWidgetBridge`)
- `crates/harbor-app/src/terminal_view/remote.rs` (`RemoteTerminalHandle`)
- `crates/harbor-app/src/terminal_view/draw.rs`

## Approach

- Store one `SharedTerminalRenderResources` on `RemotePaneRegistry` (created from the window's `wgpu::Device`, `Queue`, `TextureFormat`, `FontSettings`, and `TextMetrics`).
- Decouple `TerminalWidgetBridge` / `RemoteTerminalHandle` from unconditionally owning an instantiated `TerminalRenderPipeline` for inactive tabs:
  - Background (inactive) tabs retain only `RemoteTerminalHandle` (latest `TerminalProjection`, highlight spans, and lightweight metadata) with `renderer = None` (zero GPU vertex buffers).
  - Creating a new pane in an inactive tab does not allocate a `TerminalRenderPipeline` or GPU vertex buffers.
  - On tab activation (`apply_workspace_snapshot` / `apply_topology_changed` / active tab switch), lazily create `TerminalRenderPipeline` for the active tab's panes using the shared `SharedTerminalRenderResources` and mark them dirty so visible geometry builds in one frame from cached `TerminalProjection` (or triggers `RequestFullSync` if no projection is cached yet).
  - On tab deactivation, drop/detach the deactivated tab's `TerminalRenderPipeline` GPU vertex buffers (and release its Kitty image entries from the shared cache if needed, re-requesting on return) while keeping `RemoteTerminalHandle` intact.
- Update font zoom and `ConfigUpdated` reload in `RemotePaneRegistry` to prepare one replacement `SharedTerminalRenderResources` candidate (`ADR 0059`), swap it once on validation success, and invalidate only active panes (retaining prior resources intact if preparation fails).

## Dependencies and Coordination

- **Blocked by:** T0002 (requires `SharedTerminalRenderResources` and shared-resource `TerminalRenderPipeline`).
- **Blocks:** None.
- **Coordination risks:** Tab switching must remain visually seamless (one-frame rebuild from cached `TerminalProjection` without blank-screen flicker or lost `AcknowledgeUpdate` / `RequestFullSync` invariants). Ensure `TerminalWidgetBridge::renderer()` callers handle `Option<...>` cleanly when inactive.

## Acceptance

- [x] Opening 5–10 panes across multiple tabs instantiates `TerminalRenderPipeline` GPU vertex state only for panes in the currently active tab; inactive tabs hold zero GPU vertex buffers.
- [x] Switching from Tab A to Tab B drops Tab A's pane GPU vertex buffers and constructs Tab B's pane GPU vertex state in one frame against the warm shared atlases.
- [x] Live font zoom and config reload perform a single atomic swap of `SharedTerminalRenderResources` without N× parallel pipeline allocations, and preserve prior state on invalid font failure (`ADR 0059`).
- [x] Full local verification passes (`check_quick.ps1`, `dx12-warp` GPU tests, and `harbor-app` / `harbor` unit/integration tests covering multi-tab lazy attach/detach).
- [ ] Manual Windows process check (`Get-Process harbor*`) with 5–10 panes confirms elimination of per-pane WARP/atlas memory multiplication. _(Automated unit and WARP GPU tests verified lazy active-tab-only pipeline attachment/detachment and shared atlas/font-swap reuse; interactive multi-pane GUI process measurement left for manual spot-check.)_

## Out of Scope

- Changing `harbor-server` PTY / `NormalBuf` memory retention or child shell processes (`pwsh.exe`, `OpenConsole.exe`).
