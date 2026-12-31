use super::*;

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

#[test]
fn snapped_reader_output_at_live_bottom_preserves_local_damage() {
    let mut io = TerminalIo::new_headless();
    let mut screen = Screen::new(3, 10);
    let mut pointer = PointerInteraction::new();
    screen.clear_dirty();
    io.process_reader_bytes(&mut screen, &mut pointer, b"x");
    assert_eq!(screen.view_offset(), 0);
    assert_eq!(
        screen.dirty_ranges(),
        vec![crate::snapshot::DirtyRange {
            row: 0,
            start_col: 0,
            end_col: 2,
        }]
    );
}

#[test]
fn snapped_reader_control_only_chunks_preserve_existing_damage() {
    let mut io = TerminalIo::new_headless();
    let mut screen = Screen::new(3, 10);
    let mut pointer = PointerInteraction::new();
    screen.clear_dirty();
    for bytes in [b"".as_slice(), b"\x1b[0m", b"\x1b[", b"0m"] {
        io.process_reader_bytes(&mut screen, &mut pointer, bytes);
        assert!(screen.dirty_ranges().is_empty(), "chunk={bytes:?}");
    }
    screen.mark_range_dirty(1, 2, 3);
    let pending = screen.dirty_ranges();
    io.process_reader_bytes(&mut screen, &mut pointer, b"\x1b[0m");
    assert_eq!(
        screen.dirty_ranges(),
        pending,
        "no-op snap must not clear pending damage"
    );
}

