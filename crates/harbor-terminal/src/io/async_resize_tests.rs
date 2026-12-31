//! Deterministic consumer-side tests. The reader protocol itself is tested in io::tests.
use super::*;
use crate::Terminal;
#[test]
fn explicit_resize_request_progress_and_coalescing_are_distinct() {
    use crate::host::{ResizeOutcome, ResizeStatus};
    let f = Fixture::new();
    let first = TerminalSize { rows: 4, cols: 10 };
    let latest = TerminalSize { rows: 5, cols: 8 };
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.use_host_resize_scheduling();
        assert_eq!(terminal.resize_status(), ResizeStatus::Idle);
        assert_eq!(
            terminal.request_resize(first).unwrap(),
            ResizeOutcome::Pending(ResizeStatus::WaitingForReader { target: first })
        );
        assert_eq!(
            terminal.advance_resize().unwrap(),
            ResizeOutcome::Pending(ResizeStatus::WaitingForReader { target: first })
        );
        assert_eq!(
            terminal.request_resize(latest).unwrap(),
            ResizeOutcome::Pending(ResizeStatus::WaitingForReader { target: latest })
        );
        assert_eq!(terminal.screen().cols(), 20);
    }
    let epoch = f.epoch();
    f.ack(epoch);
    let mut terminal = f.terminal.lock().unwrap();
    terminal.drain_pty();
    assert_eq!(
        terminal.resize_status(),
        ResizeStatus::ReadyToCommit { target: latest }
    );
    assert_eq!(
        terminal.advance_resize().unwrap(),
        ResizeOutcome::Committed(latest)
    );
    assert_eq!(
        terminal.request_resize(latest).unwrap(),
        ResizeOutcome::Unchanged
    );
    assert_eq!(terminal.resize_status(), ResizeStatus::Idle);
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
}

#[test]
fn explicit_resize_failure_cleanup_and_configuration_ownership_are_not_readiness() {
    use crate::host::{ResizeOutcome, ResizeStatus};
    let f = Fixture::new();
    let target = TerminalSize { rows: 4, cols: 8 };
    let mut terminal = f.terminal.lock().unwrap();
    terminal.use_host_resize_scheduling();
    terminal.io.session.pty.as_mut().unwrap().barrier_timeout = Duration::ZERO;
    let _ = terminal.request_resize(target).unwrap();
    terminal.drain_pty();
    assert_eq!(terminal.resize_status(), ResizeStatus::Failed { target });
    assert!(terminal.resize_status().needs_advance());
    assert!(terminal.advance_resize().is_err());
    assert_eq!(terminal.resize_status(), ResizeStatus::Idle);
    terminal.io.session.pty.as_mut().unwrap().barrier_timeout = RESIZE_BARRIER_TIMEOUT;
    let lease = terminal.begin_configuration_resize().unwrap();
    assert_eq!(terminal.resize_status(), ResizeStatus::ConfigurationOwned);
    assert_eq!(
        terminal.request_resize(target).unwrap(),
        ResizeOutcome::ConfigurationOwned
    );
    assert_eq!(
        terminal.advance_resize().unwrap(),
        ResizeOutcome::ConfigurationOwned
    );
    assert!(!terminal.resize_status().needs_advance());
    drop(lease);
}

#[test]
fn host_admission_keeps_acked_work_deferred_and_stream_ordered_through_all_drains() {
    let f = Fixture::new();
    let target = TerminalSize { rows: 4, cols: 10 };
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.use_host_resize_scheduling();
        assert!(!terminal.try_resize_if_changed(target).unwrap());
        assert!(!terminal.resize_status().needs_advance());
    }
    let epoch = f.epoch();
    f.bytes(b"\x1b[3;20H\x1b[6n\x1b[");
    f.ack(epoch);
    {
        let mut terminal = f.terminal.lock().unwrap();
        assert!(terminal.drain_pty());
        terminal.frame_demand(Instant::now());
        terminal
            .handle_event(crate::input::TerminalEvent::Focus(
                crate::input::TerminalFocusEvent::Gained,
            ))
            .unwrap();
        assert!(terminal.resize_status().needs_advance());
        assert_eq!(
            (terminal.screen().rows(), terminal.screen().cols()),
            (3, 20)
        );
        assert!(terminal.flush_pty_writer_for_test());
        assert_eq!(*f.replies.lock().unwrap(), b"\x1b[3;20R");
        assert!(matches!(f.commands.try_recv(), Err(TryRecvError::Empty)));
        assert!(terminal.advance_resize().unwrap().committed());
        assert_eq!(
            (terminal.screen().rows(), terminal.screen().cols()),
            (4, 10)
        );
        assert!(!terminal.advance_resize().unwrap().committed());
    }
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
    f.bytes(b"4;10H\x1b[6n");
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.drain_pty();
        assert!(terminal.flush_pty_writer_for_test());
    }
    assert_eq!(*f.replies.lock().unwrap(), b"\x1b[3;20R\x1b[4;10R");
}

