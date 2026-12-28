# Event-Driven Resize Barrier and Shared Reader Dispatch

**Status:** Active
**Date:** 2026-10-27
**Applies to:** `crates/harbor-terminal/src/io/barrier.rs`, `crates/harbor-terminal/src/io.rs`, `crates/harbor-terminal/src/resize.rs`
**Enforced by:** `crates/harbor-terminal/src/io/async_resize_tests.rs`, `crates/harbor-terminal/src/terminal/tests/resize.rs`
**Revisit when:** PTY resize ordering stops using epoch-qualified BarrierAck synchronization.
**Related:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md).

## Context

Harbor's blocking PTY reader thread publishes byte chunks over a channel. Draining the channel opportunistically before resize cannot establish an ordering boundary—a concurrent read can complete and publish after the drain but before resize commit, causing pre-resize bytes to be parsed against new geometry. Earlier synchronous UI-thread `recv_timeout` waiting stalled the UI and held a `Terminal` lock while waiting, and normal `TerminalIo::drain` previously dropped `ReaderEvent::BarrierAck` events.

## Decision

- **Interruptible, epoch-qualified reader barrier:** Before resize preparation, request a barrier for a unique epoch; the platform PTY interrupts any blocked read, publishes every completed pre-barrier read exactly once, emits `ReaderEvent::BarrierAck(epoch)`, and pauses until explicit resume. (This orders reader-observed chunks, not unread bytes still in an OS pipe.)
- **Event-driven acquisition without UI blocking:** Wait for the matching `BarrierAck` asynchronously via event-driven progress without blocking the UI or holding a `Terminal` lock during acquisition.
- **Shared ordered reader dispatch:** Route normal PTY drain and resize coordination through one ordered reader-event dispatch so normal drains forward `BarrierAck` to resize coordination instead of consuming it as a no-op. Pre-ACK bytes parse under old geometry; post-ACK bytes after commit parse under committed new geometry.
- **Latest-target coalescing and failure release:** Coalesce continuous resize requests to the latest target dimensions. Timeout, session closure, and PTY failures must release/resume the reader without leaving it paused and enter explicit fault recovery if rollback is incomplete.
- **Coherent multi-tab font reload:** Font-driven resize across terminals remains one application-coordinated configuration transaction ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md)) rather than allowing partial acceptance.

## Consequences

- Opportunistic drains are not sufficient for resize correctness; reader pause/resume and shared ACK dispatch prevent geometry corruption without UI-thread stalls.