#[test]
fn snapped_reader_output_still_invalidates_a_real_viewport_snap() {
    let mut io = TerminalIo::new_headless();
    let mut screen = Screen::new(3, 10);
    let mut pointer = PointerInteraction::new();
    io.feed_pty_output(&mut screen, &mut pointer, b"a\r\nb\r\nc\r\nd");
    screen.scroll_up(1);
    assert_eq!(screen.view_offset(), 1);
    screen.clear_dirty();
    io.process_reader_bytes(&mut screen, &mut pointer, b"\x1b[0m");
    assert_eq!(screen.view_offset(), 0);
    assert_eq!(
        screen.dirty_ranges(),
        (0..3)
            .map(|row| crate::snapshot::DirtyRange {
                row,
                start_col: 0,
                end_col: 10,
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn snapped_reader_respects_review_suppression_and_alt_screen() {
    let mut io = TerminalIo::new_headless();
    let mut screen = Screen::new(3, 10);
    let mut pointer = PointerInteraction::new();
    io.feed_pty_output(&mut screen, &mut pointer, b"a\r\nb\r\nc\r\nd");
    screen.scroll_up(1);
    io.suppress_scroll_snap = true;
    io.process_reader_bytes(&mut screen, &mut pointer, b"\x1b[0m");
    assert_eq!(screen.view_offset(), 1);
    io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?1049h");
    assert!(screen.is_alt());
    assert!(!io.suppress_scroll_snap);
    screen.clear_dirty();
    io.process_reader_bytes(&mut screen, &mut pointer, b"x");
    assert_eq!(
        screen.dirty_ranges(),
        vec![crate::snapshot::DirtyRange {
            // The ASCII parser conservatively includes the adjacent cell for wide repair.
            row: 0,
            start_col: 0,
            end_col: 2,
        }]
    );
}

#[test]
fn bounded_drain_rewakes_and_preserves_order_through_synchronized_output_and_eof() {
    let (tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, _command_rx) = mpsc::channel();
    let (wake_tx, wake_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(true));
    let mut io = TerminalIo::with_session(TerminalSession::with_pty(TerminalPty::new_test_stub(
        Some(output),
        ReaderRecycle::default(),
        commands,
        std::io::sink(),
        None,
        Arc::clone(&wake_pending),
        Arc::new(Mutex::new(move || wake_tx.send(()).is_ok())),
        1,
        None,
        RESIZE_BARRIER_TIMEOUT,
    )));
    tx.send(ReaderEvent::Bytes(b"\x1b[?2026h".to_vec().into()))
        .unwrap();
    for _ in 1..PTY_DRAIN_EVENT_BUDGET {
        tx.send(ReaderEvent::Bytes(b"a".to_vec().into())).unwrap();
    }
    tx.send(ReaderEvent::Bytes(b"\x1b[?2026lb".to_vec().into()))
        .unwrap();
    drop(tx);

    let mut screen = Screen::new(2, 80);
    let mut pointer = PointerInteraction::default();
    assert!(io.drain(&mut screen, &mut pointer));
    assert!(!screen.ordinary_present_eligible());
    assert_eq!(
        screen.row_text(0).trim_end(),
        "a".repeat(PTY_DRAIN_EVENT_BUDGET - 1)
    );
    wake_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("continuation wake");
    assert!(wake_pending.load(Ordering::Acquire));
    assert!(!io.session.closed_observed);

    assert!(io.drain(&mut screen, &mut pointer));
    assert_eq!(
        screen.row_text(0).trim_end(),
        format!("{}b", "a".repeat(PTY_DRAIN_EVENT_BUDGET - 1))
    );
    assert!(screen.ordinary_present_eligible());
    assert!(io.session.closed_observed);
    assert!(!wake_pending.load(Ordering::Acquire));
    assert!(wake_rx.try_recv().is_err());
}

#[test]
fn exact_budget_empty_queue_rearms_for_later_producer_wake() {
    let (tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, _command_rx) = mpsc::channel();
    let (wake_tx, wake_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(true));
    let mut io = TerminalIo::with_session(TerminalSession::with_pty(TerminalPty::new_test_stub(
        Some(output),
        ReaderRecycle::default(),
        commands,
        std::io::sink(),
        None,
        Arc::clone(&wake_pending),
        Arc::new(Mutex::new(move || wake_tx.send(()).is_ok())),
        1,
        None,
        RESIZE_BARRIER_TIMEOUT,
    )));
    for _ in 0..PTY_DRAIN_EVENT_BUDGET {
        tx.send(ReaderEvent::Bytes(b"x".to_vec().into())).unwrap();
    }
    let mut screen = Screen::new(2, 80);
    let mut pointer = PointerInteraction::default();
    assert!(io.drain(&mut screen, &mut pointer));
    wake_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(!io.drain(&mut screen, &mut pointer));
    assert!(!wake_pending.load(Ordering::Acquire));
    assert!(wake_rx.try_recv().is_err());

    // The real producer sends before atomically arming its coalesced wake.
    tx.send(ReaderEvent::Bytes(b"y".to_vec().into())).unwrap();
    assert!(!wake_pending.swap(true, Ordering::AcqRel));
    let wake = &io.session.pty.as_ref().unwrap().wake;
    assert!((wake.lock().unwrap())());
    wake_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(io.drain(&mut screen, &mut pointer));
    assert_eq!(
        screen.row_text(0).trim_end(),
        format!("{}y", "x".repeat(PTY_DRAIN_EVENT_BUDGET))
    );
    assert!(!wake_pending.load(Ordering::Acquire));
}

#[test]
fn live_refilling_reader_progresses_on_continuation_wakes() {
    struct ChunkReader {
        count: usize,
        full: Sender<()>,
        finish: Receiver<()>,
    }
    impl Read for ChunkReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.count == PTY_QUEUE_CAPACITY * 2 {
                self.finish.recv().unwrap();
                return Ok(0);
            }
            self.count += 1;
            if self.count == PTY_QUEUE_CAPACITY + 1 {
                self.full.send(()).unwrap();
            }
            buffer[0] = b'z';
            Ok(1)
        }
    }
    let (full_tx, full_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let (wake_tx, wake_rx) = mpsc::channel();
    let mut io = TerminalIo::new(
        ChunkReader {
            count: 0,
            full: full_tx,
            finish: finish_rx,
        },
        std::io::sink(),
        None,
        move || wake_tx.send(()).is_ok(),
    );
    full_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut screen = Screen::new(2, 100);
    let mut pointer = PointerInteraction::default();
    while screen.row_text(0).trim_end().len() < PTY_QUEUE_CAPACITY * 2 {
        wake_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("reader or continuation wake");
        io.drain(&mut screen, &mut pointer);
    }
    assert_eq!(
        screen.row_text(0).trim_end(),
        "z".repeat(PTY_QUEUE_CAPACITY * 2)
    );
    finish_tx.send(()).unwrap();
    wake_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("EOF wake");
    let deadline = Instant::now() + Duration::from_secs(2);
    while !io.session.closed_observed {
        io.drain(&mut screen, &mut pointer);
        assert!(
            Instant::now() < deadline,
            "reader disconnect was not observed"
        );
        std::thread::yield_now();
    }
}

#[test]
fn osc52_resize_barrier_streams_refilling_queue_on_success_and_failure() {
    for interrupt_failure in [false, true] {
        const CHUNKS: usize = 201;
        let generated = Arc::new(AtomicUsize::new(0));
        let processed = Arc::new(AtomicUsize::new(0));
        let published = Arc::new(AtomicUsize::new(0));
        let high_water = Arc::new(AtomicUsize::new(0));
        let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
        let (commands, command_rx) = mpsc::channel();
        let (full_tx, full_rx) = mpsc::channel();
        let (all_queued_tx, all_queued_rx) = mpsc::channel();
        let producer_generated = Arc::clone(&generated);
        let producer_processed = Arc::clone(&processed);
        let producer_published = Arc::clone(&published);
        let producer_high_water = Arc::clone(&high_water);
        let reader = std::thread::spawn(move || {
            for index in 0..CHUNKS {
                let count = producer_generated.fetch_add(1, Ordering::SeqCst) + 1;
                producer_high_water.fetch_max(
                    count - producer_processed.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                let bytes = if index == CHUNKS - 1 {
                    b"\x1b]0;after\x07\x1b[2;20HX\x1b[6n".to_vec()
                } else {
                    let mut bytes = b"\x1b]52;c;".to_vec();
                    bytes.extend_from_slice(&b"YWFh".repeat(1022));
                    bytes.push(7);
                    assert_eq!(bytes.len(), 4096);
                    bytes
                };
                if count == PTY_QUEUE_CAPACITY + 1 {
                    full_tx.send(()).unwrap();
                }
                output_tx.send(ReaderEvent::Bytes(bytes.into())).unwrap();
                producer_published.fetch_add(1, Ordering::SeqCst);
            }
            let ReaderCommand::Barrier(epoch) = command_rx.recv().unwrap() else {
                panic!("missing barrier");
            };
            output_tx.send(ReaderEvent::BarrierAck(epoch - 1)).unwrap();
            output_tx.send(ReaderEvent::BarrierAck(epoch)).unwrap();
            all_queued_tx.send(()).unwrap();
            assert_eq!(command_rx.recv().unwrap(), ReaderCommand::Resume(epoch));
        });
        full_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let replies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut io =
            TerminalIo::with_session(TerminalSession::with_pty(TerminalPty::new_test_stub(
                Some(output),
                ReaderRecycle::default(),
                commands,
                RecordingWriter(Arc::clone(&replies)),
                Some(reader),
                Arc::new(AtomicBool::new(true)),
                Arc::new(Mutex::new(|| true)),
                7,
                Some(Arc::new(move |_| {
                    if interrupt_failure {
                        anyhow::bail!("injected interrupt failure");
                    }
                    Ok(())
                })),
                Duration::from_secs(5),
            )));
        let mut screen = Screen::new(3, 20);
        let mut pointer = PointerInteraction::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        let result = io.session.request_resize_barrier(false, Instant::now());
        loop {
            assert!(Instant::now() < deadline);
            match io.session.next_event() {
                Ok(Some(ReaderEvent::Bytes(bytes))) => {
                    assert_eq!(screen.cols(), 20, "callback must use pre-resize geometry");
                    io.process_reader_bytes(&mut screen, &mut pointer, &bytes);
                    assert!(
                        format!("{:?}", io.parser)
                            .matches("ClipboardWrite(")
                            .count()
                            <= 1
                    );
                    let count = processed.fetch_add(1, Ordering::SeqCst) + 1;
                    // Keep the queue full deterministically, including in the final try_recv loop.
                    let required = (count + PTY_QUEUE_CAPACITY).min(CHUNKS);
                    while published.load(Ordering::SeqCst) < required {
                        assert!(Instant::now() < deadline, "producer failed to refill");
                        std::thread::yield_now();
                    }
                    if count == CHUNKS {
                        all_queued_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                }
                Ok(Some(ReaderEvent::BarrierAck(epoch))) => {
                    io.session.acknowledge_resize_barrier(epoch)
                }
                Ok(None)
                    if processed.load(Ordering::SeqCst) == CHUNKS
                        && (interrupt_failure || io.session.resize_barrier_ready().unwrap()) =>
                {
                    break;
                }
                Err(_) if interrupt_failure => break,
                _ => std::thread::yield_now(),
            }
        }
        assert_eq!(processed.load(Ordering::SeqCst), CHUNKS);
        assert!(
            (PTY_QUEUE_CAPACITY + 1..=PTY_QUEUE_CAPACITY + 2)
                .contains(&high_water.load(Ordering::SeqCst))
        );
        let events = io.drain_output_events();
        assert_eq!(events.len(), 2);
        assert!(
            matches!(&events[0], crate::events::TerminalOutputEvent::ClipboardWrite(write) if write.as_str().len() == 3066)
        );
        assert_eq!(
            events[1],
            crate::events::TerminalOutputEvent::TitleChanged("after".into())
        );
        assert_eq!(screen.row_text(1).chars().nth(19), Some('X'));
        assert!(io.flush_writer_for_test());
        assert_eq!(*replies.lock().unwrap(), b"\x1b[2;20R");
        assert!(
            !io.session
                .pty
                .as_ref()
                .unwrap()
                .wake_pending
                .load(Ordering::Acquire)
        );
        if interrupt_failure {
            assert!(result.is_err());
        } else {
            result.unwrap();
            let barrier = io.session.take_resize_barrier().unwrap().unwrap();
            assert_eq!(barrier.epoch, 7);
            assert!(!io.session.pty.as_ref().unwrap().is_reader_finished());
            drop(barrier);
        }
        io.session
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
fn osc52_streaming_refill_retains_only_queue_plus_current_chunk() {
    struct FloodReader {
        generated: Arc<AtomicUsize>,
        processed: Arc<AtomicUsize>,
        high_water: Arc<AtomicUsize>,
        full: Sender<()>,
        fixture: Vec<u8>,
    }
    impl Read for FloodReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let index = self.generated.load(Ordering::SeqCst);
            if index == 200 {
                return Ok(0);
            }
            buffer[..self.fixture.len()].copy_from_slice(&self.fixture);
            let generated = self.generated.fetch_add(1, Ordering::SeqCst) + 1;
            let outstanding = generated - self.processed.load(Ordering::SeqCst);
            self.high_water.fetch_max(outstanding, Ordering::SeqCst);
            if generated == PTY_QUEUE_CAPACITY + 1 {
                self.full.send(()).unwrap();
            }
            Ok(self.fixture.len())
        }
    }
    let generated = Arc::new(AtomicUsize::new(0));
    let processed = Arc::new(AtomicUsize::new(0));
    let high_water = Arc::new(AtomicUsize::new(0));
    let (full_tx, full_rx) = mpsc::channel();
    let mut fixture = b"\x1b]52;c;".to_vec();
    fixture.extend_from_slice(&b"YWFh".repeat(1022));
    fixture.push(7);
    assert_eq!(fixture.len(), 4096);
    let mut io = TerminalIo::new(
        FloodReader {
            generated: Arc::clone(&generated),
            processed: Arc::clone(&processed),
            high_water: Arc::clone(&high_water),
            full: full_tx,
            fixture,
        },
        std::io::sink(),
        None,
        || true,
    );
    // Start with a full queue and a producer blocked while publishing one more chunk.
    full_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut screen = Screen::new(2, 20);
    let mut pointer = PointerInteraction::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match io.session.next_event() {
            Ok(Some(ReaderEvent::Bytes(bytes))) => {
                io.process_reader_bytes(&mut screen, &mut pointer, &bytes);
                processed.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Some(ReaderEvent::BarrierAck(_))) => unreachable!(),
            Ok(None) => {
                assert!(Instant::now() < deadline, "refilling reader did not finish");
                std::thread::yield_now();
            }
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => unreachable!(),
        }
    }
    assert_eq!(processed.load(Ordering::SeqCst), 200);
    // 32 queued chunks + one being parsed + one producer-local/read chunk.
    assert!(
        (PTY_QUEUE_CAPACITY + 1..=PTY_QUEUE_CAPACITY + 2)
            .contains(&high_water.load(Ordering::SeqCst))
    );
    let events = io.drain_output_events();
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], crate::events::TerminalOutputEvent::ClipboardWrite(write) if write.as_str().len() == 3066)
    );
    io.observe_reader_disconnect(&mut screen);
    assert!(io.is_session_closed());
    assert!(
        !io.session
            .pty
            .as_ref()
            .unwrap()
            .wake_pending
            .load(Ordering::Acquire)
    );
}

#[test]
fn osc52_finished_reader_is_closed_before_ui_observes_disconnect() {
    let mut io = TerminalIo::new(std::io::empty(), std::io::sink(), None, || true);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !io.session.pty.as_ref().unwrap().is_reader_finished() {
        assert!(Instant::now() < deadline, "EOF reader did not finish");
        std::thread::yield_now();
    }
    assert!(!io.session.closed_observed);
    assert!(io.is_session_closed());
    io.set_clipboard_delivery(crate::events::ClipboardDelivery::Latest);
    let mut screen = Screen::new(2, 20);
    let mut pointer = PointerInteraction::default();
    io.feed_pty_output(&mut screen, &mut pointer, b"\x1b]52;c;Zg==\x07");
    assert!(io.drain_output_events().is_empty());
    io.drain(&mut screen, &mut pointer);
    assert!(io.session.closed_observed);
}

#[test]
fn osc52_observed_eof_releases_pending_clipboard_but_preserves_other_events() {
    let mut io = TerminalIo::new(std::io::empty(), std::io::sink(), None, || true);
    // Joining the EOF reader makes disconnect observation deterministic, without sleeps.
    io.session
        .pty
        .as_mut()
        .unwrap()
        .take_reader()
        .unwrap()
        .join()
        .unwrap();
    let mut screen = Screen::new(2, 20);
    let mut pointer = PointerInteraction::default();
    assert!(!io.is_session_closed());
    io.feed_pty_output(
        &mut screen,
        &mut pointer,
        b"\x1b]0;before\x07\x1b]52;c;Zg==\x07\x1b]0;after\x07",
    );
    io.drain(&mut screen, &mut pointer);
    assert!(io.is_session_closed());
    assert_eq!(
        io.drain_output_events(),
        vec![
            crate::events::TerminalOutputEvent::TitleChanged("before".into()),
            crate::events::TerminalOutputEvent::TitleChanged("after".into()),
        ]
    );
    // A stale delivery reconfiguration cannot resurrect clipboard work on this session.
    io.set_clipboard_delivery(crate::events::ClipboardDelivery::Latest);
    io.feed_pty_output(
        &mut screen,
        &mut pointer,
        b"\x1b]52;c;Zw==\x07\x1b]0;stale\x07",
    );
    assert_eq!(
        io.drain_output_events(),
        vec![crate::events::TerminalOutputEvent::TitleChanged(
            "stale".into()
        )]
    );
    io.drain(&mut screen, &mut pointer);
    assert!(io.is_session_closed());
}

use std::sync::atomic::AtomicUsize;

struct ParkedReader {
    started: Option<Sender<()>>,
    dropped: Sender<()>,
}

impl Read for ParkedReader {
    fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
        if let Some(started) = self.started.take() {
            started.send(()).unwrap();
        }
        std::thread::park();
        Ok(0)
    }
}

