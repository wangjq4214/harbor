//! Dedicated PTY writer thread and dual-bounded write queue.

use std::{
    collections::VecDeque,
    fmt,
    io::Write,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// Maximum buffered payload bytes in the PTY write queue (1 MiB).
pub(crate) const PTY_WRITE_QUEUE_MAX_BYTES: usize = 1024 * 1024;
/// Maximum buffered write items in the PTY write queue.
pub(crate) const PTY_WRITE_QUEUE_MAX_ITEMS: usize = 256;
const BACKPRESSURE_WARN_INTERVAL: Duration = Duration::from_secs(1);

/// Non-blocking PTY write failure returned when input cannot be queued.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PtyWriteError {
    /// The terminal has no active PTY session.
    NoActivePty,
    /// The bounded PTY write queue is saturated by downstream backpressure.
    Backpressure {
        queued_bytes: usize,
        queued_items: usize,
        attempted_bytes: usize,
    },
    /// The PTY writer thread has exited or its queue has been closed.
    WriterClosed,
}

impl fmt::Display for PtyWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActivePty => f.write_str("terminal has no active pty"),
            Self::Backpressure {
                queued_bytes,
                queued_items,
                attempted_bytes,
            } => write!(
                f,
                "pty write queue saturated ({queued_items} items, {queued_bytes} bytes queued; rejected {attempted_bytes} bytes)"
            ),
            Self::WriterClosed => f.write_str("terminal pty writer is closed"),
        }
    }
}

impl std::error::Error for PtyWriteError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WritePriority {
    Normal,
    MouseMove,
}

#[derive(Debug)]
struct WriteItem {
    priority: WritePriority,
    bytes: Vec<u8>,
}

struct WriteQueueState {
    chunks: VecDeque<WriteItem>,
    queued_bytes: usize,
    max_bytes: usize,
    max_items: usize,
    closed: bool,
    in_flight: bool,
    last_backpressure_warn: Option<Instant>,
    suppressed_backpressure_warnings: u64,
}

struct SharedWriteQueue {
    state: Mutex<WriteQueueState>,
    work_ready: Condvar,
    idle: Condvar,
}

/// Thread-safe, non-blocking handle to the bounded PTY write queue.
#[derive(Clone)]
pub(super) struct PtyWriteQueue {
    shared: Arc<SharedWriteQueue>,
}

impl PtyWriteQueue {
    pub(super) fn new() -> Self {
        Self::with_limits(PTY_WRITE_QUEUE_MAX_BYTES, PTY_WRITE_QUEUE_MAX_ITEMS)
    }

    pub(super) fn with_limits(max_bytes: usize, max_items: usize) -> Self {
        Self {
            shared: Arc::new(SharedWriteQueue {
                state: Mutex::new(WriteQueueState {
                    chunks: VecDeque::new(),
                    queued_bytes: 0,
                    max_bytes,
                    max_items,
                    closed: false,
                    in_flight: false,
                    last_backpressure_warn: None,
                    suppressed_backpressure_warnings: 0,
                }),
                work_ready: Condvar::new(),
                idle: Condvar::new(),
            }),
        }
    }