#[test]
fn host_admission_failure_and_cancellation_release_reader_and_allow_retry() {
    let f = Fixture::new();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.use_host_resize_scheduling();
        terminal
            .try_resize_if_changed(TerminalSize {
                rows: usize::MAX,
                cols: usize::MAX,
            })
            .unwrap();
    }
    let epoch = f.epoch();
    f.ack(epoch);
    {
        let mut terminal = f.terminal.lock().unwrap();
        assert!(!terminal.drain_pty(), "ACK only is not child text");
        assert!(terminal.resize_status().needs_advance());
        assert!(terminal.advance_resize().is_err());
        assert!(!terminal.resize_pending());
        assert_eq!(
            (terminal.screen().rows(), terminal.screen().cols()),
            (3, 20)
        );
    }
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 8 })
        .unwrap();
    let cancelled = f.epoch();
    f.terminal.lock().unwrap().cancel_resize();
    assert_eq!(
        f.commands.try_recv().unwrap(),
        ReaderCommand::Resume(cancelled)
    );
    f.ack(cancelled);
    f.terminal.lock().unwrap().drain_pty();
    assert!(!f.terminal.lock().unwrap().resize_status().needs_advance());
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
        .unwrap();
    let retried = f.epoch();
    assert_ne!(retried, cancelled);
    f.ack(retried);
    let mut terminal = f.terminal.lock().unwrap();
    terminal.drain_pty();
    assert!(terminal.advance_resize().unwrap().committed());
    assert_eq!(terminal.screen().cols(), 9);
    assert_eq!(
        f.commands.try_recv().unwrap(),
        ReaderCommand::Resume(retried)
    );
}

#[test]
fn host_admission_timeout_is_actionable_without_child_text_or_presentation() {
    let f = Fixture::new();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.use_host_resize_scheduling();
        terminal.io.session.pty.as_mut().unwrap().barrier_timeout = Duration::ZERO;
        terminal
            .try_resize_if_changed(TerminalSize { rows: 4, cols: 8 })
            .unwrap();
    }
    let epoch = f.epoch();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.frame_demand(Instant::now());
        assert!(
            terminal.resize_status().needs_advance(),
            "failed acquisition must receive a cleanup slot"
        );
        assert!(terminal.resize_deadline().is_none());
        assert!(terminal.advance_resize().is_err());
        assert!(!terminal.resize_pending());
        assert_eq!(terminal.screen().cols(), 20);
        terminal.io.session.pty.as_mut().unwrap().barrier_timeout = RESIZE_BARRIER_TIMEOUT;
    }
    assert!(
        f.commands
            .try_iter()
            .any(|command| command == ReaderCommand::Resume(epoch))
    );
    f.ack(epoch);
    f.terminal.lock().unwrap().drain_pty();
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
        .unwrap();
    let next = f.epoch();
    assert_ne!(next, epoch);
    f.ack(next);
    let mut terminal = f.terminal.lock().unwrap();
    assert!(!terminal.drain_pty());
    assert!(terminal.advance_resize().unwrap().committed());
    assert_eq!(terminal.screen().cols(), 9);
}

struct RecordingWriter(Arc<Mutex<Vec<u8>>>);
impl Write for RecordingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Fixture {
    terminal: Arc<Mutex<Terminal>>,
    events: mpsc::SyncSender<ReaderEvent>,
    commands: Receiver<ReaderCommand>,
    replies: Arc<Mutex<Vec<u8>>>,
    finish: Option<Sender<()>>,
}