impl Drop for ParkedReader {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

struct TrackedWriter(Arc<AtomicUsize>);

impl Write for TrackedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for TrackedWriter {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn hidden_engine_retains_session_endpoints_until_close() {
    let (started_tx, started_rx) = mpsc::channel();
    let (dropped_tx, dropped_rx) = mpsc::channel();
    let writer_drops = Arc::new(AtomicUsize::new(0));
    let hidden = crate::Terminal::new_headless_with_io(
        2,
        8,
        ParkedReader {
            started: Some(started_tx),
            dropped: dropped_tx,
        },
        TrackedWriter(Arc::clone(&writer_drops)),
        || true,
    );
    started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    let mut tabs = vec![hidden, crate::Terminal::new_headless(2, 8)];

    // A different active tab must not close the hidden session.
    tabs[1].put_bytes(b"active");
    assert_eq!(writer_drops.load(Ordering::SeqCst), 0);
    assert!(dropped_rx.recv_timeout(Duration::from_millis(20)).is_err());
    tabs[0].write_pty(b"still alive").unwrap();

    // Close only that tab. The session owns both endpoint lifetimes; its
    // parked reader is unparked and its writer queue closes so both exit.
    tabs.remove(0);
    let drop_deadline = Instant::now() + Duration::from_secs(1);
    while writer_drops.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < drop_deadline,
            "writer endpoint was not dropped on session teardown"
        );
        std::thread::yield_now();
    }
    assert_eq!(writer_drops.load(Ordering::SeqCst), 1);
    dropped_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(tabs[0].row_text(0), "active  ");
}

