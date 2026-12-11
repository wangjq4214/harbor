# Opt-In Dev-Only Shared Dylib Layer for HMR Builds

**Ticket ID:** T0003
**Source:** [Spec 0059](../../spec/0059-fast-rust-hmr-and-app-ui-crate-split.md) (Requirements 5, 6), [ADR 0113](../../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)
**Status:** Todo

## Goal

Introduce an opt-in dev-only `dylib` dependency layer for `widget-hot-reload` builds so `harbor_app_ui.dll` links dynamically against shared heavy dependencies (`harbor-widget`, `wgpu`, `winit`, etc.) rather than statically re-linking them on every UI edit, while keeping default non-HMR and release builds statically linked.

## Affected Surfaces

- New workspace crate (e.g., `crates/harbor-dev-dylib/`): `crate-type = ["dylib"]` re-exporting/linking shared heavy dev dependencies when the dev dynamic-linking feature is enabled.
- `Cargo.toml`, `crates/harbor-app-ui/Cargo.toml`: Feature-gated dependency on the dev `dylib` crate for HMR/dev builds only.
- `src/hot_reload.rs` / `justfile`: Ensure `hmr-build`, `hmr-run`, `hmr-check`, and `hmr-test` build and locate the dev `dylib` cleanly on Windows.

## Approach

- Follow the `bevy_dylib` pattern: create a minimal `crates/harbor-dev-dylib` (`crate-type = ["dylib"]`) gated behind a dev/HMR feature so Cargo links shared dependencies dynamically across the host binary and `harbor_app_ui.dll`.
- Verify Windows DLL search path / staging behavior (Cargo `target/debug/deps` vs. `target/debug`) so `just hmr-run` and `just hmr-test` load the shared `dylib` and `harbor_app_ui.dll` reliably without manual `PATH` hacks.
- Ensure `TypeId`, `tracing`, and `wgpu`/host contracts remain coherent across the host and reloaded `harbor_app_ui.dll` generations.
- Verify that default (`cargo build`) and release (`just build-release`) builds do not enable the `dylib` feature and produce a statically linked binary with no extra dev DLL dependencies.

## Dependencies and Coordination

- **Blocked by:** T0001 (requires aligned HMR features and Windows dev linker configuration), T0002 (requires the finalized split UI crate dependency graph).
- **Blocks:** T0004 (end-to-end verification and timing comparison).
- **Coordination risks:** Touches workspace `Cargo.toml` and `justfile` HMR recipes; verify `scripts/ci/check_layout.py` accepts the new crate layout.

## Acceptance

- [ ] `just hmr-build` links `harbor_app_ui.dll` dynamically against the dev `dylib` layer rather than statically embedding `wgpu`/`winit`/`harbor-widget`.
- [ ] `just hmr-test` passes (`hot_reload::tests::dynamic_generation_accepts_host_contract_and_builds_a_view` succeeds against the dynamically linked DLL).
- [ ] `just hmr-check` passes (including the release check target without pulling dev `dylib` into release).
- [ ] `just build-release` produces a statically linked release binary that does not require `harbor_dev_dylib.dll` or `harbor_app_ui.dll`.
- [ ] `just layout-check` and `just qa` pass.

## Out of Scope

- Shipping dynamic libraries in release installers or ZIP packages.
- Supporting cross-DLL struct layout hot-patching without host restart.
