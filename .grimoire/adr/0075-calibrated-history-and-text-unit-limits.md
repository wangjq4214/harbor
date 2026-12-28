# Calibrated Numeric Limits for Bounded History and Text Units

**Status:** Active
**Date:** 2026-10-21
**Applies to:** `crates/harbor-terminal/src/history_calibration.rs`, `crates/harbor-config/src/lib.rs`
**Enforced by:** `crates/harbor-terminal/src/history_calibration.rs`, `crates/harbor-terminal/src/screen/text_admission_tests.rs`
**Revisit when:** Cell/ring memory layout or measured resize overhead invalidates the 4000/16000 row, 4/16 MiB byte, or 1024-byte unit limits.
**Refines:** [ADR 0073](./0073-session-history-accounting-and-text-unit-overflow.md).

## Context

[ADR 0073](./0073-session-history-accounting-and-text-unit-overflow.md) established dual physical-row and UTF-8 byte history ceilings plus a fixed per-text-unit protective cap, leaving numeric values to measurement. Benchmarking retained-ring backing capacities (`57 × cols + 48` B/row: 4,608 B at 80 cols, 9,168 B at 160 cols), construct/resize timings, and text-unit cluster sizes produced the calibrated limits below.

## Decision

| Parameter | Adopted Value |
| --- | --- |
| Default primary history rows | `4000` |
| Maximum accepted history rows | `16000` |
| Default retained-content bytes | `4 MiB` |
| Maximum retained-content bytes | `16 MiB` |
| Fixed per-unit protective limit | `1024` UTF-8 source bytes |

- **Row limits rationale:** `4000` rows occupies ~18.4–36.7 MB owned backing at 80–160 columns (single-digit ms construct/resize); `16000` rows is the last step before modeled resize overlap reaches 149–295 MB. Users wanting the legacy footprint can set `max_rows = 1000`.
- **Content-byte limits rationale:** `4 MiB` never binds uniform ASCII within the row cap (52,428 rows) and binds dense 3 B/col text at 17,476 rows—just above `16000`—so it guards against short-wide/dense pathological retention without acting as the everyday constraint; `16 MiB` scales proportionally.
- **Text-unit limit rationale:** `1024` bytes admits realistic combining/VS16/ZWJ clusters (whereas 64 B or 256 B truncates real emoji/combining clusters) while bounding pathological live-cell growth.

## Consequences

- These values calibrate retained history/cell bounds and microbenchmark regressions; they are not process-wide private-bytes or GPU/VRAM ceilings.