#[test]
fn reader_spawn_failure_releases_unstarted_endpoints() {
    let (started_tx, _started_rx) = mpsc::channel();
    let (dropped_tx, dropped_rx) = mpsc::channel();
    let writer_drops = Arc::new(AtomicUsize::new(0));
    // SAFETY: this injected failure drops the pump without starting it.
    let result = unsafe {
        TerminalPty::try_new_with_spawn(
            ParkedReader {
                started: Some(started_tx),
                dropped: dropped_tx,
            },
            TrackedWriter(Arc::clone(&writer_drops)),
            None,
            || true,
            |pump| {
                drop(pump);
                Err(std::io::Error::other("injected reader spawn failure"))
            },
        )
    };

    assert!(result.is_err());
    dropped_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(writer_drops.load(Ordering::SeqCst), 1);
}

#[test]
fn empty_reader_chunk_drains_pending_replies_without_snapping_review() {
    let (tx, output) = mpsc::sync_channel(2);
    let (commands, _command_rx) = mpsc::channel();
    let replies = Arc::new(Mutex::new(Vec::new()));
    let mut io = TerminalIo::with_session(TerminalSession::with_pty(TerminalPty::new_test_stub(
        Some(output),
        ReaderRecycle::default(),
        commands,
        RecordingWriter(Arc::clone(&replies)),
        None,
        Arc::new(AtomicBool::new(true)),
        Arc::new(Mutex::new(|| true)),
        1,
        None,
        RESIZE_BARRIER_TIMEOUT,
    )));
    let mut screen = Screen::new(2, 8);
    let mut pointer = PointerInteraction::new();
    io.feed_pty_output(&mut screen, &mut pointer, b"one\r\ntwo\r\nthree\r\nfour");
    io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[1;2H\x1b[6n");
    screen.scroll_up(2);
    let review_offset = screen.view_offset();
    assert!(review_offset > 0);
    io.feed_pty_output_snapped(&mut screen, &mut pointer, b"");
    assert_eq!(screen.view_offset(), review_offset);
    assert!(io.flush_writer_for_test());
    assert!(replies.lock().unwrap().is_empty());

    tx.send(ReaderEvent::Bytes(Vec::new().into())).unwrap();
    assert!(io.drain(&mut screen, &mut pointer));
    assert_eq!(screen.view_offset(), review_offset);
    assert!(io.flush_writer_for_test());
    assert_eq!(*replies.lock().unwrap(), b"\x1b[1;2R");
    assert!(!io.drain(&mut screen, &mut pointer));
    assert!(io.flush_writer_for_test());
    assert_eq!(*replies.lock().unwrap(), b"\x1b[1;2R");

    // A query split across chunks and an alt-screen exit retain reply order.
    tx.send(ReaderEvent::Bytes(
        b"\x1b[?47h\x1b[2;3H\x1b[6".to_vec().into(),
    ))
    .unwrap();
    assert!(io.drain(&mut screen, &mut pointer));
    assert!(screen.is_alt());
    assert!(io.flush_writer_for_test());
    assert_eq!(*replies.lock().unwrap(), b"\x1b[1;2R");
    tx.send(ReaderEvent::Bytes(b"n\x1b[?47l\x1b[6n".to_vec().into()))
        .unwrap();
    assert!(io.drain(&mut screen, &mut pointer));
    assert!(!screen.is_alt());
    assert!(io.flush_writer_for_test());
    assert_eq!(*replies.lock().unwrap(), b"\x1b[1;2R\x1b[2;3R\x1b[1;2R");
    assert!(!io.drain(&mut screen, &mut pointer));
}

#[test]
fn selection_is_reconciled_before_a_mid_chunk_alt_swap_and_releases_capture() {
    use crate::input::{TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase};
    use crate::render::RenderViewport;
    let mut io = TerminalIo::new_headless();
    let mut screen = Screen::new(2, 10);
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
    io.feed_pty_output(&mut screen, &mut pointer, b"abcdef");
    let event =
        |x, phase| TerminalPointerEvent::new((x, 1.0), phase, TerminalPointerButton::Left, 7);
    let now = Instant::now();
    pointer.handle_pointer(&mut screen, event(21.0, TerminalPointerPhase::Down), now);
    pointer.handle_pointer(&mut screen, event(41.0, TerminalPointerPhase::Move), now);

    io.feed_pty_output(
        &mut screen,
        &mut pointer,
        b"\x1b[1;1H\x1b[4hX\x1b[4l\x1b[?47hALT",
    );
    assert!(screen.is_alt());
    assert!(screen.row_text(0).starts_with("ALT"));
    let released = pointer.handle_pointer(&mut screen, event(41.0, TerminalPointerPhase::Up), now);
    assert_eq!(released.release_pointer, Some(7));
    io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47l");
    assert_eq!(
        pointer.bounds(),
        Some(crate::snapshot::SelectionBounds {
            start_row: 0,
            start_col: 3,
            end_row: 0,
            end_col: 5,
            mode: crate::model::SelectionMode::Linear,
        })
    );
}

#[test]
fn alternate_selection_restores_for_47_and_clears_for_1047_and_1049() {
    use crate::input::{TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase};
    use crate::render::RenderViewport;
    for clear_entry in [b"\x1b[?1047h".as_slice(), b"\x1b[?1049h".as_slice()] {
        let mut io = TerminalIo::new_headless();
        let mut screen = Screen::new(2, 20);
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
        let event = |x, phase, id| {
            TerminalPointerEvent::new((x, 1.0), phase, TerminalPointerButton::Left, id)
        };
        let now = Instant::now();
        io.feed_pty_output(&mut screen, &mut pointer, b"primary content");
        pointer.handle_pointer(&mut screen, event(11.0, TerminalPointerPhase::Down, 1), now);
        pointer.handle_pointer(&mut screen, event(41.0, TerminalPointerPhase::Move, 1), now);
        pointer.handle_pointer(&mut screen, event(41.0, TerminalPointerPhase::Up, 1), now);
        let primary = pointer.bounds();
        assert!(primary.is_some());

        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47halt content");
        pointer.handle_pointer(&mut screen, event(1.0, TerminalPointerPhase::Down, 2), now);
        pointer.handle_pointer(&mut screen, event(61.0, TerminalPointerPhase::Move, 2), now);
        let alternate = pointer.bounds();
        assert!(alternate.is_some());
        assert_ne!(alternate, primary);
        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47l");
        assert_eq!(pointer.bounds(), primary);
        let released =
            pointer.handle_pointer(&mut screen, event(61.0, TerminalPointerPhase::Up, 2), now);
        assert_eq!(released.release_pointer, Some(2));

        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47h");
        assert_eq!(pointer.bounds(), alternate);
        assert!(screen.row_text(0).starts_with("alt content"));
        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47l");
        io.feed_pty_output(&mut screen, &mut pointer, clear_entry);
        assert_eq!(pointer.bounds(), None);
        assert!(screen.row_text(0).trim().is_empty());
        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47l");
        assert_eq!(pointer.bounds(), primary);
        io.feed_pty_output(&mut screen, &mut pointer, b"\x1b[?47h");
        assert_eq!(pointer.bounds(), None);
        assert!(screen.row_text(0).trim().is_empty());
    }
}

#[test]
fn local_pointer_suppresses_snap_until_review_and_capture_end() {
    use crate::input::{
        TerminalEvent, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
    };
    use crate::render::RenderViewport;
    let mut terminal = crate::Terminal::new_headless(3, 12);
    terminal
        .pointer
        .set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
    for _ in 0..8 {
        terminal.put_bytes(b"line\r\n");
    }
    terminal.scroll_viewport_up(2);
    let review = terminal.screen().view_offset();
    assert!(review > 0);
    let event = |phase| {
        TerminalEvent::Pointer(TerminalPointerEvent::new(
            (1.0, 1.0),
            phase,
            TerminalPointerButton::Left,
            7,
        ))
    };
    let pressed = terminal
        .handle_event_with_outcome(event(TerminalPointerPhase::Down))
        .unwrap();
    assert_eq!(pressed.capture_pointer, Some(7));
    terminal.process_output(b"X");
    assert_eq!(terminal.screen().view_offset(), review);
    let released = terminal
        .handle_event_with_outcome(event(TerminalPointerPhase::Up))
        .unwrap();
    assert_eq!(released.release_pointer, Some(7));
    terminal.process_output(b"Y");
    assert_eq!(terminal.screen().view_offset(), review);

    terminal.scroll_viewport_to_bottom();
    terminal
        .handle_event(event(TerminalPointerPhase::Move))
        .unwrap();
    terminal.scroll_viewport_up(2);
    terminal.process_output(b"Z");
    assert_eq!(terminal.screen().view_offset(), 0);
}

fn assert_resize_output_matches_parser(chunks: &[&[u8]], sizes: &[usize]) {
    let mut terminal = crate::Terminal::new_headless(4, 20);
    let mut expected = crate::Terminal::new_headless(4, 20);
    for cols in sizes {
        terminal.resize(4, *cols);
        expected.resize(4, *cols);
    }
    for chunk in chunks {
        terminal
            .io
            .process_reader_bytes(&mut terminal.screen, &mut terminal.pointer, chunk);
    }
    expected.process_output(&chunks.concat());
    assert_eq!(terminal.snapshot(), expected.snapshot());
}

#[test]
fn resize_preserves_application_clear_and_following_output() {
    assert_resize_output_matches_parser(&[b"\x1b[2J\x1b[Hhello", b" world"], &[16]);
}

#[test]
fn resize_preserves_multiple_application_redraws() {
    assert_resize_output_matches_parser(
        &[b"\x1b[?25l\x1b[Hfirst\x1b[?25h\r\n\x1b[?25lsecond\x1b[?25h"],
        &[16, 12],
    );
}

#[test]
fn resize_output_is_independent_of_read_chunk_boundaries() {
    let bytes = b"\x1b[?25l\x1b[Hhello\x1b[?25hNORMAL";
    for chunk_size in 1..=bytes.len() {
        let chunks: Vec<_> = bytes.chunks(chunk_size).collect();
        assert_resize_output_matches_parser(&chunks, &[16, 12]);
    }
}

struct CompletedBeforePublishReader {
    state: u8,
}

impl Read for CompletedBeforePublishReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self.state {
            0 => {
                self.state = 1;
                buffer[..3].copy_from_slice(b"old");
                Ok(3)
            }
            1 => {
                self.state = 2;
                buffer[..3].copy_from_slice(b"new");
                Ok(3)
            }
            _ => Ok(0),
        }
    }
}