    /// Enqueues normal input (keyboard, paste, focus, mouse buttons/wheel, VT replies).
    /// Returns `Err(PtyWriteError::Backpressure)` without blocking if either limit is exceeded.
    pub(super) fn enqueue_normal(&self, bytes: &[u8]) -> Result<(), PtyWriteError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(PtyWriteError::WriterClosed);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let next_bytes = state.queued_bytes.saturating_add(bytes.len());
        if state.chunks.len() >= state.max_items || next_bytes > state.max_bytes {
            let now = Instant::now();
            if state
                .last_backpressure_warn
                .is_none_or(|prev| now.duration_since(prev) >= BACKPRESSURE_WARN_INTERVAL)
            {
                tracing::warn!(
                    queued_bytes = state.queued_bytes,
                    queued_items = state.chunks.len(),
                    attempted_bytes = bytes.len(),
                    suppressed = state.suppressed_backpressure_warnings,
                    "PTY write queue saturated; rejecting input under backpressure"
                );
                state.last_backpressure_warn = Some(now);
                state.suppressed_backpressure_warnings = 0;
            } else {
                state.suppressed_backpressure_warnings =
                    state.suppressed_backpressure_warnings.saturating_add(1);
            }
            return Err(PtyWriteError::Backpressure {
                queued_bytes: state.queued_bytes,
                queued_items: state.chunks.len(),
                attempted_bytes: bytes.len(),
            });
        }
        state.queued_bytes = next_bytes;
        state.chunks.push_back(WriteItem {
            priority: WritePriority::Normal,
            bytes: bytes.to_vec(),
        });
        self.shared.work_ready.notify_one();
        Ok(())
    }

    /// Enqueues a VT mouse-move report, coalescing consecutive trailing move reports and
    /// silently dropping under backpressure so mouse movement never stalls the server loop.
    pub(super) fn enqueue_mouse_move(&self, bytes: &[u8]) -> Result<bool, PtyWriteError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(PtyWriteError::WriterClosed);
        }
        if bytes.is_empty() {
            return Ok(false);
        }
        if let Some(back_len) = state
            .chunks
            .back()
            .filter(|back| back.priority == WritePriority::MouseMove)
            .map(|back| back.bytes.len())
        {
            let next_bytes = state
                .queued_bytes
                .saturating_sub(back_len)
                .saturating_add(bytes.len());
            if next_bytes <= state.max_bytes {
                state.queued_bytes = next_bytes;
                let back = state
                    .chunks
                    .back_mut()
                    .expect("trailing mouse-move item exists");
                back.bytes.clear();
                back.bytes.extend_from_slice(bytes);
                self.shared.work_ready.notify_one();
                return Ok(true);
            }
            return Ok(false);
        }

        let next_bytes = state.queued_bytes.saturating_add(bytes.len());
        if state.chunks.len() >= state.max_items || next_bytes > state.max_bytes {
            return Ok(false);
        }
        state.queued_bytes = next_bytes;
        state.chunks.push_back(WriteItem {
            priority: WritePriority::MouseMove,
            bytes: bytes.to_vec(),
        });
        self.shared.work_ready.notify_one();
        Ok(true)
    }

    /// Disconnects the queue and wakes the writer thread for shutdown.
    pub(super) fn close(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        state.chunks.clear();
        state.queued_bytes = 0;
        self.shared.work_ready.notify_all();
        self.shared.idle.notify_all();
    }

    pub(super) fn wait_until_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        while (!state.chunks.is_empty() || state.in_flight) && !state.closed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next_state, wait_result) = self
                .shared
                .idle
                .wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next_state;
            if wait_result.timed_out()
                && (!state.chunks.is_empty() || state.in_flight)
                && !state.closed
            {
                return false;
            }
        }
        true
    }
}

