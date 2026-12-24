# Pipeline microbenchmarks and baseline

**Ticket ID:** T0001
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Todo

## Goal

Establish formal, repeatable CPU latency and heap-allocation microbenchmarks in `crates/harbor-widget/benches/` covering reconciliation, layout, paint, scene diffing, and end-to-end `Runtime::update` on representative UI trees, and record untouched baseline measurements for comparison in `T0004`.

## Affected Surfaces

- `crates/harbor-widget/Cargo.toml` (add `criterion` and optional `dhat` dev-dependencies and `[[bench]]` entries; update `Cargo.lock` if needed)
- `crates/harbor-widget/benches/` (new benchmark target(s))
- Minimal crate-internal or test/bench-safe visibility only if strictly required to invoke reconciliation, layout, paint, and scene diff benchmarks (do not alter public API per [ADR 0140](../../adr/0140-harbor-widget-layered-external-api-design.md))

## Approach

- Add `criterion` (and optional `dhat` for heap-allocation profiling/counting) to `crates/harbor-widget/Cargo.toml` under `[dev-dependencies]`.
- Build deterministic synthetic UI trees representing all four topologies from Issue `#376`:
  1. Workspace chrome (multi-pane frame, dividers, headers, overlays/portal)
  2. Tab rail (tabs, groups, active/hover states)
  3. Command palette (search input + filtered result rows inside glass/overlay structure)
  4. Dense form/list layout (many keyed and unkeyed rows/controls)
- Benchmark each stage independently where practical plus end-to-end `Runtime::update` under localized signal change, hover/paint-only event, and viewport resize scenarios.
- Run the baseline before any optimization commits and record exact commands, build profile/environment notes, CPU latency, and heap-allocation counts/bytes (for example in the benchmark report or PR/issue note for `#376`).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** T0002 (baseline must be captured before changing rebuild/reconcile code).
- **Coordination risks:** T0004 will re-run these exact benchmark scenarios; keep inputs, tree sizes, and measurement flags deterministic and documented.

## Acceptance

- [ ] `crates/harbor-widget/Cargo.toml` declares `criterion` (and optional `dhat`) under `[dev-dependencies]` and defines formal `benches/` targets.
- [ ] Benchmarks cover reconciliation, layout, paint, scene diffing, and end-to-end `Runtime::update` across all four representative UI trees (workspace chrome, tab rail, command palette, dense form/list).
- [ ] Baseline CPU latency and heap-allocation numbers are executed and recorded cleanly with reproducible commands and environment context.
- [ ] Existing `harbor-widget` tests and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass.

## Out of Scope

- Production pipeline optimizations (handled in `T0002`–`T0004`).
- GPU shader / `BackdropFilter` benchmarking (`examples/glass_chrome_bench.rs`).
- Enforcing invented numeric latency or allocation pass/fail thresholds.
