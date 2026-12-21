# Profiling procedures

Use comparable captures to identify a bottleneck, change one ownership path, then repeat the workload. This guide contains procedures, not captured results or optimization priorities. The [architecture map](architecture.md) helps locate allocation and lifecycle owners.

For bounded history calibration (#166), see [ADR 0075](../../.grimoire/adr/0075-calibrated-history-and-text-unit-limits.md). Capacity/per-unit values and microbenchmark bounds were adopted; protection and configurable history are implemented. Standard gates and limited Windows smoke passed, but full native thresholds/matrix were not established and were waived by the owner. Raw issue-specific evidence was removed rather than merged. The [history calibration protocol](history-calibration.md) remains available for optional future measurement.

## Current-tree baselines and local GPU gates

- **#249 baseline (`SCHEMA = 3`, 2026-12-21, commit `64c63ad`, Windows 11 `26300`, i5-13600KF, RX 7900 XT / WARP):** `pr_performance` added `resize_ascii_16000_80` (median `219.034 ms`), bounded literal search hit/miss over 4,000 rows (`27.624 ms` / `23.622 ms`), `multipane_ingest_4` (`4.932 ms` for 250 interleaved rounds), and `grid_4pane_4024x80_bytes` (`39.30 MiB`). Live 4-pane `harbor-server` (80,000 colored rows) moved `PrivateBytes` from `7.84 MiB` idle to `37.31 MiB` (`+29.47 MiB`, `0.00 MiB` post-burst drift). Full local record: `docs/verification/0249-performance-and-memory-baseline.md` (gitignored).
- **#248 liquid-glass GPU gate:** Run `pwsh -NoProfile -File scripts/profiling/bench_liquid_glass.ps1 -Adapter both` to compare opaque/Acrylic-equivalent chrome, floating overlays, and simulated persistent whole-chrome `BackdropFilter` passes on local DX12 hardware and WARP. See [ADR 0129](../../.grimoire/adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md) (No-Go on whole-chrome `BackdropFilter`); full local record: `docs/verification/0248-whole-chrome-liquid-glass-gate.md` (gitignored). This benchmark is intentionally local-only and excluded from CI PR auto-comments.

## Prepare a comparison

Record the commit and dirty-tree changes, build profile/features, machine/OS, GPU/backend, fonts, DPI, viewport/grid, session/window counts, configuration, exact workload and dwell time. Use identical settings before and after. Separate cold startup from warmed-cache runs and repeat runs to expose variability.

Establish functional correctness before interpreting savings, using the checks relevant to the change (for example `cargo fmt --check`, Clippy and focused/workspace tests). Passing checks is not latency, memory or visual evidence.

## Heap allocation capture

From the repository root:

```sh
cargo run --profile dhat --features dhat-heap
```

The Cargo `dhat` profile inherits release optimization and retains symbols/line tables. The feature installs the DHAT allocator/profiler. Run the intended scenario, dwell, then close normally so the profiler writes `dhat-heap.json` in the process working directory. Preserve each capture before another run overwrites it; a crash or forced termination is not a completed capture.

Analyze from the repository root:

```sh
python scripts/profiling/dhat_analyze.py dhat-heap.json
python scripts/profiling/dhat_drill.py dhat-heap.json
python scripts/profiling/dhat_drill.py dhat-heap.json prepare
```

The last command filters owners by substring; choose a name from the current summary, not a historical symbol. The scripts attribute allocations to Harbor frames in each backtrace. Inspect stacks as well as owner totals: a caller label is not necessarily the resource's lifetime owner.

- Cumulative allocated bytes and allocation count measure churn, not retained residency.
- Global live-heap peak is distinct from the sum of each program point's separate maximum. The analyzer labels `max-live sum` as a per-program-point upper bound and `gmax-live sum` as a true-peak upper bound; do not report the former as an instantaneous process peak.
- DHAT covers instrumented heap allocations, not all Windows native allocations, process private bytes or GPU residency.
- Do not use DHAT elapsed time as startup/frame/input latency evidence: allocation stack collection changes timing.

Source: [`Cargo.toml`](../../Cargo.toml), [`main.rs`](../../src/main.rs), [`dhat_analyze.py`](../../scripts/profiling/dhat_analyze.py), [`dhat_drill.py`](../../scripts/profiling/dhat_drill.py).

## Font lifecycle scenario

Enable the info-level `harbor.font.lifecycle` target explicitly; release defaults do not include it. For example, in PowerShell before launching the chosen build:

```powershell
$env:RUST_LOG = 'warn,harbor.font.lifecycle=info'
cargo run --profile dhat --features dhat-heap
```

Tracing writes JSON to `harbor.log`; release-derived builds use the user's `.harbor` directory. Save the log with the matching capture and record the filter. For a controlled Latin-only workload using a primary font that covers its text, inspect:

1. `font_init`, including `source=system` or `source=configured`;
2. `first_present`, emitted after the first successful surface presentation;
3. `steady_state`, after at least five seconds of dwell following first present;
4. whether `first_fallback` occurs. Unexpected fallback requires checking actual shell/UI text and font coverage, not assuming a loader regression.

Use a separate scenario to trigger the first successful non-primary-face fallback. Font markers and host first-present/dwell markers have different owners; repeated font initialization across sessions/reloads is not a single startup sequence. A dwell marker records elapsed time, not proof of constant memory.

Source: [`lifecycle.rs`](../../crates/harbor-text/src/lifecycle.rs), [`telemetry.rs`](../../src/telemetry.rs).

## Workloads and tools

Use separate captures for cold Latin startup/idle; sustained Latin and dirty-range-heavy output; first CJK fallback; sustained CJK/symbols/emoji; configured fonts without CJK coverage; heavy scrollback; resize/DPI changes; and confirmation-window text. Do not mix unrelated scenarios when attribution matters.

Exercise repeated tab open/switch/close and font reload to distinguish temporary overlap from retained resources. Compare local glass effects on/off separately to attribute GPU/compositor cost.

Use a separate uninstrumented release build for first-present, frame and input timing. Use Windows private-byte sampling for process residency, ETW/WPR for scheduling/I/O attribution and GPU tooling for texture/upload/compositor cost. Record sampling intervals and phase boundaries; heap, private bytes and GPU memory are different quantities.

## Record and interpret

For each capture retain: tool/version/mode, start/end conditions, total allocated bytes, allocation count, global live-heap peak, private-byte peak/settled values when measured, lifecycle markers, latency distributions when measured and known deviations. Mark unmeasured fields explicitly rather than deriving them from another metric.

Distinguish bounded process-lifetime caches, temporary churn and sustained growth. Compare lifecycle endpoints after resources have had time to retire, not just at the instant a tab closes. Check that rendered output, incremental/full-upload correctness and idle behavior remain unchanged. Re-profile after every optimization and reassess the dominant owner before choosing another; source inspection alone establishes neither cost nor savings.
