# Fast Rust Widget HMR and Application UI Crate Split

**Spec ID:** 0059
**Status:** Draft
**Date:** 2026-12-11
**Sources:** User request via `/grimoire-refine`, [ADR 0113](../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0064](../adr/0064-widget-and-application-component-ownership.md), [ADR 0114](../adr/0114-dev-live-widget-protocol-roadmap.md).

## Requirements

1. **Fast Windows dev linking and lean third-party debuginfo**
   - Development builds on Windows must use a fast linker (`lld-link` or `rust-lld`, with documented prerequisite or fallback) configured in Cargo config rather than relying solely on default MSVC `link.exe`.
   - Heavy third-party dependencies in the `dev` profile must use reduced debuginfo (e.g., `debug = 0` or `line-tables-only`) while preserving workspace crate debugging symbols and leaving `[profile.release]` and `[profile.dhat]` unchanged.

2. **No feature-unification cache thrashing across HMR commands**
   - Running `just hmr-build`, `just hmr-watch`, and `just hmr-run` in sequence must not invalidate and recompile `harbor-widget` or `harbor-app` due to mismatched feature sets (`harbor-widget/hmr` on vs. off).
   - Running ordinary non-HMR checks/tests (`just check`, `just test`) must not needlessly wipe or thrash the HMR build cache (via feature alignment or isolated target directory).

3. **Accurate HMR file watching**
   - `just hmr-watch` must watch the actual reloadable UI source directory(ies) rather than the removed `crates/harbor-app/src/ui.rs`, and automatically rebuild `harbor-app-ui` when presentation sources change.

4. **Application UI presentation split from `harbor-app` business logic**
   - Pure application UI presentation (appearance/design system, workspace layout composition, tab rail presentation, command palette view, search bar view, in-window confirmation/preview view, notification view composition) must reside in the reloadable UI crate boundary (`harbor-app-ui` or a dedicated lightweight UI crate re-exported by `harbor-app-ui`).
   - Application business state, reducers, PTY/session coordination, `tab_manager`, `pane_layout`, `resize`, `search` state/matching, `profiles`, `command` definitions, and `harbor-terminal` integration must remain in `harbor-app`.
   - Editing pure UI presentation code must not recompile `harbor-app` business logic or `harbor-terminal`.
   - Generic reusable widget primitives remain in `harbor-widget` ([ADR 0064](../adr/0064-widget-and-application-component-ownership.md) Decision 1).
   - All existing UI behavior, shortcuts, confirmation gates, notifications, responsive layout, and HMR teardown/business-state retention guarantees must be preserved.

5. **Dev-only dynamic linking for heavy shared dependencies**
   - In dev/HMR builds, an opt-in dev-only `dylib` boundary must allow `harbor_app_ui.dll` (and the dev host when enabled) to link dynamically against shared heavy dependencies (`harbor-widget`, `wgpu`, `winit`, etc.) rather than statically re-linking the full GPU/window stack into `harbor_app_ui.dll` on every UI edit.
   - Release builds and default non-HMR builds must remain statically linked with no extra runtime DLL distribution requirements.

6. **Preservation of existing quality gates and non-HMR paths**
   - `just hmr-check`, `just hmr-test`, `just qa`, `just layout-check`, and `just build-release` must continue to succeed.
   - `widget-hot-reload` remains gated to Windows debug builds.

## Solution

The optimization is structured as four layered improvements that reinforce each other:

1. **Cargo Dev Build Configuration:** Add `.cargo/config.toml` configuring `lld-link` / `rust-lld` on Windows MSVC targets, and configure `[profile.dev.package."*"]` debuginfo reduction in root `Cargo.toml`.
2. **HMR Task & Feature Alignment:** Align feature flags (or isolate `CARGO_TARGET_DIR` for HMR builds) in `justfile` / `crates/harbor-app-ui/Cargo.toml` so `hmr-build`, `hmr-watch`, and `hmr-run` share a single coherent dependency fingerprint, and fix `hmr-watch` to watch the real reloadable UI crate sources.
3. **Application UI Crate Split:** Extract pure presentation modules from `crates/harbor-app` into the reloadable UI crate boundary, defining explicit view-model/controller snapshots and command dispatch interfaces in `harbor-app` so the UI crate depends only on `harbor-widget` and the lightweight contract types from `harbor-app` (without pulling `harbor-terminal` directly into presentation edits).
4. **Dev-Only Shared `dylib` Layer:** Introduce an opt-in dev-only `dylib` crate/feature (analogous to `bevy_dylib`) used by `widget-hot-reload` builds so `harbor_app_ui.dll` links against prebuilt shared dev libraries instead of statically embedding `wgpu`/`winit`/`harbor-widget` on every rebuild.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Cargo Dev Config | Workspace build → Windows MSVC linker & dev profile | `lld-link`/`rust-lld` availability on dev machine (or documented fallback) | Fast incremental linking and lean third-party PDBs without altering `release`/`dhat` profiles |
| App State / Presentation Boundary | `harbor-app` → Reloadable UI crate (`harbor-app-ui`) | Stable view-model snapshots, `WorkspaceUiController` / `MainWindowRootInputs`, command/action types, external draw IDs/bridges | Pure `Component` / `View` tree construction (`build_root`) isolated from business logic and `harbor-terminal` rebuilds |
| Dev Shared `dylib` Boundary | Dev `dylib` crate → `harbor` host & `harbor-app-ui` `cdylib` | Identical Rust toolchain and aligned dev features across host and `cdylib` | Fast incremental linking of `harbor_app_ui.dll` without statically duplicating heavy dependencies |
| Host HMR Loader | `src/hot_reload.rs` + `harbor-widget::winit` → `harbor_app_ui.dll` | Valid `build_root` symbol and teardown of old `Component`/`View` tree before DLL unload | Live root replacement while preserving OS window, `wgpu` surface, PTY sessions, and `harbor-app` business state |
| Dev Task Entrypoints | `justfile` (`hmr-build`, `hmr-watch`, `hmr-run`, `hmr-test`) → Cargo | Consistent feature selection / target dir and valid watch paths | Single-command HMR workflow with zero unintended full rebuilds |

