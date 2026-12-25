# Shared `CellExtra` COW Ownership

**Ticket ID:** T0002
**Source:** [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md), [Issue #377](https://github.com/wangjq4214/harbor/issues/377)
**Status:** Done

## Goal

Change `Cell.extra` ownership from `Option<Box<CellExtra>>` to `Option<Arc<CellExtra>>` with copy-on-write mutation (`Arc::make_mut`), eliminating per-cell heap allocation and `String` suffix cloning during detached primary resize/reflow on combining, emoji, underline-color, text-overflow, and hyperlink cells while keeping `size_of::<Cell>() == 32 B`.

## Affected Surfaces

- `crates/harbor-terminal/src/model.rs` (`Cell`, `CellExtra`, accessors, `PartialEq`, `into_option`)
- Any internal call sites referencing `cell.extra` as `Option<Box<CellExtra>>`
- `crates/harbor-terminal/src/model.rs` / `crates/harbor-terminal/src/primary_reflow/` tests (COW isolation and `size_of::<Cell>()` assertions)

## Approach

- Switch `Cell.extra` to `Option<Arc<CellExtra>>` and update `CellExtra::into_option` and `Cell` mutation accessors to use `Arc::make_mut` so mutations clone only when shared.
- Keep `Cell` layout at exactly `32` bytes (`Option<Arc<T>>` has the same pointer size as `Option<Box<T>>` via niche optimization).
- Measure `resize_unicode_80`, `resize_unicode_200`, `memory`, and `ingest_*` (`ingest_ascii`, `ingest_ansi`, `ingest_unicode`) before and after via `scripts/ci/performance_probe.rs`.

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** None.
- **Coordination risks:** Touches `Cell.extra` in `crates/harbor-terminal/src/model.rs`, which is a shared type across `harbor-terminal` and consumers; can proceed in parallel with T0001.

## Acceptance

- [x] `Cell.extra` is `Option<Arc<CellExtra>>` with copy-on-write mutation via `Arc::make_mut`.
- [x] `size_of::<Cell>()` remains `32` bytes (verified by test and `pr_performance` `memory` output).
- [x] Tests verify COW isolation for suffix, underline color, text overflow, and hyperlink mutations after cell cloning and primary reflow, plus unchanged `PartialEq` semantics (including default-collapsed `None` vs `Some(default)`).
- [x] Before/after `resize_unicode_80`, `resize_unicode_200`, `memory`, and `ingest_*` numbers are recorded on identical hardware with no unexplained `ingest_*` regression.
- [x] `cargo test --workspace` passes.

## Out of Scope

- Changing any other field or total size of `Cell`.
- Modifying `primary_reflow` packing logic or `FlatProjectedRows` layout (T0003, T0004).
