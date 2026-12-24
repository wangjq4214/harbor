# Pipeline microbenchmarks and baseline

**Ticket ID:** T0001
**Source:** [0083-harbor-widget-pipeline-performance.md](../../spec/0083-harbor-widget-pipeline-performance.md) (Issue `#376`)
**Status:** Done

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

- [x] `crates/harbor-widget/Cargo.toml` declares `criterion` (and optional `dhat`) under `[dev-dependencies]` and defines formal `benches/` targets.
- [x] Benchmarks cover reconciliation, layout, paint, scene diffing, and end-to-end `Runtime::update` across all four representative UI trees (workspace chrome, tab rail, command palette, dense form/list).
- [x] Baseline CPU latency and heap-allocation numbers are executed and recorded cleanly with reproducible commands and environment context.
- [x] Existing `harbor-widget` tests and `pwsh -NoProfile -File scripts/dev/check_quick.ps1` pass.

## Baseline Results

Recorded on `perf/376-widget-pipeline` (base `1ae1475a`, Windows, Rust 1.100.1, `bench` profile) via:
- `cargo bench -p harbor-widget --bench pipeline_allocs`
- `cargo bench -p harbor-widget --bench pipeline_bench -- --quick`

| Scenario | Allocs / iter (blocks) | Allocated / iter (bytes) | CPU median (µs) |
| --- | ---: | ---: | ---: |
| workspace_chrome/update_signal | 3153 | 965352 | 289.16 |
| workspace_chrome/update_resize | 2154 | 923195 | 188.18 |
| workspace_chrome/update_hover | 3170 | 966128 | 265.20 |
| workspace_chrome/stage_reconcile | 1061 | 110273 | 59.518 |
| workspace_chrome/stage_layout | 941 | 84724 | 69.435 |
| workspace_chrome/stage_paint | 737 | 648099 | 59.532 |
| workspace_chrome/stage_scene_diff_unchanged | 83 | 32496 | 10.087 |
| workspace_chrome/stage_scene_diff_one_modified | 83 | 32496 | 7.3739 |
| workspace_chrome/stage_scene_coalesce | 83 | 97896 | 5.8483 |
| tab_rail/update_signal | 2515 | 633512 | 132.17 |
| tab_rail/update_resize | 1523 | 604862 | 82.837 |
| tab_rail/update_hover | 2519 | 633432 | 146.68 |
| tab_rail/stage_reconcile | 1074 | 99458 | 49.753 |
| tab_rail/stage_layout | 626 | 47244 | 32.674 |
| tab_rail/stage_paint | 533 | 378266 | 26.601 |
| tab_rail/stage_scene_diff_unchanged | 94 | 34920 | 6.9495 |
| tab_rail/stage_scene_diff_one_modified | 94 | 34920 | 7.4386 |
| tab_rail/stage_scene_coalesce | 93 | 100284 | 5.9184 |
| command_palette/update_signal | 3938 | 1078414 | 228.66 |
| command_palette/update_resize | 2836 | 1106868 | 163.84 |
| command_palette/update_hover | 16 | 2128 | 4.5804 |
| command_palette/stage_reconcile | 1233 | 114962 | 70.785 |
| command_palette/stage_layout | 1181 | 94596 | 66.408 |
| command_palette/stage_paint | 1016 | 670784 | 41.998 |
| command_palette/stage_scene_diff_unchanged | 142 | 58448 | 12.928 |
| command_palette/stage_scene_diff_one_modified | 142 | 58448 | 11.692 |
| command_palette/stage_scene_coalesce | 141 | 189844 | 9.0947 |
| dense_form_list/update_signal | 10246 | 2658379 | 616.69 |
| dense_form_list/update_resize | 6448 | 2513402 | 386.82 |
| dense_form_list/update_hover | 10256 | 2658804 | 606.87 |
| dense_form_list/stage_reconcile | 4159 | 430046 | 221.15 |
| dense_form_list/stage_layout | 2466 | 204952 | 135.88 |
| dense_form_list/stage_paint | 2580 | 1646454 | 108.00 |
| dense_form_list/stage_scene_diff_unchanged | 371 | 136316 | 30.343 |
| dense_form_list/stage_scene_diff_one_modified | 371 | 136316 | 34.119 |
| dense_form_list/stage_scene_coalesce | 371 | 399828 | 24.297 |

## Out of Scope

- Production pipeline optimizations (handled in `T0002`–`T0004`).
- GPU shader / `BackdropFilter` benchmarking (`examples/glass_chrome_bench.rs`).
- Enforcing invented numeric latency or allocation pass/fail thresholds.
