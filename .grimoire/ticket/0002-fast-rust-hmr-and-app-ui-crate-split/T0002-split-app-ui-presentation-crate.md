# Split Application UI Presentation into Reloadable UI Crate

**Ticket ID:** T0002
**Source:** [Spec 0059](../../spec/0059-fast-rust-hmr-and-app-ui-crate-split.md) (Requirements 3, 4, 6), [ADR 0113](../../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0064](../../adr/0064-widget-and-application-component-ownership.md)
**Status:** Done

## Goal

Move pure application UI presentation out of `crates/harbor-app` into the reloadable UI crate boundary (`crates/harbor-app-ui` or a dedicated lightweight UI crate re-exported by `harbor-app-ui`) so editing presentation code does not recompile `harbor-app` business logic or `harbor-terminal`, while preserving all existing UI behavior and host/HMR contracts.

## Affected Surfaces

- `crates/harbor-app/`: Retains business state, reducers, `command`, `tab_manager`, `pane_layout`, `resize`, `search` logic, `profiles`, `notifications` state/policy, `confirmation` policy/state, and `terminal_view` / `harbor-terminal` bridge; exposes clean view-model/controller snapshots and command types needed by the UI crate.
- `crates/harbor-app-ui/` (and optional sibling pure-UI crate if helpful for non-`cdylib` consumers): Owns `appearance` / `design_system`, workspace root composition, tab rail UI, command palette view, search bar view, in-window confirmation/preview view, and notification view composition, plus the `build_root` entry point.
- `src/shell.rs`, `src/hot_reload.rs`, `Cargo.toml`, `justfile`: Update imports/dependencies and `hmr-watch` paths to point solely at the reloadable UI crate.

## Approach

- Audit `crates/harbor-app/src/` to separate pure view builders/styling (`appearance/`, `tab_view/ui.rs`, `workspace/` view builders like `palette.rs`, `search_bar.rs`, `quick_save*.rs`, `confirmation/preview.rs`, etc.) from stateful business controllers, reducers, and `harbor-terminal` dependencies.
- Keep `harbor-widget` generic reusable primitives unchanged ([ADR 0064](../../adr/0064-widget-and-application-component-ownership.md) Decision 1).
- Ensure the reloadable UI crate does not depend directly on `harbor-terminal` (terminal embedding continues through the opaque/bridge contract passed via `MainWindowRootInputs` / `ExternalSurface`).
- Keep `crates/harbor-app-ui` buildable as both `rlib` (for static non-HMR and release builds) and `cdylib` (for `widget-hot-reload`).
- Update `justfile` `hmr-watch` to watch only the reloadable UI crate's `src/` directory.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003 (dev `dylib` boundary depends on the split UI crate's dependency graph), T0004 (end-to-end verification).
- **Coordination risks:** Shares `Cargo.toml`, `crates/harbor-app-ui/Cargo.toml`, and `justfile` with T0001; coordinate edits or run immediately after T0001.

## Acceptance

- [x] Pure application UI presentation modules live in the reloadable UI crate boundary and no longer depend directly on `harbor-terminal`.
- [x] `harbor-app` retains business models, reducers, `tab_manager`, `pane_layout`, `resize`, `search`, `profiles`, `command`, and `harbor-terminal` integration.
- [x] Editing a presentation constant (e.g., color, padding, or label) in the reloadable UI crate and running `just hmr-build` recompiles only the reloadable UI crate, leaving `harbor-app`, `harbor-terminal`, and `harbor-widget` fresh.
- [x] All existing unit/architecture/UI tests in `just test`, `just hmr-test`, `just lint`, and `just layout-check` pass without behavior regressions.

## Out of Scope

- Changing `harbor-widget` reusable primitive ownership ([ADR 0064](../../adr/0064-widget-and-application-component-ownership.md) Decision 1).
- Adding the dev-only shared `dylib` crate (T0003).
- Redesigning UI visuals or adding new product features.
