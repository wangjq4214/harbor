# Fast Windows Dev Linker and HMR Task/Feature Alignment

**Ticket ID:** T0001
**Source:** [Spec 0059](../../spec/0059-fast-rust-hmr-and-app-ui-crate-split.md) (Requirements 1, 2, 3, 6), [ADR 0113](../../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)
**Status:** Done

## Goal

Eliminate feature-unification cache thrashing across `just hmr-*` commands, fix `hmr-watch` to monitor real reloadable UI sources, configure fast Windows dev linking (`lld-link`/`rust-lld`), and reduce third-party dev debuginfo without altering `release` or `dhat` profiles.

## Affected Surfaces

- `.cargo/config.toml` (new): Windows MSVC fast-linker configuration (`lld-link` or `rust-lld`).
- `Cargo.toml`: `[profile.dev.package."*"]` debuginfo setting; leave `[profile.release]` and `[profile.dhat]` untouched.
- `crates/harbor-app-ui/Cargo.toml`: Align `harbor-widget` feature activation with HMR host builds (or define a matching feature).
- `justfile`: `hmr-build`, `hmr-watch`, `hmr-run`, `hmr-check`, `hmr-test` (consistent feature flags or isolated `CARGO_TARGET_DIR`, plus valid watch paths replacing the removed `crates/harbor-app/src/ui.rs`).

## Approach

- Add `.cargo/config.toml` targeting `x86_64-pc-windows-msvc` to use `lld-link` / `rust-lld` (documenting any local tool requirement if `lld-link` is external, or preferring Rust's bundled `rust-lld` where supported).
- Add `[profile.dev.package."*"]` with `debug = 0` (or `"line-tables-only"`) in root `Cargo.toml` so workspace crates retain full debug symbols while heavy third-party crates (`wgpu`, `windows`, `winit`, etc.) shrink PDB generation/link time.
- Align `hmr-build` and `hmr-run` so both compile `harbor-widget` with the same feature set (or isolate HMR builds into a dedicated target directory) so switching between `hmr-build`, `hmr-run`, and `just check`/`test` does not invalidate `harbor-widget` or `harbor-app`.
- Update `hmr-watch` to watch actual UI source paths (initially `crates/harbor-app-ui/src` and current presentation modules until T0002 completes the crate split).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0003 (dev `dylib` wiring relies on aligned HMR features and linker config), T0004 (end-to-end verification).
- **Coordination risks:** Shares `Cargo.toml`, `crates/harbor-app-ui/Cargo.toml`, and `justfile` with T0002; land T0001 first or coordinate merges cleanly.

## Acceptance

- [x] `.cargo/config.toml` configures fast linking for Windows MSVC dev builds, and `just build` / `just hmr-build` succeed with it.
- [x] `[profile.dev.package."*"]` reduces third-party dev debuginfo while `[profile.release]` and `[profile.dhat]` remain unchanged.
- [x] Running `just hmr-build` followed by `just hmr-run` (or `just hmr-check`) and then `just hmr-build` again with no edits reports `harbor-widget` and `harbor-app` as fresh (zero recompilation).
- [x] `just hmr-watch` watches existing UI source files (no reference to the removed `crates/harbor-app/src/ui.rs`) and triggers a rebuild when an observed UI file is modified.
- [x] `just hmr-check` and `just hmr-test` pass.

## Out of Scope

- Splitting UI presentation modules out of `harbor-app` (T0002).
- Adding the dev-only shared `dylib` crate (T0003).
