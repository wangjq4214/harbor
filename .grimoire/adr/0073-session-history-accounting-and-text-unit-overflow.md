# Session History Accounting and Text-Unit Overflow

**Status:** Active
**Date:** 2026-10-20
**Applies to:** `crates/harbor-terminal/src/history_calibration.rs`, `crates/harbor-terminal/src/normal_buf.rs`, `crates/harbor-terminal/src/screen/edit/cell_writer.rs`
**Enforced by:** `crates/harbor-terminal/src/screen/history_tests.rs`, `crates/harbor-terminal/src/screen/text_admission_tests.rs`
**Revisit when:** Primary scrollback drops dual row/byte ceilings or text-unit overflow becomes non-destructive.
**Supersedes in part:** [ADR 0044](./0044-unicode-text-unit-and-presentation-width-policy.md) (only unqualified source-text retention for exceptionally large text units exceeding the calibrated protective limit).
**Parameterized by:** [ADR 0075](./0075-calibrated-history-and-text-unit-limits.md).

## Context

Physical-row limits alone cannot bound variable-length Unicode cell suffixes, and a history byte cap alone cannot bound live-cell suffix growth. Harbor also needed clear live-reload semantics when a user shrinks history limits.

## Decision

- **Dual per-session primary-history limits:** Each session independently enforces both a physical-row ceiling and a retained UTF-8 source-content byte ceiling on primary scrollback (including primary history saved behind an active alternate screen), evicting oldest physical rows first without splitting ordinary text units. Live viewport and alternate-screen text are excluded from the history byte count. History source bytes are distinct from allocator capacity, process memory, or GPU/atlas residency.
- **Destructive live budget reload:** Accepted history-budget reloads apply atomically to existing and future sessions ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)). Reducing a limit immediately evicts excess oldest history; increasing it permits future growth without restoring already-evicted rows.
- **Fixed oversized text-unit cap:** Enforce a fixed protective byte limit ([ADR 0075](./0075-calibrated-history-and-text-unit-limits.md): 1024 UTF-8 bytes) per retained text unit, including in live primary and alternate viewports. Once reached, freeze the scalar-aligned admitted prefix and drop further combining/ZWJ extensions of that unit (even across fragmented PTY reads) until the next independent unit resumes normal admission. Rendering, copy, search, and reflow consume the surviving prefix; dropped extensions are unrecoverable.

## Consequences

- Neither pathological combining chains nor dense multi-byte rows can grow retained history or live cells without bound, while normal Unicode units within 1024 bytes preserve full [ADR 0044](./0044-unicode-text-unit-and-presentation-width-policy.md) semantics.
