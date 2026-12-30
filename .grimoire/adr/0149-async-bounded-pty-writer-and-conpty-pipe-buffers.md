# Asynchronous Bounded PTY Writer and ConPTY Pipe Buffers

**Status:** Active
**Date:** 2026-12-29
**Applies to:** `crates/harbor-pty/src/windows.rs`, `crates/harbor-pty/src/windows/handle.rs`, `crates/harbor-pty/src/windows/io.rs`, `crates/harbor-pty/src/lib.rs`, `crates/harbor-terminal/src/io/writer.rs`, `crates/harbor-terminal/src/io/pty.rs`, `crates/harbor-terminal/src/io.rs`, `crates/harbor-server/src/workspace/commands.rs`
**Enforced by:** `crates/harbor-pty/src/windows/tests.rs`, `crates/harbor-pty/src/tests/pty.rs`, `crates/harbor-terminal/src/io/writer.rs`, `crates/harbor-terminal/src/io/tests.rs`, `crates/harbor-server/src/workspace/tests.rs`
**Revisit when:** Windows ConPTY exposes native overlapped/asynchronous I/O handles or Harbor introduces configurable per-session PTY write-queue budgets.
**Extends:** [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md), [ADR 0095](./0095-event-driven-resize-barrier-and-shared-reader-dispatch.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0124](./0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)
**Note (2026-12-30):** `OwnedHandle::pipe()` / `CONPTY_PIPE_BUFFER_SIZE` moved into `crates/harbor-pty/src/windows/handle.rs` and `PtyReader` / `PtyWriter` / `reader_io_error` moved into `crates/harbor-pty/src/windows/io.rs`, while `Pty::shutdown` and `CancelSynchronousIo` remain in `crates/harbor-pty/src/windows.rs`.

## Context

GitHub Issue [#422](https://github.com/wangjq4214/harbor/issues/422) reported that connecting to a remote SSH host through PowerShell inside Harbor could freeze terminal input, output draining, and server-authoritative mouse text selection together under remote backpressure. Previously:

1. `OwnedHandle::pipe()` created ConPTY input/output anonymous pipes with size `0` (Windows' ~4 KB default), causing transient input bursts to block `WriteFile` immediately once `ssh.exe` / ConPTY stopped draining stdin.
2. `TerminalSession::write_pty` executed synchronous blocking `WriteFile` directly on the single-threaded `harbor-server` event loop (`runtime.rs`), stalling output draining, selection updates, and all other sessions whenever one PTY input pipe stalled.
3. Because `TerminalIo::process_reader_bytes` emits automatic VT query replies (`DSR`/`DA`/`OSC`) and `TerminalIo::write_mouse_event` emits VT pointer reports, output draining and mouse movement could also trigger blocking writes on the event loop.

## Decision

1. **64 KiB ConPTY anonymous pipes:**
   - `OwnedHandle::pipe()` in `crates/harbor-pty/src/windows.rs` sets `CONPTY_PIPE_BUFFER_SIZE = 64 * 1024` (64 KiB) on `CreatePipe` for ConPTY input/output pipes to absorb transient bursts without immediate kernel-buffer saturation.

2. **Dedicated `harbor-terminal-writer` thread and dual-bounded queue:**
   - `TerminalPty` (`crates/harbor-terminal/src/io/pty.rs`) spawns a dedicated `harbor-terminal-writer` thread pumping a `PtyWriteQueue` (`crates/harbor-terminal/src/io/writer.rs`) bounded simultaneously by **`1 MiB` (`1024 * 1024` bytes)** and **`256` queued items**.
   - `pump_writer` releases the queue mutex before calling `Write::write`, ensuring `TerminalSession::write_pty` / `Terminal::write_pty` never block the `harbor-server` event loop.

3. **Explicit backpressure semantics and server isolation:**
   - **VT mouse move (`TerminalPointerPhase::Move`):** Consecutive trailing `MouseMove` payloads coalesce in-place at the queue tail (preserving order relative to key and mouse-button/wheel events) and silently drop (`Ok(false)`) when the queue is saturated; mouse button `Down`/`Up`/`Cancel` and wheel events are never silently dropped.
   - **Normal input (keyboard, paste, focus, button/wheel mouse, VT query replies, `harbor ctl send`):** Saturation returns a typed `PtyWriteError::Backpressure` error and emits a rate-limited `tracing::warn!` (at most once per `1 s` per session with a suppressed count), without pushing UI `NotificationCard` spam or retiring/closing the session.
   - **Broadcast Input isolation:** In `crates/harbor-server/src/workspace/commands.rs`, `handle_terminal_input`, `handle_paste`, and `handle_paste_image_path` (via `broadcast_write`) log per-pane errors and continue delivering input to remaining healthy panes in the same tab when one pane is backpressured.

4. **Non-blocking `CancelSynchronousIo` writer shutdown:**
   - `ReaderShutdown` / `ReaderCompletion` in `crates/harbor-pty/src/lib.rs` generalize to `EndpointShutdown` / `EndpointCompletion` covering both `PtyReaderEndpoint` and `PtyWriter`.
   - `TerminalPty::drop` closes `writer_queue` before transferring `(reader, writer_thread)` into `PtyControl::shutdown(reader, writer)`. On Windows, `harbor-pty-shutdown` and `harbor-pty-reaper` cancel blocked `ReadFile`/`WriteFile` calls via `CancelSynchronousIo` (`ERROR_OPERATION_ABORTED` mapped to `io::ErrorKind::Interrupted`), await completion acknowledgements off the event loop, and join both threads before closing ConPTY.

## Alternatives Rejected

- **Increasing only the Windows pipe buffer without an async writer thread:** Rejected because a sufficiently stalled remote SSH consumer will still fill a 64 KiB kernel pipe and freeze the single-threaded `harbor-server` event loop.
- **Silent-dropping normal keyboard/paste input or unbounded queueing:** Rejected because silently dropping keystrokes hides data loss (while UI notices on every keystroke would flood the user), and an unbounded queue permits unbounded memory growth under sustained remote stalls.
- **Single-axis item-count limit without byte budget:** Rejected because 256 large paste payloads could still consume excessive memory without a 1 MiB byte cap.

## Consequences

- Input stalls in one ConPTY/SSH session no longer freeze `harbor-server` output draining, text selection, or unrelated tabs/panes.
- Callers needing synchronous confirmation of mock-writer output in tests synchronize explicitly on `PtyWriteQueue::wait_until_idle` / `Terminal::wait_for_pty_writer_idle`.
- `PtyControl::shutdown` requires both the reader `JoinHandle` and an `Option<JoinHandle<()>>` for any thread owning `PtyWriter`.
