# Fast Rust Widget HMR and Application UI Crate Split

**Source:** [Spec 0059](../../spec/0059-fast-rust-hmr-and-app-ui-crate-split.md), [ADR 0113](../../adr/0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md), [ADR 0064](../../adr/0064-widget-and-application-component-ownership.md)
**Ticket folder:** `.grimoire/ticket/0002-fast-rust-hmr-and-app-ui-crate-split/`

## Overview

Deliver Phase 1 of Harbor's pure-Rust widget HMR optimization: fast Windows dev linking and lean third-party debuginfo, zero feature-unification cache thrashing across HMR commands, accurate `hmr-watch` monitoring, separation of pure application UI presentation from `harbor-app` business logic, and an opt-in dev-only shared `dylib` dependency layer—while keeping default and release builds statically linked and preserving all existing behavior and quality gates.

## Delivery Surfaces

- **Toolchain / Cargo config:** `.cargo/config.toml`, root `Cargo.toml` (`[profile.dev.package."*"]`, workspace members)
- **Workspace crates:** `crates/harbor-app/`, `crates/harbor-app-ui/`, new dev-only `dylib` crate (e.g., `crates/harbor-dev-dylib/`)
- **Host integration:** `src/shell.rs`, `src/hot_reload.rs`
- **Dev workflow:** `justfile` (`hmr-build`, `hmr-watch`, `hmr-run`, `hmr-check`, `hmr-test`)

## Dependencies

| Producer | Consumer | Why consumer cannot proceed first |
| --- | --- | --- |
| T0001 | T0003 | Dev `dylib` wiring depends on aligned HMR features/target layout and Windows dev linker setup |
| T0002 | T0003 | Dev `dylib` must wrap the stabilized dependency surface of the split UI crate |
| T0001, T0002, T0003 | T0004 | End-to-end timing comparison, cache-stability check, and full regression suite require all three changes in place |

## Coordination

| Tickets | Risk | Strategy |
| --- | --- | --- |
| T0001, T0002 | Shared edits to `Cargo.toml`, `crates/harbor-app-ui/Cargo.toml`, and `justfile` (`hmr-watch`) | Either execute T0001 first (recommended) or coordinate manifest/justfile merges; T0002 updates `hmr-watch` if presentation crate paths change |

## Recommended Order

1. **T0001** (immediate build-speed and cache-stability win; unblocks clean HMR iteration right away)
2. **T0002** (application UI presentation split from `harbor-app`; can run in parallel with T0001 if coordinating manifest/justfile edits)
3. **T0003** (opt-in dev-only shared `dylib` layer on top of the split UI crate)
4. **T0004** (end-to-end verification, `--timings` measurement, and full non-HMR/release QA)

## Ticket Index

| Ticket | File | Outcome |
| --- | --- | --- |
| T0001 | [T0001-fast-dev-linker-and-hmr-task-alignment.md](./T0001-fast-dev-linker-and-hmr-task-alignment.md) | Configure fast Windows dev linking, reduce third-party dev debuginfo, eliminate HMR feature cache thrashing, and fix `hmr-watch` paths |
| T0002 | [T0002-split-app-ui-presentation-crate.md](./T0002-split-app-ui-presentation-crate.md) | Move pure application UI presentation out of `harbor-app` into the reloadable UI crate boundary without breaking existing behavior |
| T0003 | [T0003-dev-only-shared-dylib-layer.md](./T0003-dev-only-shared-dylib-layer.md) | Add opt-in dev-only shared `dylib` layer so `harbor_app_ui.dll` links quickly without statically re-linking heavy dependencies |
| T0004 | [T0004-end-to-end-hmr-verification.md](./T0004-end-to-end-hmr-verification.md) | Verify incremental HMR rebuild isolation, zero cache thrashing, `--timings` improvement, and full release/QA parity |
