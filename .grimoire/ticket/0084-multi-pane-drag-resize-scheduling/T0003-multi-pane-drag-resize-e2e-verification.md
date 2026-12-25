# Multi-pane drag-resize E2E verification

**Ticket ID:** T0003
**Source:** [0084-multi-pane-drag-resize-scheduling.md](../../spec/0084-multi-pane-drag-resize-scheduling.md) (Issue `#381`, [ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md), [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md))
**Status:** Done

## Goal

Verify the combined client and server multi-pane drag-resize behavior end to end—confirming coalescing, active/focused-pane priority, immediate final-size convergence, ordered PTY byte/barrier guarantees under concurrent output, and zero dropped updates—and pass all repository quality gates required by Issue `#381`.

## Affected Surfaces

- `crates/harbor-server/tests/server_runtime.rs` and/or `tests/client_server_e2e.rs` (multi-pane resize E2E/runtime tests)
- No production API or IPC protocol changes unless a verified defect is uncovered while testing.

## Approach

- Add focused, deterministic multi-pane runtime/E2E tests covering:
  1. Bursting overlapping `ClientMessage::ResizePanes` targets across a focused pane, a secondary visible pane in the same tab, and a background tab pane—verifying coalescing, focused-pane commit priority, bounded per-turn progress, and final-size convergence with no dropped updates.
  2. Drag-resize storm interleaved with concurrent PTY output—verifying [ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md) pre-ACK/post-ACK geometry ordering and [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md) intent separation (including shrinking/growing and returning to an earlier size).
  3. Immediate convergence on release/final dimensions for split-divider and window resize sequences.
- Run the full verification commands required by Issue `#381` and repository policy:
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `cargo clippy --all-targets --all-features -- -D warnings`

## Dependencies and Coordination

- **Blocked by:** T0001 (server bounded/prioritized resize scheduling) and T0002 (client drag-resize throttling and release flush).
- **Blocks:** None.
- **Coordination risks:** Reuses existing server runtime / client-server test harnesses; avoid flaky wall-clock timing assumptions by driving deterministic instants or bounded polling with clear timeouts.

## Acceptance

- [x] Automated runtime/E2E tests verify multi-pane resize coalescing, focused/visible-pane priority over background panes, final-size convergence, and zero dropped updates.
- [x] Automated tests verify ordered PTY byte/barrier semantics and intent-vs-committed separation during concurrent output and overlapping resize targets ([ADR 0095](../../adr/0095-event-driven-resize-barrier-and-shared-reader-dispatch.md), [ADR 0096](../../adr/0096-bounded-multi-tab-resize-scheduling.md)).
- [x] `cargo test --workspace` passes.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes.
- [x] `cargo clippy --all-targets --all-features -- -D warnings` passes.

## Out of Scope

- Single-pane `harbor-terminal` reflow benchmarking or optimization (`#377` / [Spec 0083](../../spec/0083-primary-buffer-resize-reflow-optimization.md)).
- Re-architecting IPC transport or adding new `PROTOCOL_VERSION` fields.