impl Fixture {
    fn new() -> Self {
        let (events, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
        let (commands, command_rx) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        // Keep a real reader handle alive, but gate publication and ACK delivery
        // explicitly so no wall-clock sleep is needed for consumer-side assertions.
        let reader = std::thread::spawn(move || {
            let _ = finished.recv();
        });
        let replies = Arc::new(Mutex::new(Vec::new()));
        let mut terminal = Terminal::new_headless(3, 20);
        terminal.io =
            TerminalIo::with_session(TerminalSession::with_pty(TerminalPty::new_test_stub(
                Some(output),
                ReaderRecycle::default(),
                commands,
                RecordingWriter(Arc::clone(&replies)),
                Some(reader),
                Arc::new(AtomicBool::new(false)),
                Arc::new(Mutex::new(|| true)),
                1,
                Some(Arc::new(|_| Ok(()))),
                RESIZE_BARRIER_TIMEOUT,
            )));
        Self {
            terminal: Arc::new(Mutex::new(terminal)),
            events,
            commands: command_rx,
            replies,
            finish: Some(finish),
        }
    }

    fn epoch(&self) -> u64 {
        loop {
            match self
                .commands
                .try_recv()
                .expect("request must return before ACK")
            {
                ReaderCommand::Barrier(epoch) => return epoch,
                ReaderCommand::Resume(_) => {}
            }
        }
    }

    fn bytes(&self, bytes: &[u8]) {
        self.events
            .send(ReaderEvent::Bytes(bytes.to_vec().into()))
            .unwrap();
    }

    fn ack(&self, epoch: u64) {
        self.events.send(ReaderEvent::BarrierAck(epoch)).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.finish.take();
        self.terminal
            .lock()
            .unwrap()
            .io
            .session
            .pty
            .as_mut()
            .unwrap()
            .take_reader()
            .unwrap()
            .join()
            .unwrap();
    }
}

#[test]
fn gated_ack_keeps_terminal_accessible_merges_targets_and_dispatches_from_normal_drain() {
    let f = Fixture::new();
    let target = TerminalSize { rows: 4, cols: 10 };
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(target)
            .unwrap()
    );
    let epoch = f.epoch();
    // Ordinary access succeeds before ACK/timeout. Actual Runtime event
    // dispatch during group acquisition is covered by application native tests.
    {
        let terminal = f.terminal.try_lock().expect("no lock across ACK wait");
        assert_eq!(terminal.screen().cols(), 20);
    }
    for cols in [8, 12, 6, 10] {
        assert!(
            !f.terminal
                .lock()
                .unwrap()
                .try_resize_if_changed(TerminalSize { rows: 4, cols })
                .unwrap()
        );
    }
    assert!(
        matches!(f.commands.try_recv(), Err(TryRecvError::Empty)),
        "one acquisition, not one per target"
    );
    f.bytes(b"\x1b[2;20HX\x1b[6n\x1b[2;");
    f.ack(epoch);
    {
        let mut terminal = f.terminal.lock().unwrap();
        // An input/frame drain, not a resize-specific receive, sees the ACK first.
        terminal.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        assert_eq!(terminal.screen().cols(), 20);
        assert!(terminal.io.resize_barrier_ready().unwrap());
        assert!(terminal.flush_pty_writer_for_test());
        assert_eq!(*f.replies.lock().unwrap(), b"\x1b[2;20R");
        assert!(
            !terminal.drain_pty(),
            "ACK-only completion must not be classified as child output/unread text"
        );
        assert_eq!(
            (terminal.screen().rows(), terminal.screen().cols()),
            (4, 10)
        );
    }
    f.bytes(b"3HA\x1b[6n");
    f.terminal.lock().unwrap().drain_pty();
    let terminal = f.terminal.lock().unwrap();
    assert_eq!(terminal.row_text(1).chars().nth(2), Some('A'));
    assert!(terminal.flush_pty_writer_for_test());
    assert_eq!(*f.replies.lock().unwrap(), b"\x1b[2;20R\x1b[2;4R");
}