struct InterruptibleTestReader {
    state: u8,
    blocked: Sender<()>,
    interrupt: Receiver<()>,
}

impl Read for InterruptibleTestReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self.state {
            0 => {
                self.state = 1;
                self.blocked.send(()).unwrap();
                self.interrupt.recv().unwrap();
                Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
            }
            1 => {
                self.state = 2;
                buffer[..3].copy_from_slice(b"new");
                Ok(3)
            }
            _ => Ok(0),
        }
    }
}

fn spawn_test_pump<R: Read + Send + 'static>(
    reader: R,
) -> (Sender<ReaderCommand>, Receiver<ReaderEvent>, JoinHandle<()>) {
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(false));
    let thread = std::thread::spawn(move || {
        pump_reader(
            reader,
            output_tx,
            command_rx,
            wake_pending,
            || true,
            ReaderBuffers::pair().0,
        );
    });
    (commands, output, thread)
}

fn spawn_test_pump_with_after_read<R: Read + Send + 'static, F: FnMut() + Send + 'static>(
    reader: R,
    after_read: F,
) -> (Sender<ReaderCommand>, Receiver<ReaderEvent>, JoinHandle<()>) {
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(false));
    let thread = std::thread::spawn(move || {
        pump_reader_with_after_read(
            reader,
            output_tx,
            command_rx,
            wake_pending,
            || true,
            after_read,
            ReaderBuffers::pair().0,
        );
    });
    (commands, output, thread)
}

#[test]
fn completed_read_is_published_before_barrier_ack_and_resume() {
    let (completed_tx, completed_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let reader = CompletedBeforePublishReader { state: 0 };
    let mut first_read = true;
    let (commands, output, thread) = spawn_test_pump_with_after_read(reader, move || {
        if first_read {
            first_read = false;
            completed_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }
    });

    completed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    commands.send(ReaderCommand::Barrier(7)).unwrap();
    release_tx.send(()).unwrap();

    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"old"
    ));
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::BarrierAck(7)
    ));
    assert!(output.recv_timeout(Duration::from_millis(20)).is_err());

    commands.send(ReaderCommand::Resume(7)).unwrap();
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"new"
    ));
    drop(commands);
    thread.join().unwrap();
}

#[test]
fn interrupted_blocking_read_acknowledges_then_waits_for_resume() {
    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (interrupt_tx, interrupt_rx) = mpsc::channel();
    let reader = InterruptibleTestReader {
        state: 0,
        blocked: blocked_tx,
        interrupt: interrupt_rx,
    };
    let (commands, output, thread) = spawn_test_pump(reader);

    blocked_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    commands.send(ReaderCommand::Barrier(11)).unwrap();
    interrupt_tx.send(()).unwrap();

    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::BarrierAck(11)
    ));
    assert!(output.recv_timeout(Duration::from_millis(20)).is_err());

    commands.send(ReaderCommand::Resume(12)).unwrap();
    assert!(output.recv_timeout(Duration::from_millis(20)).is_err());

    commands.send(ReaderCommand::Resume(11)).unwrap();
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"new"
    ));
    drop(commands);
    thread.join().unwrap();
}

