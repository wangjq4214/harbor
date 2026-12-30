# Diagnostics, Crash Reporting, and Windows Release Readiness

**Status:** Active
**Date:** 2026-11-27
**Applies to:** `crates/harbor-diagnostics/src/lib.rs`, `src/diagnostics.rs`, `crates/harbor-server/src/diagnostics.rs`
**Enforced by:** `crates/harbor-diagnostics/src/lib.rs`, `src/diagnostics/tests.rs`, `crates/harbor-server/src/diagnostics/tests.rs`, `tests/diagnostics_resilience.rs`
**Revisit when:** Logging becomes unbounded, diagnostics include raw terminal/env secrets, or config.toml auto-migrates on disk.
**Note (2026-12-30):** Binary diagnostics wrappers now share `DiagnosticsContext` and re-exported `WorkerGuard` from `harbor-diagnostics` (`crates/harbor-diagnostics/src/lib.rs`), which also hosts crate-local unit tests.

## Context

GUI release builds (`windows_subsystem = "windows"`) previously appended `harbor.log` without bounds and lacked panic hooks, fatal user feedback, shell exit codes, redacted diagnostic exports, and tiered Windows release readiness gates.

## Decision

1. **Bounded logging and crash retention:** Use size-bounded rolling `harbor.log` rotation and count-bounded `crash-*.log` files in the existing log directory (debug: launch cwd; release: `~/.harbor/`, intentionally unaffected by `harbor.portable` per `docs/app/releases.md`), handling unwritable paths without panicking.
2. **Interactive fatal feedback with test suppression:** Install a panic hook and fatal startup/GPU fault reporter that persists a redacted crash log and displays a native Windows `MessageBoxW` when no usable Harbor window exists in an interactive session (suppressible for tests/non-interactive runs).
3. **Auto-close crashed panes with actionable diagnostics:** Surface shell exit codes across `harbor-pty` and preserve automatic pane/tab close on exit rather than leaving crashed panes frozen—closing quietly on `0`, and logging redacted structured diagnostics plus emitting a 3-second floating notice ([ADR 0063](./0063-root-composable-escape-and-quiet-configuration-notices.md)) on non-zero exit when the window stays open.
4. **Shared redacted diagnostic bundle:** Provide one collector for `harbor --diagnostics [--output <dir>]` and Command Palette `Export Diagnostics`, producing a timestamped directory (`summary.json` + bounded log/crash tails) excluding terminal screen/scrollback, clipboard, env values, raw `config.toml`, and full custom shell args by default.
5. **Non-mutating configuration migration & tiered release gates:** Never automatically rewrite user `config.toml` (no `schema_version` auto-upgrade); rely on backward-compatible parsing, unknown-key warnings, and documented migration. Separate **Preview** from **Daily-use** Windows release readiness (`docs/app/releases.md`).

## Consequences

- Support and fatal failures are diagnosable in GUI release builds without leaking terminal or credential data, while `harbor.portable` config isolation remains unchanged.