#[test]
fn budgeted_drain_does_not_commit_before_all_old_bytes_or_lose_ack_only_progress() {
    let f = Fixture::new();
    let target = TerminalSize { rows: 3, cols: 8 };
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(target)
            .unwrap()
    );
    let epoch = f.epoch();
    for _ in 0..PTY_DRAIN_EVENT_BUDGET + 1 {
        f.bytes(b"a");
    }
    f.ack(epoch);
    let mut terminal = f.terminal.lock().unwrap();
    terminal.drain_pty();
    assert_eq!(terminal.screen().cols(), 20);
    terminal.drain_pty();
    assert_eq!(terminal.screen().cols(), 8);
    let text = terminal
        .screen()
        .selected_text(crate::snapshot::SelectionBounds {
            start_row: terminal.screen().history_start(),
            start_col: 0,
            end_row: terminal.screen().history_start()
                + (terminal.screen().scroll_count() + terminal.screen().rows()) as u64
                - 1,
            end_col: terminal.screen().cols() - 1,
            mode: crate::model::SelectionMode::Linear,
        });
    assert_eq!(
        text.chars().filter(|ch| *ch == 'a').count(),
        PTY_DRAIN_EVENT_BUDGET + 1
    );
}

#[test]
fn timeout_releases_epoch_and_late_ack_cannot_complete_retry() {
    let f = Fixture::new();
    let target = TerminalSize { rows: 3, cols: 8 };
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(target)
            .unwrap()
    );
    let old = f.epoch();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal
            .io
            .session
            .advance_resize_barrier(Instant::now() + RESIZE_BARRIER_TIMEOUT);
        let error = terminal.finish_pending_resize().unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert_eq!(terminal.screen().cols(), 20);
    }
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(old));
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(target)
            .unwrap()
    );
    let new = f.epoch();
    assert_ne!(old, new);
    f.ack(old);
    f.terminal.lock().unwrap().drain_pty();
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 20);
    f.ack(new);
    f.terminal.lock().unwrap().drain_pty();
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 8);
}

#[test]
fn configuration_lease_blocks_ordinary_takeover_and_cancels_without_terminal_lock() {
    let f = Fixture::new();
    let lease = f
        .terminal
        .lock()
        .unwrap()
        .begin_configuration_resize()
        .unwrap();
    let epoch = f.epoch();
    assert!(!lease.is_ready().unwrap());
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
            .unwrap()
    );
    assert!(matches!(f.commands.try_recv(), Err(TryRecvError::Empty)));
    {
        let terminal = f.terminal.lock().unwrap();
        // Dropping the lease cannot attempt this already-held mutex.
        drop(lease);
        assert_eq!(terminal.screen().cols(), 20);
        assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
    }
    f.ack(epoch);
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
            .unwrap()
    );
    let next = f.epoch();
    f.ack(next);
    f.terminal.lock().unwrap().drain_pty();
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 9);
}

#[test]
fn configuration_ready_remains_uncommitted_until_group_preparation() {
    let f = Fixture::new();
    let lease = f
        .terminal
        .lock()
        .unwrap()
        .begin_configuration_resize()
        .unwrap();
    let epoch = f.epoch();
    f.bytes(b"BEFORE");
    f.ack(epoch);
    f.terminal.lock().unwrap().drain_pty();
    assert!(lease.is_ready().unwrap());
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 20);
    // Reject prepared resources rather than resize/accept a member independently.
    let transaction = &mut *f.terminal.lock().unwrap();
    drop(
        transaction
            .prepare_configuration_resize(TerminalSize { rows: 4, cols: 10 })
            .unwrap(),
    );
    assert_eq!(transaction.screen().cols(), 20);
    drop(lease);
    assert!(
        f.commands
            .try_iter()
            .any(|cmd| cmd == ReaderCommand::Resume(epoch))
    );
}

#[test]
fn returning_to_current_size_cancels_without_committing_late_ack() {
    let f = Fixture::new();
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
        .unwrap();
    let epoch = f.epoch();
    assert!(
        !f.terminal
            .lock()
            .unwrap()
            .try_resize_if_changed(TerminalSize { rows: 3, cols: 20 })
            .unwrap()
    );
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
    f.ack(epoch);
    f.bytes(b"retained");
    let mut terminal = f.terminal.lock().unwrap();
    terminal.drain_pty();
    assert!(!terminal.resize_pending());
    assert_eq!(terminal.screen().cols(), 20);
    assert_eq!(terminal.row_text(0).trim_end(), "retained");
}