#[test]
fn interrupted_unpublished_reads_reuse_the_buffer_and_preserve_ack_order() {
    struct Interrupts {
        commands: Sender<ReaderCommand>,
        remaining: u64,
        pointer: Option<usize>,
        sent: bool,
    }
    impl Read for Interrupts {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            assert_eq!(buffer.len(), chunk::CHUNK_BYTES);
            let pointer = buffer.as_ptr() as usize;
            assert_eq!(*self.pointer.get_or_insert(pointer), pointer);
            if self.remaining > 0 {
                let epoch = 101 - self.remaining;
                self.remaining -= 1;
                self.commands.send(ReaderCommand::Barrier(epoch)).unwrap();
                self.commands.send(ReaderCommand::Resume(epoch)).unwrap();
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            if !self.sent {
                self.sent = true;
                buffer[0] = b'x';
                return Ok(1);
            }
            Ok(0)
        }
    }

    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(AtomicBool::new(false));
    let (buffers, recycle) = ReaderBuffers::pair();
    let recycle = std::cell::RefCell::new(recycle);
    let epochs = std::cell::RefCell::new(Vec::with_capacity(100));
    let bytes_seen = std::cell::Cell::new(0);
    pump_reader(
        Interrupts {
            commands,
            remaining: 100,
            pointer: None,
            sent: false,
        },
        output_tx,
        command_rx,
        pending.clone(),
        || {
            let mut recycle = recycle.borrow_mut();
            while let Ok(event) = output.try_recv() {
                match event {
                    ReaderEvent::BarrierAck(epoch) => epochs.borrow_mut().push(epoch),
                    ReaderEvent::Bytes(bytes) => {
                        assert_eq!(&*bytes, b"x");
                        bytes_seen.set(bytes_seen.get() + 1);
                        recycle.recycle(bytes);
                    }
                }
            }
            recycle.flush();
            pending.store(false, Ordering::Release);
            true
        },
        buffers,
    );
    assert_eq!(*epochs.borrow(), (1..=100).collect::<Vec<_>>());
    assert_eq!(bytes_seen.get(), 1);
}

#[test]
fn real_drain_recycles_after_protocol_replies_without_losing_queries() {
    use std::sync::atomic::AtomicUsize;
    const CHUNKS: usize = 2048;
    struct Queries {
        remaining: usize,
        calls: Arc<AtomicUsize>,
    }
    impl Read for Queries {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            assert_eq!(buffer.len(), chunk::CHUNK_BYTES);
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.remaining == 0 {
                return Ok(0);
            }
            self.remaining -= 1;
            buffer[..4].copy_from_slice(b"\x1b[6n");
            Ok(4)
        }
    }
    struct Replies(Arc<AtomicUsize>);
    impl Write for Replies {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert_eq!(bytes, b"\x1b[1;1R");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let reads = Arc::new(AtomicUsize::new(0));
    let replies = Arc::new(AtomicUsize::new(0));
    let mut io = TerminalIo::new(
        Queries {
            remaining: CHUNKS,
            calls: reads.clone(),
        },
        Replies(replies.clone()),
        None,
        || true,
    );
    let mut screen = Screen::new(3, 80);
    let mut pointer = PointerInteraction::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let consumed = io.drain(&mut screen, &mut pointer);
        if !consumed && io.is_session_closed() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reader/drain must keep making progress"
        );
        if !consumed {
            std::thread::yield_now();
        }
    }
    io.session
        .pty
        .as_mut()
        .unwrap()
        .take_reader()
        .unwrap()
        .join()
        .unwrap();
    assert!(io.flush_writer_for_test());
    assert_eq!(replies.load(Ordering::SeqCst), CHUNKS);
    assert_eq!(reads.load(Ordering::SeqCst), CHUNKS + 1);
}

#[test]
fn idle_interrupted_read_retries_instead_of_stopping_reader() {
    struct SpuriousEintrReader(u8);
    impl Read for SpuriousEintrReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.0 {
                0 => {
                    self.0 = 1;
                    Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
                }
                1 => {
                    self.0 = 2;
                    buffer[..2].copy_from_slice(b"ok");
                    Ok(2)
                }
                _ => Ok(0),
            }
        }
    }

    let (commands, output, thread) = spawn_test_pump(SpuriousEintrReader(0));
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"ok"
    ));
    drop(commands);
    thread.join().unwrap();
}

fn scrolled_terminal_with_writer(mode_seq: &[u8]) -> (crate::Terminal, Arc<Mutex<Vec<u8>>>) {
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut terminal = crate::Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        RecordingWriter(Arc::clone(&written)),
        || true,
    );
    terminal.put_bytes(mode_seq);
    for i in 0..12 {
        terminal.put_str(&format!("line-{i}\r\n"));
    }
    terminal.command_scroll_up(5);
    terminal.set_suppress_scroll_snap(true);
    assert_eq!(terminal.screen().view_offset(), 5);
    (terminal, written)
}

#[test]
fn win32_input_mode_modifier_and_key_up_forward_bytes_without_snapping_scrollback() {
    use crate::input::{TerminalKey, TerminalKeyboardEvent, TerminalModifiers};

    let (mut terminal, written) = scrolled_terminal_with_writer(b"\x1b[?9001h");
    let mods = TerminalModifiers::default();

    for event in [
        TerminalKeyboardEvent::key_down(TerminalKey::ControlLeft, mods),
        TerminalKeyboardEvent::key_down(TerminalKey::AltLeft, mods),
        TerminalKeyboardEvent::key_down(TerminalKey::ShiftLeft, mods),
        TerminalKeyboardEvent::key_down(TerminalKey::SuperLeft, mods),
        TerminalKeyboardEvent::key_down(TerminalKey::CapsLock, mods),
        TerminalKeyboardEvent::key_up(TerminalKey::ControlLeft, mods),
        TerminalKeyboardEvent::key_up(TerminalKey::Character('c'), mods),
    ] {
        written.lock().unwrap().clear();
        terminal
            .handle_event(TerminalEvent::Keyboard(event))
            .unwrap();
        assert!(terminal.flush_pty_writer_for_test());
        assert!(
            !written.lock().unwrap().is_empty(),
            "expected win32-input-mode bytes to be forwarded"
        );
        assert_eq!(terminal.screen().view_offset(), 5);
    }

    // Subsequent output must still honor suppress_scroll_snap.
    terminal.process_output(b"new-output\r\n");
    assert!(terminal.screen().view_offset() > 0);

    // Non-modifier KeyDown resumes the live viewport and clears suppress_scroll_snap.
    written.lock().unwrap().clear();
    terminal
        .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
            TerminalKey::Character('a'),
            mods,
        )))
        .unwrap();
    assert!(terminal.flush_pty_writer_for_test());
    assert!(!written.lock().unwrap().is_empty());
    assert_eq!(terminal.screen().view_offset(), 0);
    terminal.process_output(b"after-input\r\n");
    assert_eq!(terminal.screen().view_offset(), 0);
}

