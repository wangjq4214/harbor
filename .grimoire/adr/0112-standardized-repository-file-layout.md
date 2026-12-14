# Standardized Repository File Layout

**Status:** Accepted
**Date:** 2026-11-26

## Context

Harbor grew across a root binary package and workspace crates with mixed Rust module styles (`mod.rs` vs `foo.rs` + `foo/`), flat `*_tests.rs` files at `src/` roots, and stray top-level `docs/` files without an automated layout check.

## Decision

- Retain root `src/` (`tests/`, `build.rs`, `Cargo.toml`) as the `harbor` binary package rather than converting to a pure virtual Cargo workspace (`crates/harbor/`), avoiding widespread CI, packaging, `justfile`, and doc churn.
- Enforce a single layout contract via `scripts/ci/check_layout.py` (`just layout-check` and CI): explicit top-level directory allowlist, Rust 2018+ `<name>.rs` + `<name>/` everywhere (zero `mod.rs` in `src/` or `crates/*/src/`), no flat `*_tests.rs` directly under `src/` or `crates/*/src/`, root-`README.md`-only `docs/` and `scripts/`, and moderate internal submodule grouping preserving public crate re-exports.

## Consequences

- Module style, test placement, doc/script directories, and top-level structure are mechanically verified in CI without pure-virtual-workspace churn.