#[test]
fn palette_only_preparation_does_not_cancel_pending_ordinary_geometry() {
    let f = Fixture::new();
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
        .unwrap();
    let epoch = f.epoch();
    {
        let mut terminal = f.terminal.lock().unwrap();
        let transaction = terminal
            .prepare_configuration_resize(TerminalSize { rows: 3, cols: 20 })
            .unwrap();
        transaction.commit(harbor_config::Palette::default(), None, 1.0);
        assert!(terminal.resize_pending());
    }
    assert!(matches!(f.commands.try_recv(), Err(TryRecvError::Empty)));
    f.ack(epoch);
    f.terminal.lock().unwrap().drain_pty();
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 9);
}

#[test]
fn configuration_preparation_cannot_take_an_ordinary_acknowledged_barrier() {
    let f = Fixture::new();
    f.terminal
        .lock()
        .unwrap()
        .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
        .unwrap();
    let epoch = f.epoch();
    f.ack(epoch);
    let mut terminal = f.terminal.lock().unwrap();
    terminal.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
    assert!(
        terminal
            .prepare_configuration_resize(TerminalSize { rows: 5, cols: 10 })
            .is_err()
    );
    assert!(!terminal.drain_pty());
    assert_eq!(terminal.screen().cols(), 9);
}

#[test]
fn configuration_timeout_stays_observable_after_ordinary_retry() {
    let f = Fixture::new();
    let lease = f
        .terminal
        .lock()
        .unwrap()
        .begin_configuration_resize()
        .unwrap();
    let old = f.epoch();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal
            .io
            .session
            .advance_resize_barrier(Instant::now() + RESIZE_BARRIER_TIMEOUT);
        assert!(
            lease
                .is_ready()
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
        assert!(
            !terminal
                .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
                .unwrap()
        );
    }
    assert!(lease.is_ready().is_err());
    let new = f.epoch();
    assert_ne!(new, old);
    drop(lease);
    f.ack(old);
    f.ack(new);
    f.terminal.lock().unwrap().drain_pty();
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 9);
}

#[test]
fn resize_deadline_and_ack_progress_do_not_depend_on_ordinary_presentation() {
    let f = Fixture::new();
    {
        let mut terminal = f.terminal.lock().unwrap();
        terminal.put_str("\x1b[?25l\x1b[?2026h");
        assert!(
            !terminal
                .try_resize_if_changed(TerminalSize { rows: 4, cols: 9 })
                .unwrap()
        );
        let demand = terminal.frame_demand(Instant::now());
        assert!(!demand.ordinary_present_eligible);
        assert!(!demand.redraw_now);
        assert!(
            demand.deadline.is_some(),
            "hidden cursor must not remove resize deadline"
        );
    }
    let epoch = f.epoch();
    f.ack(epoch);
    let mut terminal = f.terminal.lock().unwrap();
    let demand = terminal.frame_demand(Instant::now());
    assert!(!demand.ordinary_present_eligible);
    assert_eq!(terminal.screen().cols(), 9);
    assert!(!terminal.resize_pending());
}

#[test]
fn reader_disconnect_fails_configuration_and_releases_its_epoch() {
    let mut f = Fixture::new();
    let lease = f
        .terminal
        .lock()
        .unwrap()
        .begin_configuration_resize()
        .unwrap();
    let epoch = f.epoch();
    let (unused, _rx) = mpsc::sync_channel(1);
    drop(std::mem::replace(&mut f.events, unused));
    f.terminal.lock().unwrap().drain_pty();
    assert!(
        lease
            .is_ready()
            .unwrap_err()
            .to_string()
            .contains("reader stopped")
    );
    assert!(f.terminal.lock().unwrap().is_session_closed());
    assert_eq!(f.terminal.lock().unwrap().screen().cols(), 20);
    assert_eq!(f.commands.try_recv().unwrap(), ReaderCommand::Resume(epoch));
}