#[test]
fn kitty_keyboard_modifier_and_key_up_preserve_scrollback_while_input_and_ime_snap() {
    use crate::input::{TerminalKey, TerminalKeyboardEvent, TerminalModifiers};

    // Flags 2 (report event types) | 8 (report all keys as escape codes) = 10.
    let (mut terminal, written) = scrolled_terminal_with_writer(b"\x1b[>10u");
    let mods = TerminalModifiers::default();

    for event in [
        TerminalKeyboardEvent::key_down(TerminalKey::ControlLeft, mods),
        TerminalKeyboardEvent::key_down(TerminalKey::AltLeft, mods),
        TerminalKeyboardEvent::key_up(TerminalKey::Character('a'), mods),
    ] {
        written.lock().unwrap().clear();
        terminal
            .handle_event(TerminalEvent::Keyboard(event))
            .unwrap();
        assert!(terminal.flush_pty_writer_for_test());
        assert!(
            !written.lock().unwrap().is_empty(),
            "expected kitty keyboard bytes to be forwarded"
        );
        assert_eq!(terminal.screen().view_offset(), 5);
    }

    // IME commit snaps back to live bottom and clears suppress_scroll_snap.
    written.lock().unwrap().clear();
    terminal
        .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(
            "hi".to_owned(),
        )))
        .unwrap();
    assert!(terminal.flush_pty_writer_for_test());
    assert_eq!(written.lock().unwrap().as_slice(), b"hi");
    assert_eq!(terminal.screen().view_offset(), 0);
    terminal.process_output(b"after-ime\r\n");
    assert_eq!(terminal.screen().view_offset(), 0);
}

#[test]
fn write_pty_is_non_blocking_under_backpressure_coalesces_or_drops_mouse_move_and_drops_cleanly() {
    use crate::input::{TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase};
    use crate::io::writer::PTY_WRITE_QUEUE_MAX_BYTES;
    use crate::render::RenderViewport;

    struct BlockingWriter {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
        bytes_written: Arc<AtomicUsize>,
    }
    impl Write for BlockingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(tx) = self.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let _ = self.release.lock().unwrap().recv();
            self.bytes_written.fetch_add(buf.len(), Ordering::SeqCst);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let bytes_written = Arc::new(AtomicUsize::new(0));
    let mut terminal = crate::Terminal::new_headless_with_io(
        10,
        20,
        std::io::empty(),
        BlockingWriter {
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
            bytes_written: Arc::clone(&bytes_written),
        },
        || true,
    );
    terminal
        .pointer
        .set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
    terminal.put_bytes(b"\x1b[?1003;1006h");

    // 1. First write enters BlockingWriter::write and blocks the writer thread.
    terminal.write_pty(b"head").unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    // 2. Subsequent writes do not block even while the writer thread is stalled.
    let started = Instant::now();
    for _ in 0..crate::io::writer::PTY_WRITE_QUEUE_MAX_ITEMS {
        terminal.write_pty(b"x").unwrap();
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "write_pty must not block on stalled writer"
    );
    let err = terminal.write_pty(b"overflow").unwrap_err();
    assert!(
        matches!(
            err.downcast_ref::<PtyWriteError>(),
            Some(PtyWriteError::Backpressure {
                queued_items,
                ..
            }) if *queued_items == crate::io::writer::PTY_WRITE_QUEUE_MAX_ITEMS
        ),
        "expected item-count backpressure error, got {err:?}"
    );

    // 3. VT MouseMove drops silently under backpressure; MouseDown returns Backpressure Err.
    let move_outcome = terminal
        .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (20.0, 20.0),
            TerminalPointerPhase::Move,
            TerminalPointerButton::None,
            1,
        )))
        .expect("mouse move must be dropped silently when queue is full");
    let _ = move_outcome;
    let down_err = terminal
        .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (20.0, 20.0),
            TerminalPointerPhase::Down,
            TerminalPointerButton::Left,
            1,
        )))
        .unwrap_err();
    assert!(matches!(
        down_err.downcast_ref::<PtyWriteError>(),
        Some(PtyWriteError::Backpressure { .. })
    ));

    // 4. Drop returns immediately without blocking on the stalled writer; unblocking lets it exit.
    let drop_started = Instant::now();
    drop(terminal);
    assert!(
        drop_started.elapsed() < Duration::from_secs(1),
        "dropping terminal with blocked writer must not stall"
    );
    drop(release_tx);

    // 5. Verify byte-budget limit (1 MiB) as well.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut byte_terminal = crate::Terminal::new_headless_with_io(
        10,
        20,
        std::io::empty(),
        BlockingWriter {
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
            bytes_written: Arc::new(AtomicUsize::new(0)),
        },
        || true,
    );
    byte_terminal.write_pty(b"head").unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let one_mib = vec![b'b'; PTY_WRITE_QUEUE_MAX_BYTES];
    byte_terminal.write_pty(&one_mib).unwrap();
    let byte_err = byte_terminal.write_pty(b"z").unwrap_err();
    assert!(matches!(
        byte_err.downcast_ref::<PtyWriteError>(),
        Some(PtyWriteError::Backpressure {
            queued_bytes,
            ..
        }) if *queued_bytes == PTY_WRITE_QUEUE_MAX_BYTES
    ));
    drop(byte_terminal);
    drop(release_tx);
}

#[test]
fn barrier_drains_post_barrier_bytes_into_bounded_buffer_and_publishes_after_resume() {
    use std::sync::atomic::AtomicU64;

    struct PausedOutputReader {
        step: u8,
        barrier_sent_rx: Receiver<()>,
        mid_emitted_tx: Sender<()>,
        after_tx: Receiver<()>,
    }
    impl Read for PausedOutputReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.step {
                0 => {
                    self.step = 1;
                    buffer[..3].copy_from_slice(b"pre");
                    Ok(3)
                }
                1 => {
                    self.step = 2;
                    let _ = self.barrier_sent_rx.recv();
                    Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
                }
                2 => {
                    self.step = 3;
                    buffer[..4].copy_from_slice(b"mid1");
                    Ok(4)
                }
                3 => {
                    self.step = 4;
                    let _ = self.mid_emitted_tx.send(());
                    buffer[..4].copy_from_slice(b"mid2");
                    Ok(4)
                }
                4 => {
                    self.step = 5;
                    let _ = self.after_tx.recv();
                    buffer[..4].copy_from_slice(b"post");
                    Ok(4)
                }
                _ => Ok(0),
            }
        }
    }

    let (barrier_sent_tx, barrier_sent_rx) = mpsc::channel();
    let (mid_emitted_tx, mid_emitted_rx) = mpsc::channel();
    let (after_tx, after_rx) = mpsc::channel();
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(false));
    let paused_epoch = Arc::new(AtomicU64::new(0));
    let thread_paused_epoch = Arc::clone(&paused_epoch);
    let thread = std::thread::spawn(move || {
        pump_reader_with_state(
            PausedOutputReader {
                step: 0,
                barrier_sent_rx,
                mid_emitted_tx,
                after_tx: after_rx,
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

    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"pre"
    ));
    commands.send(ReaderCommand::Barrier(5)).unwrap();
    barrier_sent_tx.send(()).unwrap();

    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::BarrierAck(5)
    ));
    // Wait until the reader has actively drained mid1/mid2 while paused at the barrier.
    mid_emitted_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(paused_epoch.load(Ordering::Acquire), 5);
    assert!(
        output.recv_timeout(Duration::from_millis(30)).is_err(),
        "post-barrier reads must not reach output before Resume"
    );

    commands.send(ReaderCommand::Resume(5)).unwrap();
    after_tx.send(()).unwrap();

    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"mid1"
    ));
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"mid2"
    ));
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"post"
    ));
    assert_eq!(paused_epoch.load(Ordering::Acquire), 0);
    drop(commands);
    thread.join().unwrap();
}

