# Adaptive Keyboard Pane Resize Stepping

**Status:** Active
**Date:** 2026-12-24
**Applies to:** `crates/harbor-server/src/workspace/pane_tree.rs`, `crates/harbor-ipc/src/protocol/session.rs`, `src/remote_session/convert.rs`
**Enforced by:** `crates/harbor-server/src/workspace/tests.rs`, `crates/harbor-ipc/src/protocol/tests.rs`
**Revisit when:** Keyboard pane resize switches away from 40.0 dp viewport-adaptive stepping clamped to [0.01, 0.05].
**Extends:** [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)

## Context

[ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md) established server-authoritative pane split ratios (`0.05..=0.95`) with keyboard resizing (`app.resize-pane-{left,right,up,down}`) stepping the nearest matching-axis ancestor `PaneNodeDto::Split` by a fixed `±0.05` (`5%`). On fullscreen or large high-resolution monitors, a fixed `5%` ratio step produces overly coarse visual jumps per keypress, while smaller windows still need visible movement per press.

Known alternatives considered:

1. **Terminal cell-based stepping (columns/rows):** Couples divider step size to font zoom changes rather than viewport dimensions.
2. **Discrete viewport-width tiers (e.g., 5% / 3% / 2%):** Simpler, but creates sudden step jumps across tier thresholds.
3. **Client-side calculation reusing `SetSplitRatio`:** Avoids an IPC protocol bump, but splits resize policy away from `harbor-server` and would require duplicating maximize auto-restore handling on the client.

## Decision

- **Logical-dp adaptive ratio stepping on `harbor-server`:** Target a consistent `40.0 dp` visual step per keypress along the active split axis, converted to a ratio delta `TARGET_RESIZE_STEP_DP / container_extent_dp` and clamped to `[0.01, 0.05]` (`1%..=5%`). Small containers (`<= 800 dp`) retain the `5%` step floor/cap for responsive movement, standard/fullscreen displays scale smoothly (`~3.1%` at `1280 dp`, `~2.1%` at `1920 dp`, `~1.56%` at `2560 dp`), and ultra-wide containers (`>= 4000 dp`) floor at `1%`.
- **Nested split container scaling:** Compute `container_extent_dp` by multiplying the workspace logical dimension along the matching axis by each matching-axis ancestor's clamped branch fraction (`ratio` for `First`, `1.0 - ratio` for `Second`) down to the target split, ignoring divider thickness to keep `pane_tree` pure topology math. Top-level and nested splits therefore move by matching visual distances.
- **IPC extension with deterministic fallback:** Extend `PaneActionDto::ResizeDirection` to carry `viewport_size: Option<LogicalSizeDto>` (computed client-side from the union bounding box of `PaneAllocations::latest()`) and bump `harbor-ipc` `PROTOCOL_VERSION` from `20` to `21`. When `viewport_size` is `None` or contains non-finite/non-positive values, `harbor-server` deterministically falls back to `0.05`.
- **Server authority unchanged:** `harbor-server` continues to own step calculation, `0.05..=0.95` split-ratio clamping, and maximize auto-restore semantics. No `config.toml` knobs are added.

## Consequences

- Keyboard pane resizing produces DPI-independent, visually consistent increments across windowed, fullscreen, and nested split layouts while preserving responsive movement in small windows.
- `harbor-ipc` `PROTOCOL_VERSION` advances from `20` to `21`, requiring matching client and server builds as established by the versioned handshake contract.
- Unspecified or invalid viewport hints safely degrade to the previous `±0.05` behavior without affecting server-authoritative ratio bounds.