## End-to-End Tests

### Presentation edit triggers fast incremental HMR without recompiling business logic
- **Given:** Harbor is running via `just hmr-run` with an active terminal session and `just hmr-watch` is active.
- **When:** A developer edits a presentation detail (e.g., color, spacing, or layout) in the reloadable UI crate and saves.
- **Then:** `hmr-watch` detects the change, Cargo recompiles only the reloadable UI crate (not `harbor-app`, `harbor-terminal`, or `harbor-widget`), links `harbor_app_ui.dll`, and the running Harbor window updates its UI while preserving the active PTY session and terminal buffer.

### Switching between `hmr-build` and `hmr-run` does not trigger cache thrashing
- **Given:** A warm build after running `just hmr-build` and `just hmr-run`.
- **When:** `just hmr-build` is run again with no source edits, followed by `just hmr-run` (or `just hmr-check`).
- **Then:** Cargo reports `harbor-widget`, `harbor-terminal`, and `harbor-app` as fresh (zero recompilation).

### Host HMR smoke test validates cross-DLL root construction and input routing
- **Given:** `harbor_app_ui.dll` is built via `just hmr-build`.
- **When:** `just hmr-test` runs `hot_reload::tests::dynamic_generation_accepts_host_contract_and_builds_a_view`.
- **Then:** The dynamically loaded `build_root` constructs a valid `View`, dispatches `Ctrl+T` into `AppCommand::Tab(TabCommand::New)`, and handles external invalidation without panic or ABI mismatch.

### Release and non-HMR builds remain statically linked and unaffected
- **Given:** Clean or warm workspace without `widget-hot-reload`.
- **When:** `just build-release` and `just qa` are executed.
- **Then:** All checks, lints, and tests pass, and the release binary requires no extra dev `dylib` or `harbor_app_ui.dll`.

## Decisions

- **Choice:** Split pure UI presentation into the reloadable UI crate boundary and optimize the pure-Rust HMR pipeline instead of rewriting UI in Go or embedding a JS/Lua scripting layer.
- **Reason/source:** User decision in `/grimoire-refine`; recorded in [ADR 0113](../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md) (partially superseding Decision 5 of [ADR 0064](../adr/0064-widget-and-application-component-ownership.md)).
- **Choice:** Keep live WebSocket/IPC incremental widget rendering out of Phase 1 and record it strictly as a dev-only roadmap.
- **Reason/source:** User decision in `/grimoire-refine`; recorded in [ADR 0114](../adr/0114-dev-live-widget-protocol-roadmap.md).

## Test Plan

- Run `cargo build -p harbor-app-ui --timings` before and after changes on a single-line UI edit to verify that `harbor-app`, `harbor-terminal`, and `harbor-widget` are not recompiled and to compare link duration.
- Run `just hmr-check` and `just hmr-test` on Windows.
- Run `just qa`, `just layout-check`, and `just build-release` to confirm zero regressions in non-HMR and release builds.
- Manual interactive verification: start `just hmr-watch` + `just hmr-run`, run a shell command in a terminal tab, edit a UI style/layout value, verify live visual update and intact shell session.

## Out of Scope

- Rewriting the UI layer in Go or introducing a JS/Lua/Rhai scripting runtime.
- Hot-reloading changes to cross-DLL struct memory layouts or `harbor-widget` internal runtime code without restarting the host.
- Implementing the dev-only WebSocket/IPC live incremental rendering protocol (deferred to [ADR 0114](../adr/0114-dev-live-widget-protocol-roadmap.md)).
- Updating `.grimoire/CONTEXT.md` (explicitly excluded by user scope).

## Future Evolution

If Rust `cdylib` ABI boundaries (e.g., changing shared state structs or iterating on arbitrary widget trees without restarting) remain a practical bottleneck after Phase 1 is measured in daily work, revisit and specify the dev-only WebSocket/IPC live incremental widget rendering protocol outlined in [ADR 0114](../adr/0114-dev-live-widget-protocol-roadmap.md).