#[test]
fn barrier_resume_interrupts_idle_blocked_reader_without_output() {
    use std::sync::atomic::AtomicU64;

    struct IdleInterruptibleReader {
        reads: u8,
        blocked_tx: Sender<()>,
        interrupt_rx: Receiver<()>,
    }
    impl Read for IdleInterruptibleReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.reads {
                0 => {
                    self.reads = 1;
                    let _ = self.blocked_tx.send(());
                    let _ = self.interrupt_rx.recv();
                    Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
                }
                1 => {
                    self.reads = 2;
                    let _ = self.blocked_tx.send(());
                    let _ = self.interrupt_rx.recv();
                    Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
                }
                2 => {
                    self.reads = 3;
                    buffer[..5].copy_from_slice(b"after");
                    Ok(5)
                }
                _ => Ok(0),
            }
        }
    }

    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (interrupt_tx, interrupt_rx) = mpsc::channel();
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let paused_epoch = Arc::new(AtomicU64::new(0));
    let thread_paused_epoch = Arc::clone(&paused_epoch);
    let reader = std::thread::spawn(move || {
        pump_reader_with_state(
            IdleInterruptibleReader {
                reads: 0,
                blocked_tx,
                interrupt_rx,
            },
            output_tx,
            command_rx,
            Arc::new(AtomicBool::new(false)),
            || true,
            || {},
            ReaderBuffers::pair().0,
            thread_paused_epoch,
            1024,
        );
    });

    let interrupt_for_barrier = interrupt_tx.clone();
    let mut pty = TerminalPty::new_test_stub(
        Some(output),
        ReaderRecycle::default(),
        commands,
        std::io::sink(),
        Some(reader),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(|| true)),
        9,
        Some(Arc::new(move |_| {
            let _ = interrupt_for_barrier.send(());
            Ok(())
        })),
        RESIZE_BARRIER_TIMEOUT,
    );
    pty.reader_paused_epoch = Arc::clone(&paused_epoch);
    let mut io = TerminalIo::with_session(TerminalSession::with_pty(pty));
    let mut screen = Screen::new(4, 10);
    let mut pointer = PointerInteraction::new();

    blocked_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    io.request_resize_barrier(Instant::now()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !io.resize_barrier_ready().unwrap() {
        assert!(Instant::now() < deadline, "barrier did not become ready");
        io.drain(&mut screen, &mut pointer);
        std::thread::yield_now();
    }

    // Reader is now blocked in read() inside the barrier loop with zero output.
    blocked_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(paused_epoch.load(Ordering::Acquire), 9);

    // Taking & dropping the ResizeBarrier sends Resume(9) AND interrupts the idle read().
    let barrier = io.take_resize_barrier().unwrap().unwrap();
    drop(barrier);

    let after_deadline = Instant::now() + Duration::from_secs(2);
    while screen.row_text(0).trim_end() != "after" {
        assert!(
            Instant::now() < after_deadline,
            "reader did not resume and emit post-barrier output"
        );
        io.drain(&mut screen, &mut pointer);
        std::thread::yield_now();
    }
    assert_eq!(paused_epoch.load(Ordering::Acquire), 0);
}

#[test]
fn barrier_post_barrier_buffer_cap_applies_backpressure_without_losing_bytes() {
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    struct CappedReader {
        chunks: Vec<&'static [u8]>,
        index: usize,
        read_calls: Arc<AtomicUsize>,
        barrier_sent_rx: Receiver<()>,
    }
    impl Read for CappedReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.read_calls.fetch_add(1, Ordering::SeqCst);
            if self.index == 0 {
                let _ = self.barrier_sent_rx.recv();
                self.index = 1;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let Some(chunk) = self.chunks.get(self.index - 1) else {
                return Ok(0);
            };
            self.index += 1;
            buffer[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    let read_calls = Arc::new(AtomicUsize::new(0));
    let (barrier_sent_tx, barrier_sent_rx) = mpsc::channel();
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let thread_calls = Arc::clone(&read_calls);
    let thread = std::thread::spawn(move || {
        pump_reader_with_state(
            CappedReader {
                chunks: vec![b"abcd", b"efgh", b"ijkl"],
                index: 0,
                read_calls: thread_calls,
                barrier_sent_rx,
            },
            output_tx,
            command_rx,
            Arc::new(AtomicBool::new(false)),
            || true,
            || {},
            ReaderBuffers::pair().0,
            Arc::new(AtomicU64::new(0)),
            8,
        );
    });

    commands.send(ReaderCommand::Barrier(4)).unwrap();
    barrier_sent_tx.send(()).unwrap();
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::BarrierAck(4)
    ));

    //Wait for the reader to hit the 8-byte cap (1 interrupted read + 2 reads of 4 bytes = 3 calls).
    let deadline = Instant::now() + Duration::from_secs(1);
    while read_calls.load(Ordering::SeqCst) < 3 {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        read_calls.load(Ordering::SeqCst),
        3,
        "reader must stop reading once post-barrier buffer reaches cap"
    );

    commands.send(ReaderCommand::Resume(4)).unwrap();
    let mut collected = Vec::new();
    while let Ok(event) = output.recv_timeout(Duration::from_secs(1)) {
        if let ReaderEvent::Bytes(bytes) = event {
            collected.extend_from_slice(&bytes);
        }
    }
    assert_eq!(collected, b"abcdefghijkl");
    thread.join().unwrap();
}

#[test]
fn barrier_eof_while_paused_waits_for_resume_then_emits_buffered_bytes_and_closes() {
    use std::sync::atomic::AtomicU64;

    struct EofDuringBarrierReader {
        state: u8,
        barrier_sent_rx: Receiver<()>,
    }
    impl Read for EofDuringBarrierReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.state {
                0 => {
                    self.state = 1;
                    let _ = self.barrier_sent_rx.recv();
                    Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
                }
                1 => {
                    self.state = 2;
                    buffer[..4].copy_from_slice(b"tail");
                    Ok(4)
                }
                _ => Ok(0),
            }
        }
    }

    let (barrier_sent_tx, barrier_sent_rx) = mpsc::channel();
    let (output_tx, output) = mpsc::sync_channel(PTY_QUEUE_CAPACITY);
    let (commands, command_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        pump_reader_with_state(
            EofDuringBarrierReader {
                state: 0,
                barrier_sent_rx,
            },
            output_tx,
            command_rx,
            Arc::new(AtomicBool::new(false)),
            || true,
            || {},
            ReaderBuffers::pair().0,
            Arc::new(AtomicU64::new(0)),
            1024,
        );
    });

    commands.send(ReaderCommand::Barrier(3)).unwrap();
    barrier_sent_tx.send(()).unwrap();
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::BarrierAck(3)
    ));
    assert!(matches!(
        output.recv_timeout(Duration::from_millis(30)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    commands.send(ReaderCommand::Resume(3)).unwrap();
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)).unwrap(),
        ReaderEvent::Bytes(bytes) if &*bytes == b"tail"
    ));
    assert!(matches!(
        output.recv_timeout(Duration::from_secs(1)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    thread.join().unwrap();
}
