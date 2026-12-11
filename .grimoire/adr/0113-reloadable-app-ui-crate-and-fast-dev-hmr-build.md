# Reloadable Application UI Crate and Fast Dev HMR Build

**Status:** Implementing
**Date:** 2026-12-11
**Supersedes:** [ADR 0064](./0064-widget-and-application-component-ownership.md) (Decision 5's constraint that `harbor-app-ui` remain a thin reloadable-root entry with no separate application UI crate; all other component ownership boundaries remain unchanged)
**Related:** [ADR 0001](./0001-widget-crate-separation.md), [ADR 0029](./0029-widget-store-state-action-boundary.md), [ADR 0031](./0031-widget-winit-adapter-owns-native-host-infrastructure.md), [ADR 0114](./0114-dev-live-widget-protocol-roadmap.md)

## Context

Harbor's debug widget hot-reload (`widget-hot-reload`) currently suffers from slow incremental rebuilds, frequent cache invalidation, and a narrow reloadable surface:

1. **Feature-unification cache thrashing:** `just hmr-build` compiles `harbor-app-ui` without `harbor-widget/hmr`, while `just hmr-run` compiles `harbor` with `widget-hot-reload` (which enables `harbor-widget/hmr`). Switching between `hmr-build`, `hmr-run`, and ordinary workspace commands invalidates `harbor-widget` and `harbor-app`.
2. **Coarse crate boundary and heavy static linking:** `crates/harbor-app-ui` is a 13-line `cdylib` wrapper forwarding to `crates/harbor-app`, which mixes pure UI presentation/composition with application business logic (`tab_manager`, `pane_layout`, `resize`, `search`, `profiles`, `terminal_view`) and directly depends on `harbor-terminal`, `harbor-widget` (`winit`), and `wgpu`. Editing presentation code recompiles all of `harbor-app` and statically links the full dependency chain into `harbor_app_ui.dll` via default MSVC `link.exe`.
3. **Stale watch path:** `just hmr-watch` watches `crates/harbor-app/src/ui.rs`, which no longer exists after UI composition was split across responsibility modules.

Alternatives considered and rejected for Phase 1:
- **Rewriting the UI layer in Go:** Rejected because Go adds a second GC runtime (increasing rather than reducing binary size), requires cgo/C ABI crossings to `harbor-terminal`/`harbor-text`/`wgpu`, does not support Windows in-process DLL unload/reload, and cannot share the `wgpu` render pass needed for embedded terminal rendering and in-window `BackdropFilter` / liquid-glass overlays.
- **Embedding a JavaScript/Lua scripting layer:** Rejected for now to avoid introducing a scripting runtime and cross-language bridge into the application.

## Decision

1. **Split pure application UI presentation into a dedicated lightweight UI crate (or make `harbor-app-ui` own pure presentation composition) separate from `harbor-app` business logic.**
   - Business models, reducers, PTY/tab/pane/resize/search/profile logic, and `harbor-terminal` integration remain in `harbor-app`.
   - Application UI presentation (appearance/design tokens, workspace/tab/palette/search-bar/confirmation/notification view composition) lives in the reloadable UI crate boundary, consuming stable state snapshots/controllers and emitting application commands rather than depending on `harbor-terminal` or heavy business internals.
   - Generic reusable widget mechanisms remain in `harbor-widget` (ADR 0064 Decision 1 unchanged).

2. **Optimize the Windows dev/HMR build pipeline without changing release binaries.**
   - Configure fast dev linking (e.g., `lld-link` / `rust-lld`) and reduced debuginfo for heavy third-party dev dependencies.
   - Align feature sets or isolate target directories between HMR DLL builds and host runs so switching commands does not invalidate `harbor-widget` or `harbor-app`.
   - Support an opt-in dev-only dynamic-linking boundary (`dylib`) for shared heavy dependencies so the reloadable UI `cdylib` links quickly without statically re-linking `wgpu`, `winit`, and `harbor-terminal` on every edit.
   - Update `hmr-watch` to watch the actual reloadable UI crate sources.

3. **Keep release builds statically linked and HMR-free.**
   - `dylib` sharing and `widget-hot-reload` remain development-only mechanisms; release packaging and runtime contracts are unchanged.

## Consequences

- Editing application UI presentation no longer recompiles `harbor-app` business logic or statically re-links the full GPU/terminal dependency graph, reducing HMR iteration latency and eliminating feature-induced full rebuilds.
- Splitting presentation from `harbor-app` requires explicit, stable view-model/controller and command interfaces across the crate boundary; changes to shared cross-DLL struct layouts still require restarting the host process.
- This supersedes only the `harbor-app-ui` thin-entry / no-new-UI-crate constraint in Decision 5 of [ADR 0064](./0064-widget-and-application-component-ownership.md); widget-versus-application ownership, host lifecycle, and terminal boundaries remain intact.
- Does not introduce a scripting runtime or alter release binary architecture; broader live incremental widget updates beyond Rust `cdylib` limits are deferred to the roadmap in [ADR 0114](./0114-dev-live-widget-protocol-roadmap.md).