pub(super) fn pump_writer<W: Write>(mut writer: W, queue: PtyWriteQueue) {
    let shared = queue.shared;
    loop {
        let item = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.chunks.is_empty() && !state.closed {
                state = shared
                    .work_ready
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
            if state.closed {
                break;
            }
            let item = state
                .chunks
                .pop_front()
                .expect("chunks must be non-empty after wake");
            state.queued_bytes = state.queued_bytes.saturating_sub(item.bytes.len());
            state.in_flight = true;
            item
        };

        let mut offset = 0;
        let mut fatal_error = false;
        while offset < item.bytes.len() {
            match writer.write(&item.bytes[offset..]) {
                Ok(0) => {
                    tracing::warn!("terminal pty writer wrote zero bytes; stopping writer");
                    fatal_error = true;
                    break;
                }
                Ok(written) => {
                    offset += written;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    if shared
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .closed
                    {
                        fatal_error = true;
                        break;
                    }
                }
                Err(error) => {
                    if !shared
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .closed
                    {
                        tracing::warn!(error = %error, "terminal pty writer stopped after write error");
                    }
                    fatal_error = true;
                    break;
                }
            }
        }

        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.in_flight = false;
        if fatal_error {
            state.closed = true;
            state.chunks.clear();
            state.queued_bytes = 0;
            shared.idle.notify_all();
            break;
        }
        if state.chunks.is_empty() || state.closed {
            shared.idle.notify_all();
        }
    }

    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.in_flight = false;
    state.closed = true;
    state.chunks.clear();
    state.queued_bytes = 0;
    shared.idle.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_queue_enforces_max_items_and_max_bytes_and_recovers_after_drain() {
        let queue = PtyWriteQueue::with_limits(16, 3);
        queue.enqueue_normal(b"1234").unwrap();
        queue.enqueue_normal(b"5678").unwrap();
        queue.enqueue_normal(b"9012").unwrap();

        let item_limit_err = queue.enqueue_normal(b"x").unwrap_err();
        assert_eq!(
            item_limit_err,
            PtyWriteError::Backpressure {
                queued_bytes: 12,
                queued_items: 3,
                attempted_bytes: 1,
            }
        );

        let bytes_queue = PtyWriteQueue::with_limits(8, 16);
        bytes_queue.enqueue_normal(b"123456").unwrap();
        let byte_limit_err = bytes_queue.enqueue_normal(b"789").unwrap_err();
        assert_eq!(
            byte_limit_err,
            PtyWriteError::Backpressure {
                queued_bytes: 6,
                queued_items: 1,
                attempted_bytes: 3,
            }
        );

        let written = Arc::new(Mutex::new(Vec::new()));
        struct SharedVec(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedVec {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let writer_queue = queue.clone();
        let writer_out = Arc::clone(&written);
        let thread = std::thread::spawn(move || pump_writer(SharedVec(writer_out), writer_queue));
        assert!(queue.wait_until_idle(Duration::from_secs(2)));
        assert_eq!(*written.lock().unwrap(), b"123456789012");

        queue.enqueue_normal(b"after").unwrap();
        assert!(queue.wait_until_idle(Duration::from_secs(2)));
        assert_eq!(*written.lock().unwrap(), b"123456789012after");

        queue.close();
        thread.join().unwrap();
    }

    #[test]
    fn mouse_move_coalesces_at_tail_and_drops_silently_when_saturated() {
        let queue = PtyWriteQueue::with_limits(64, 3);
        queue.enqueue_normal(b"down").unwrap();
        assert!(queue.enqueue_mouse_move(b"m1").unwrap());
        assert!(queue.enqueue_mouse_move(b"m2").unwrap());
        assert!(queue.enqueue_mouse_move(b"m3").unwrap());
        // Coalescing must keep item count at 2 (down + m3), leaving room for up.
        queue.enqueue_normal(b"up").unwrap();
        assert_eq!(
            queue.enqueue_normal(b"overflow").unwrap_err(),
            PtyWriteError::Backpressure {
                queued_bytes: 8,
                queued_items: 3,
                attempted_bytes: 8,
            }
        );
        // Trailing item is Normal ("up"), so a new Move hits max_items and drops silently.
        assert!(!queue.enqueue_mouse_move(b"m4").unwrap());

        let out = Arc::new(Mutex::new(Vec::new()));
        struct SharedVec(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedVec {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let pump_queue = queue.clone();
        let pump_out = Arc::clone(&out);
        let thread = std::thread::spawn(move || pump_writer(SharedVec(pump_out), pump_queue));
        assert!(queue.wait_until_idle(Duration::from_secs(2)));
        assert_eq!(*out.lock().unwrap(), b"downm3up");
        queue.close();
        thread.join().unwrap();
    }
}
