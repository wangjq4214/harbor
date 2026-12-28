# Reloadable Application UI Crate and Fast Dev HMR Build

**Status:** Active
**Date:** 2026-12-11
**Applies to:** `crates/harbor-app-ui/`, `crates/harbor-dev-dylib/`, `crates/harbor-dev-windows-dylib/`
**Enforced by:** `.github/workflows/windows-quality-gates.yml`, `crates/harbor-widget/src/winit/hmr.rs`
**Revisit when:** Application UI moves back into harbor-app or release builds enable dynamic HMR linking.
**Supersedes in part:** [ADR 0064](./0064-widget-and-application-component-ownership.md) (Decision 5's constraint that `harbor-app-ui` stay a thin entry with no separate application UI crate; component ownership boundaries remain unchanged).
**Related:** [ADR 0114](./0114-dev-live-widget-protocol-roadmap.md).

## Context

Previously, `crates/harbor-app-ui` was a thin wrapper forwarding into `harbor-app`, which mixed pure UI presentation with business logic (`tab_manager`, `pane_layout`, `resize`, `search`, `profiles`) and depended on `harbor-terminal` and `wgpu`, causing slow `cdylib` HMR relinks and feature-unification cache invalidation.

## Decision

1. **Dedicated `harbor-app-ui` presentation crate:** Move pure application UI composition and appearance tokens into `harbor-app-ui`, consuming stable view-model snapshots/controllers and emitting `AppCommand`s without depending on `harbor-terminal` or heavy business internals (while `harbor-app` retains business models/reducers and `harbor-widget` retains domain-agnostic widgets per [ADR 0064](./0064-widget-and-application-component-ownership.md)).
2. **Dev-only fast linking & optional `dylib` layer:** Use fast dev linking (`lld-link` / `rust-lld`), aligned HMR feature sets, and an opt-in dev-only `dylib` boundary (`harbor-dev-dylib`) so UI edits reload without re-linking `wgpu`, `winit`, and `harbor-terminal`.
3. **Keep release builds statically linked and HMR-free:** `dylib` sharing and `widget-hot-reload` remain strictly dev-only.

## Alternatives Rejected

- Rewriting the UI layer in Go (adds GC runtime, cgo/ABI boundary, cannot share the `wgpu` render pass or unload/reload DLLs cleanly) or embedding a JS/Lua scripting layer.

## Consequences

- Presentation edits recompile only `harbor-app-ui` without invalidating `harbor-app` or `harbor-terminal`; cross-DLL struct layout changes still require restarting the dev host, and broader live widget protocols stay deferred to [ADR 0114](./0114-dev-live-widget-protocol-roadmap.md).