#[test]
fn full_output_channel_drains_and_acquires_barrier_without_reader_interrupt() {
    struct BurstReader {
        remaining: usize,
        full_tx: Sender<()>,
    }
    impl Read for BurstReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.remaining == 0 {
                return Ok(0);
            }
            self.remaining -= 1;
            if self.remaining == 0 {
                let _ = self.full_tx.send(());
            }
            buffer[0] = b'q';
            Ok(1)
        }
    }

    let total_chunks = PTY_QUEUE_CAPACITY + 1;
    let (full_tx, full_rx) = mpsc::channel();
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(false));
    let paused_epoch = Arc::new(AtomicU64::new(0));
    let thread_paused_epoch = Arc::clone(&paused_epoch);
    let reader = std::thread::spawn(move || {
        pump_reader_with_state(
            BurstReader {
                remaining: total_chunks,
                full_tx,
            },
            output_tx,
            command_rx,
            wake_pending,
            || true,
            || {},
            ReaderBuffers::pair().0,
            thread_paused_epoch,
            1024,
        );
    });

    // Wait until all 32 channel slots are full and the reader is blocked in output.send().
    full_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    // Test interrupt is a no-op simulating ERROR_NOT_FOUND when reader is blocked in output.send().
    let mut pty = TerminalPty::new_test_stub(
        Some(output),
        ReaderRecycle::default(),
        commands,
        std::io::sink(),
        Some(reader),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(|| true)),
        1,
        Some(Arc::new(|_| Ok(()))),
        RESIZE_BARRIER_TIMEOUT,
    );
    pty.reader_paused_epoch = paused_epoch;

    let mut terminal = Terminal::new_headless(4, 100);
    terminal.io = TerminalIo::with_session(TerminalSession::with_pty(pty));
    terminal.use_host_resize_scheduling();

    let target = TerminalSize { rows: 5, cols: 80 };
    assert!(matches!(
        terminal.request_resize(target).unwrap(),
        crate::host::ResizeOutcome::Pending(crate::host::ResizeStatus::WaitingForReader { .. })
    ));

    // Bounded drain rounds free the saturated channel so the reader receives Barrier and ACKs.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !matches!(
        terminal.resize_status(),
        crate::host::ResizeStatus::ReadyToCommit { .. }
    ) {
        assert!(Instant::now() < deadline, "barrier did not become ready");
        terminal.drain_pty();
        std::thread::yield_now();
    }

    assert!(terminal.advance_resize().unwrap().committed());
    assert_eq!(terminal.screen().cols(), 80);
    assert_eq!(terminal.screen().rows(), 5);
}

#[test]
fn lost_resume_wakeup_retries_interrupt_via_resize_deadline_until_unpaused() {
    use std::sync::atomic::AtomicUsize;

    let f = Fixture::new();
    let interrupts = Arc::new(AtomicUsize::new(0));
    let paused_epoch = {
        let mut terminal = f.terminal.lock().unwrap();
        let pty = terminal.io.session.pty.as_mut().unwrap();
        let interrupts_ref = Arc::clone(&interrupts);
        let paused_ref = Arc::clone(&pty.reader_paused_epoch);
        pty.test_interrupt = Some(Arc::new(move |_| {
            let count = interrupts_ref.fetch_add(1, Ordering::SeqCst) + 1;
            if count >= 2 {
                paused_ref.store(0, Ordering::Release);
            }
            Ok(())
        }));
        Arc::clone(&pty.reader_paused_epoch)
    };

    // Simulate a reader paused at epoch 7 whose first Resume interrupt missed ReadFile.
    paused_epoch.store(7, Ordering::Release);
    {
        let mut terminal = f.terminal.lock().unwrap();
        assert!(terminal.resize_deadline().is_some());
        terminal.drain_pty();
        assert_eq!(interrupts.load(Ordering::SeqCst), 1);
        assert!(terminal.resize_deadline().is_some());

        // Advance past BARRIER_INTERRUPT_RETRY to drive the second retry.
        terminal
            .io
            .session
            .advance_resize_barrier(Instant::now() + BARRIER_INTERRUPT_RETRY);
        assert_eq!(interrupts.load(Ordering::SeqCst), 2);
        assert_eq!(paused_epoch.load(Ordering::Acquire), 0);
        assert!(terminal.resize_deadline().is_none());
    }
}
