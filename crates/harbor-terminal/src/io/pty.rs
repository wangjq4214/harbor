//! PTY reader/writer thread lifecycle, chunk pumping, and barrier command servicing.

use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::JoinHandle,
    time::Duration,
};

use harbor_pty::PtyControl;

use super::{
    chunk::{ReaderBuffers, ReaderChunk, ReaderRecycle},
    writer::{PtyWriteQueue, pump_writer},
};

/// The maximum number of parser events buffered between the blocking PTY reader
/// and the UI thread. Backpressure here bounds memory without blocking UI.
pub(crate) const PTY_QUEUE_CAPACITY: usize = 32;
pub(super) const RESIZE_BARRIER_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const POST_BARRIER_BUFFER_LIMIT_BYTES: usize = 1024 * 1024;

pub(super) type ReaderInterrupt =
    Arc<dyn Fn(&JoinHandle<()>) -> anyhow::Result<()> + Send + Sync + 'static>;
pub(super) type Wake = Arc<Mutex<dyn Fn() -> bool + Send>>;

#[derive(Debug)]
pub(super) enum ReaderEvent {
    Bytes(ReaderChunk),
    BarrierAck(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReaderCommand {
    Barrier(u64),
    Resume(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReaderCommandStatus {
    Idle,
    Resumed,
    Disconnected,
    Eof,
}

/// I/O and shutdown resources sharing the terminal's lifetime.
pub(super) struct TerminalPty {
    pub(super) output: Option<Receiver<ReaderEvent>>,
    pub(super) recycle: ReaderRecycle,
    pub(super) commands: Sender<ReaderCommand>,
    pub(super) writer_queue: PtyWriteQueue,
    pub(super) writer_thread: Option<JoinHandle<()>>,
    pub(super) reader: Arc<Mutex<Option<JoinHandle<()>>>>,
    pub(super) reader_paused_epoch: Arc<AtomicU64>,
    pub(super) control: Option<PtyControl>,
    pub(super) wake_pending: Arc<AtomicBool>,
    pub(super) wake: Wake,
    pub(super) next_barrier_epoch: u64,
    pub(super) test_interrupt: Option<ReaderInterrupt>,
    pub(super) barrier_timeout: Duration,
}

impl TerminalPty {
    pub(super) fn try_new<R, W>(
        reader: R,
        writer: W,
        control: Option<PtyControl>,
        wake: impl Fn() -> bool + Send + 'static,
    ) -> anyhow::Result<Self>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        // SAFETY: std::thread::Builder::spawn returns Err only when it did not
        // launch a thread; it drops the closure and captured reader on failure.
        unsafe {
            Self::try_new_with_spawn(reader, writer, control, wake, |pump| {
                std::thread::Builder::new()
                    .name("harbor-terminal-reader".into())
                    .spawn(pump)
            })
        }
    }

    /// # Safety
    /// If `spawn` returns an error, it must not have started the pump and
    /// must have dropped the pump closure (including its reader endpoint).
    pub(super) unsafe fn try_new_with_spawn<R, W>(
        reader: R,
        writer: W,
        control: Option<PtyControl>,
        wake: impl Fn() -> bool + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> anyhow::Result<Self>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let writer_queue = PtyWriteQueue::new();
        let writer_pump_queue = writer_queue.clone();
        let writer_thread = match std::thread::Builder::new()
            .name("harbor-terminal-writer".into())
            .spawn(move || pump_writer(writer, writer_pump_queue))
        {
            Ok(thread) => thread,
            Err(error) => {
                // SAFETY: neither reader nor writer threads started.
                if let Some(control) = control {
                    unsafe { control.shutdown_unstarted() };
                }
                return Err(error.into());
            }
        };

        let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
        let (commands, reader_commands) = mpsc::channel();
        let (reader_buffers, recycle) = ReaderBuffers::pair();
        let wake_pending = Arc::new(AtomicBool::new(false));
        let reader_wake_pending = Arc::clone(&wake_pending);
        let wake: Wake = Arc::new(Mutex::new(wake));
        let reader_wake = Arc::clone(&wake);
        let reader_paused_epoch = Arc::new(AtomicU64::new(0));
        let pump_paused_epoch = Arc::clone(&reader_paused_epoch);
        let reader = spawn(Box::new(move || {
            pump_reader_with_state(
                reader,
                output_tx,
                reader_commands,
                reader_wake_pending,
                move || (reader_wake.lock().unwrap_or_else(|e| e.into_inner()))(),
                || {},
                reader_buffers,
                pump_paused_epoch,
                POST_BARRIER_BUFFER_LIMIT_BYTES,
            )
        }));
        let reader = match reader {
            Ok(reader) => reader,
            Err(error) => {
                // Writer has not received any queued payloads yet, so closing
                // its queue unblocks it cleanly before unstarted teardown.
                writer_queue.close();
                let _ = writer_thread.join();
                // SAFETY: a failed spawn drops its closure and captured reader
                // before returning; the writer thread has already exited above.
                if let Some(control) = control {
                    unsafe { control.shutdown_unstarted() };
                }
                return Err(error.into());
            }
        };
        Ok(Self {
            output: Some(output),
            recycle,
            commands,
            writer_queue,
            writer_thread: Some(writer_thread),
            reader: Arc::new(Mutex::new(Some(reader))),
            reader_paused_epoch,
            control,
            wake_pending,
            wake,
            next_barrier_epoch: 1,
            test_interrupt: None,
            barrier_timeout: RESIZE_BARRIER_TIMEOUT,
        })
    }

    pub(super) fn is_reader_finished(&self) -> bool {
        self.reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
    }

    #[cfg(test)]
    pub(super) fn take_reader(&mut self) -> Option<JoinHandle<()>> {
        self.reader.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

impl Drop for TerminalPty {
    fn drop(&mut self) {
        // Close the write queue and disconnect the output receiver before shutdown
        // so both background threads unblock and release their endpoints.
        self.writer_queue.close();
        drop(self.output.take());
        let control = self.control.take();
        let reader = self.reader.lock().unwrap_or_else(|e| e.into_inner()).take();
        let writer = self.writer_thread.take();
        match (control, reader) {
            (Some(control), Some(reader)) => control.shutdown(reader, writer),
            (None, Some(reader)) => {
                // Keep-alive test readers park after their last chunk; unpark so
                // they observe EOF and exit instead of leaking the thread.
                reader.thread().unpark();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
impl TerminalPty {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_test_stub<W: Write + Send + 'static>(
        output: Option<Receiver<ReaderEvent>>,
        recycle: ReaderRecycle,
        commands: Sender<ReaderCommand>,
        writer: W,
        reader: Option<JoinHandle<()>>,
        wake_pending: Arc<AtomicBool>,
        wake: Wake,
        next_barrier_epoch: u64,
        test_interrupt: Option<ReaderInterrupt>,
        barrier_timeout: Duration,
    ) -> Self {
        let writer_queue = PtyWriteQueue::new();
        let writer_pump_queue = writer_queue.clone();
        let writer_thread = std::thread::Builder::new()
            .name("harbor-terminal-writer-test".into())
            .spawn(move || pump_writer(writer, writer_pump_queue))
            .expect("spawn test terminal writer");
        Self {
            output,
            recycle,
            commands,
            writer_queue,
            writer_thread: Some(writer_thread),
            reader: Arc::new(Mutex::new(reader)),
            reader_paused_epoch: Arc::new(AtomicU64::new(0)),
            control: None,
            wake_pending,
            wake,
            next_barrier_epoch,
            test_interrupt,
            barrier_timeout,
        }
    }
}

#[cfg(all(test, feature = "render-pipeline"))]
impl TerminalPty {
    pub(super) fn set_test_barrier(
        &mut self,
        interrupt: impl Fn(&JoinHandle<()>) -> anyhow::Result<()> + Send + Sync + 'static,
        timeout: Duration,
    ) {
        self.test_interrupt = Some(Arc::new(interrupt));
        self.barrier_timeout = timeout;
    }
}

#[cfg(test)]
pub(super) fn pump_reader<R>(
    reader: R,
    output: mpsc::SyncSender<ReaderEvent>,
    commands: Receiver<ReaderCommand>,
    wake_pending: Arc<AtomicBool>,
    wake: impl Fn() -> bool,
    buffers: ReaderBuffers,
) where
    R: Read,
{
    pump_reader_with_after_read(reader, output, commands, wake_pending, wake, || {}, buffers);
}

#[cfg(test)]
pub(super) fn pump_reader_with_after_read<R>(
    reader: R,
    output: mpsc::SyncSender<ReaderEvent>,
    commands: Receiver<ReaderCommand>,
    wake_pending: Arc<AtomicBool>,
    wake: impl Fn() -> bool,
    after_read: impl FnMut(),
    buffers: ReaderBuffers,
) where
    R: Read,
{
    pump_reader_with_state(
        reader,
        output,
        commands,
        wake_pending,
        wake,
        after_read,
        buffers,
        Arc::new(AtomicU64::new(0)),
        POST_BARRIER_BUFFER_LIMIT_BYTES,
    );
}

struct PausedEpochGuard(Arc<AtomicU64>);

impl Drop for PausedEpochGuard {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn pump_reader_with_state<R>(
    mut reader: R,
    output: mpsc::SyncSender<ReaderEvent>,
    commands: Receiver<ReaderCommand>,
    wake_pending: Arc<AtomicBool>,
    wake: impl Fn() -> bool,
    mut after_read: impl FnMut(),
    mut buffers: ReaderBuffers,
    reader_paused_epoch: Arc<AtomicU64>,
    post_barrier_limit_bytes: usize,
) where
    R: Read,
{
    let _paused_guard = PausedEpochGuard(Arc::clone(&reader_paused_epoch));
    let notify = || {
        if !wake_pending.swap(true, Ordering::AcqRel) {
            wake()
        } else {
            true
        }
    };
    while let Ok(ReaderCommandStatus::Idle | ReaderCommandStatus::Resumed) = service_reader_commands(
        &mut reader,
        &commands,
        &output,
        &notify,
        &mut after_read,
        &mut buffers,
        &reader_paused_epoch,
        post_barrier_limit_bytes,
    ) {
        let mut chunk = buffers.take();
        let length = match reader.read(chunk.read_buffer()) {
            Ok(0) => break,
            Ok(length) => length,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                buffers.put_unread(chunk);
                match service_reader_commands(
                    &mut reader,
                    &commands,
                    &output,
                    &notify,
                    &mut after_read,
                    &mut buffers,
                    &reader_paused_epoch,
                    post_barrier_limit_bytes,
                ) {
                    Ok(ReaderCommandStatus::Idle | ReaderCommandStatus::Resumed) => continue,
                    Ok(ReaderCommandStatus::Disconnected | ReaderCommandStatus::Eof) | Err(()) => {
                        if matches!(error.kind(), std::io::ErrorKind::Interrupted) {
                            tracing::warn!(error = %error, "terminal pty reader stopped after interruption");
                        }
                        break;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "terminal pty reader stopped after read error");
                break;
            }
        };
        after_read();
        chunk.finish(length);
        if output.send(ReaderEvent::Bytes(chunk)).is_err() {
            break;
        }
        if !notify() {
            break;
        }
    }
    // One close-observation wake so a surviving view can drain disconnect
    // and release synchronized-output suppression without waiting for recovery.
    if !wake_pending.swap(true, Ordering::AcqRel) {
        let _ = wake();
    }
}

/// Services at most one pending barrier and returns whether the reader may continue.
///
/// While paused at a barrier, continues draining `reader` into a bounded local
/// buffer so ConPTY `ResizePseudoConsole` output cannot fill the OS pipe and
/// deadlock. Buffered bytes are published strictly after `Resume(epoch)`.
#[allow(clippy::too_many_arguments)]
fn service_reader_commands<R: Read>(
    reader: &mut R,
    commands: &Receiver<ReaderCommand>,
    output: &mpsc::SyncSender<ReaderEvent>,
    notify: &impl Fn() -> bool,
    after_read: &mut impl FnMut(),
    buffers: &mut ReaderBuffers,
    reader_paused_epoch: &AtomicU64,
    post_barrier_limit_bytes: usize,
) -> Result<ReaderCommandStatus, ()> {
    loop {
        let command = match commands.try_recv() {
            Ok(command) => command,
            Err(TryRecvError::Empty) => return Ok(ReaderCommandStatus::Idle),
            Err(TryRecvError::Disconnected) => {
                return Ok(ReaderCommandStatus::Disconnected);
            }
        };
        let ReaderCommand::Barrier(epoch) = command else {
            continue;
        };
        reader_paused_epoch.store(epoch, Ordering::Release);
        if output.send(ReaderEvent::BarrierAck(epoch)).is_err() || !notify() {
            reader_paused_epoch.store(0, Ordering::Release);
            return Err(());
        }

        let mut post_barrier = VecDeque::new();
        let mut buffered_bytes = 0usize;
        let mut eof_or_error = false;
        loop {
            match commands.try_recv() {
                Ok(ReaderCommand::Resume(resume_epoch)) if resume_epoch == epoch => break,
                Ok(_) => continue,
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    reader_paused_epoch.store(0, Ordering::Release);
                    return Ok(ReaderCommandStatus::Disconnected);
                }
            }

            if eof_or_error || buffered_bytes >= post_barrier_limit_bytes {
                match commands.recv() {
                    Ok(ReaderCommand::Resume(resume_epoch)) if resume_epoch == epoch => break,
                    Ok(_) => continue,
                    Err(_) => {
                        reader_paused_epoch.store(0, Ordering::Release);
                        return Ok(ReaderCommandStatus::Disconnected);
                    }
                }
            }

            let mut chunk = buffers.take();
            match reader.read(chunk.read_buffer()) {
                Ok(0) => {
                    buffers.put_unread(chunk);
                    eof_or_error = true;
                }
                Ok(length) => {
                    after_read();
                    chunk.finish(length);
                    buffered_bytes = buffered_bytes.saturating_add(length);
                    post_barrier.push_back(chunk);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    buffers.put_unread(chunk);
                }
                Err(error) => {
                    buffers.put_unread(chunk);
                    tracing::warn!(
                        error = %error,
                        "terminal pty reader stopped after read error during resize barrier"
                    );
                    eof_or_error = true;
                }
            }
        }

        reader_paused_epoch.store(0, Ordering::Release);
        while let Some(chunk) = post_barrier.pop_front() {
            if output.send(ReaderEvent::Bytes(chunk)).is_err() || !notify() {
                return Err(());
            }
        }
        if eof_or_error {
            return Ok(ReaderCommandStatus::Eof);
        }
        return Ok(ReaderCommandStatus::Resumed);
    }
}
