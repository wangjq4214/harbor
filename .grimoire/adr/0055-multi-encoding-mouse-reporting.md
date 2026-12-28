# Multi-Encoding Mouse Reporting

**Status:** Active
**Date:** 2026-10-11
**Applies to:** `crates/harbor-terminal/src/input/mouse.rs`, `crates/harbor-terminal/src/pointer.rs`
**Enforced by:** `crates/harbor-terminal/src/pointer/mouse_tests.rs`, `crates/harbor-terminal/src/input/tests.rs`
**Revisit when:** Supported VT mouse tracking modes or encoding priority (?1016 > ?1006 > ?1015 > ?1005 > legacy) change.

## Context

Harbor needed to extend SGR-only (`?1006`) mouse reporting to legacy `CSI M`, UTF-8 (`?1005`), urxvt (`?1015`), SGR pixel (`?1016`), and horizontal wheel reporting while preserving clear separation between tracking modes (`?1000`/`?1002`/`?1003`) and wire encodings.

## Decision

- Maintain independent tracking state (`?1003 > ?1002 > ?1000`, revealing lower priority on disable) and independent encoding priority (`?1016 > ?1006 > ?1015 > ?1005 > legacy`), each individually queryable via DECRPM. Encoding modes alone do not enable tracking; `RIS` clears both.
- Default to legacy `CSI M` when tracking is enabled with no extended encoding, preserving `?1000`/`?1002`/`?1003` press/release/motion semantics without adding press-only `?9`. Suppress legacy reports if either 1-based coordinate exceeds 223 rather than truncating or wrapping.
- Derive 1-based `?1016` pixel coordinates from content-relative physical pixels inside the terminal boundary without discarding sub-cell precision; `WheelPixel` governs delta units, not coordinate encoding.
- Emit horizontal SGR wheel reports using buttons 66/67; dual-axis wheel events emit both nonzero axes deterministically. Tracked mouse input retains precedence over local selection/scrollback even when an event produces no wire report.

## Consequences

- Legacy applications work without `?1006`, unrepresentable legacy coordinates fail safely via suppression, and coordinate/mode selection stay consistent inside `harbor-terminal`.
