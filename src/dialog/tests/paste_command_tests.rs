//! Production clipboard-paste decision/write seam, without a native clipboard or dialog.
use super::super::*;
use std::sync::atomic::AtomicUsize;

use harbor_app::tab_manager::{PaneId, SessionId, TabId};

fn binding(n: u64) -> PaneBinding {
    PaneBinding {
        workspace: TabId(10),
        pane: PaneId(n + 20),
        session: SessionId(n + 30),
    }
}

/// Keep the synthetic reader live until the test releases it; EOF is retirement now.
struct HeldReader(std::sync::mpsc::Receiver<()>);
impl std::io::Read for HeldReader {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        let _ = self.0.recv();
        Ok(0)
    }
}

struct CaptureWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
    calls: Arc<AtomicUsize>,
    fail: bool,
}
impl std::io::Write for CaptureWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "test writer",
            ));
        }
        self.bytes.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn clipboard_paste_direct_bracketed_and_confirmation_use_existing_policy_once() {
    for (modes, text, expected, confirmation) in [
        (b"".as_slice(), "", b"".as_slice(), false),
        (
            b"".as_slice(),
            "plain\ttext",
            b"plain\ttext".as_slice(),
            false,
        ),
        (b"", "first\r\nsecond", b"".as_slice(), true),
        (
            b"\x1b[?2004h",
            "first\nsecond",
            b"\x1b[200~first\nsecond\x1b[201~".as_slice(),
            false,
        ),
    ] {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let writer = CaptureWriter {
            bytes: bytes.clone(),
            calls: calls.clone(),
            fail: false,
        };
        let (_reader_lifetime, reader) = std::sync::mpsc::channel();
        let mut terminal =
            Terminal::new_headless_with_io(4, 20, HeldReader(reader), writer, || true);
        terminal.process_output(modes);
        let terminal = Arc::new(Mutex::new(terminal));
        let target = PasteTarget::new(binding(1), &terminal);
        let disposition = prepare_paste(Some(&terminal), text).unwrap();

        assert_eq!(
            matches!(disposition, PasteDisposition::Confirm { .. }),
            confirmation
        );
        assert_eq!(&*bytes.lock().unwrap(), expected);
        assert_eq!(
            calls.load(Ordering::Relaxed),
            usize::from(!confirmation && !text.is_empty())
        );
        if let PasteDisposition::Confirm { raw_text } = disposition {
            assert_eq!(raw_text, text);
            // Confirmation uses the production completion path and current modes.
            terminal.lock().unwrap().process_output(b"\x1b[?2004h");
            assert_eq!(
                complete_paste_confirmation(
                    Some(&raw_text),
                    Some(&target),
                    Some((binding(1), &terminal))
                ),
                Ok(CommandCompletion::Applied)
            );
            assert_eq!(
                &*bytes.lock().unwrap(),
                b"\x1b[200~first\r\nsecond\x1b[201~"
            );
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
    }
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn clipboard_paste_propagates_actual_write_failure_and_missing_terminal() {
    assert!(
        prepare_paste(None, "plain")
            .unwrap_err()
            .contains("no active terminal")
    );
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let writer = CaptureWriter {
        bytes: bytes.clone(),
        calls: calls.clone(),
        fail: true,
    };
    let (_reader_lifetime, reader) = std::sync::mpsc::channel();
    let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        HeldReader(reader),
        writer,
        || true,
    )));
    assert_eq!(
        prepare_paste(Some(&terminal), "plain").unwrap_err(),
        "Failed: could not write clipboard paste"
    );
    assert!(bytes.lock().unwrap().is_empty());
    assert_eq!(
        complete_paste_confirmation(
            None,
            Some(&PasteTarget::new(binding(1), &terminal)),
            Some((binding(1), &terminal))
        ),
        Err("Cancelled: paste was not confirmed")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        complete_paste_confirmation(
            Some("plain"),
            Some(&PasteTarget::new(binding(1), &terminal)),
            Some((binding(1), &terminal))
        ),
        Err("Failed: could not write confirmed paste")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn confirmation_never_redirects_to_a_survivor_or_replacement_and_is_one_shot() {
    let gate = Arc::new(AtomicBool::new(false));
    let mut confirmations =
        ConfirmationCoordinator::new(gate.clone(), harbor_config::Osc52WritePolicy::Confirm);
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let (_reader_lifetime, reader) = std::sync::mpsc::channel();
    let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        HeldReader(reader),
        CaptureWriter {
            bytes: bytes.clone(),
            calls: calls.clone(),
            fail: false,
        },
        || true,
    )));
    let ui = harbor_app::workspace::WorkspaceUiController::new(
        Vec::new(),
        harbor_app::terminal_view::TerminalWidgetBridge::new(
            harbor_widget::scene::primitive::ExternalDrawId::new(1),
            terminal.clone(),
            gate.clone(),
        ),
        800.0,
    );
    let target = PasteTarget::new(binding(1), &terminal);
    for current in [None, Some((binding(2), &terminal))] {
        assert!(
            complete_paste_confirmation(Some("first\nsecond"), Some(&target), current).is_err()
        );
    }
    // Even a malformed same-binding replacement cannot substitute another engine.
    let replacement = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
    assert!(
        complete_paste_confirmation(
            Some("first\nsecond"),
            Some(&target),
            Some((binding(1), &replacement))
        )
        .is_err()
    );
    assert!(bytes.lock().unwrap().is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    let (focus, completion) = confirmations
        .paste_text(
            &ui,
            Some(&terminal),
            Some(binding(1)),
            "first\nsecond".into(),
            true,
        )
        .unwrap();
    assert!(focus.is_some());
    assert_eq!(completion, CommandCompletion::PendingConfirmation);
    assert_eq!(confirmations.paste_source(), Some(binding(1)));
    assert!(gate.load(Ordering::Acquire));
    assert!(ui.confirmation_is_open());
    // Cancellation revokes pending state, popup, and shared gate before any later confirmation.
    let generation = confirmations.paste_generation().unwrap();
    assert!(confirmations.cancel_paste(&ui));
    assert_eq!(confirmations.paste_source(), None);
    assert!(!gate.load(Ordering::Acquire));
    assert!(!ui.confirmation_is_open());
    assert!(matches!(
        confirmations.resolve_paste(generation, true, &ui, Some(&terminal), Some(binding(1))),
        PasteResolution::Ignored
    ));

    let target = PasteTarget::new(binding(1), &terminal);
    terminal.lock().unwrap().retire_session();
    assert!(
        complete_paste_confirmation(
            Some("first\nsecond"),
            Some(&target),
            Some((binding(1), &terminal))
        )
        .is_err()
    );
    assert!(prepare_paste(Some(&terminal), "plain").is_err());
    assert!(bytes.lock().unwrap().is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn in_window_paste_flow_gates_pty_displaces_search_revalidates_and_guards_shutdown() {
    use harbor_app::tab_manager::{TabManager, TerminalTabResources};
    use harbor_app::terminal_view::TerminalWidgetBridge;
    use harbor_app::workspace::WorkspaceUiController;
    use harbor_app_ui::workspace::tab_workspace;
    use harbor_widget::{
        input::event::{Key as WidgetKey, KeyboardEvent, Modifiers, UiEvent},
        renderer::Viewport,
        runtime::Runtime,
    };
    use std::time::Instant;

    let gate = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let (_reader_lifetime, reader) = std::sync::mpsc::channel();
    let mut tabs = TabManager::new();
    tabs.create_tab(|_, draw| {
        let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            8,
            40,
            HeldReader(reader),
            CaptureWriter {
                bytes: bytes.clone(),
                calls: calls.clone(),
                fail: false,
            },
            || true,
        )));
        let bridge = TerminalWidgetBridge::new(draw, terminal.clone(), gate.clone());
        Ok(TerminalTabResources::new(terminal, bridge, "paste-test"))
    })
    .unwrap();
    let ui = WorkspaceUiController::new(tabs.snapshots(), tabs.active_bridge().unwrap(), 900.0);
    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(900, 600, 1.0));
    runtime.set_root(tab_workspace(ui.clone(), false));
    runtime.update(Instant::now());

    // Open Search first with active query; multiline paste must displace and clean it up.
    ui.open_search(tabs.active_session_id().unwrap());
    runtime.request_focus(&ui.search_focus());
    runtime.update(Instant::now());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("needle".into())));
    runtime.update(Instant::now());
    assert!(ui.search_query().is_some());

    let binding = tabs.active_binding().unwrap();
    let terminal = tabs.active_terminal().unwrap();
    let mut confirmations =
        ConfirmationCoordinator::new(gate.clone(), harbor_config::Osc52WritePolicy::Confirm);
    let (focus, completion) = confirmations
        .paste_text(
            &ui,
            Some(&terminal),
            Some(binding),
            "line1\nline2".into(),
            true,
        )
        .unwrap();
    assert_eq!(completion, CommandCompletion::PendingConfirmation);
    assert!(ui.search_query().is_none(), "Search must be displaced");
    assert!(gate.load(Ordering::Acquire));

    let focus = focus.unwrap();
    runtime.request_focus(&focus);
    runtime.update(Instant::now());

    // Second paste while confirmation is active must be rejected without altering preview.
    assert_eq!(
        confirmations
            .paste_text(
                &ui,
                Some(&terminal),
                Some(binding),
                "other\ntext".into(),
                false,
            )
            .unwrap_err(),
        "Rejected: paste confirmation is active"
    );

    // PTY keyboard input is suppressed while gate is active.
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyDown {
        key: WidgetKey::Character('x'),
        modifiers: Modifiers::default(),
    }));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyUp {
        key: WidgetKey::Character('x'),
        modifiers: Modifiers::default(),
    }));
    runtime.update(Instant::now());
    assert!(bytes.lock().unwrap().is_empty());

    // Enable bracketed paste mode AFTER dialog opens; approval must observe approval-time modes.
    terminal.lock().unwrap().process_output(b"\x1b[?2004h");
    ui.drain_actions();

    // Pressing 'y' emits ConfirmConfirmation for current generation.
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyDown {
        key: WidgetKey::Character('y'),
        modifiers: Modifiers::default(),
    }));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyUp {
        key: WidgetKey::Character('y'),
        modifiers: Modifiers::default(),
    }));
    runtime.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    let harbor_app::command::CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source");
    };
    assert_eq!(
        actions[0].command,
        harbor_app::command::AppCommand::ConfirmConfirmation
    );
    assert_eq!(confirmations.paste_generation(), Some(generation));

    // Shutdown cancellation prevents PTY write and clears gate/popup.
    ui.close_active_confirmation();
    confirmations.cancel_for_shutdown();
    assert!(!gate.load(Ordering::Acquire));
    assert!(!ui.confirmation_is_open());
    assert!(bytes.lock().unwrap().is_empty());
    assert!(matches!(
        confirmations.resolve_paste(generation, true, &ui, Some(&terminal), Some(binding)),
        PasteResolution::Ignored
    ));

    // Reopen with bracketed paste off, then turn bracketed paste back on before confirming
    // to prove approval reads InputModes at confirmation time.
    terminal.lock().unwrap().process_output(b"\x1b[?2004l");
    let (focus2, _) = confirmations
        .paste_text(
            &ui,
            Some(&terminal),
            Some(binding),
            "line1\nline2".into(),
            true,
        )
        .unwrap();
    runtime.request_focus(&focus2.unwrap());
    runtime.update(Instant::now());
    terminal.lock().unwrap().process_output(b"\x1b[?2004h");
    let gen2 = confirmations.paste_generation().unwrap();
    match confirmations.resolve_paste(gen2, true, &ui, Some(&terminal), Some(binding)) {
        PasteResolution::Resolved { palette_completion } => {
            assert_eq!(palette_completion, Some(Ok(CommandCompletion::Applied)));
        }
        other => panic!("unexpected resolution: {other:?}"),
    }
    assert!(!gate.load(Ordering::Acquire));
    assert!(!ui.confirmation_is_open());
    assert_eq!(&*bytes.lock().unwrap(), b"\x1b[200~line1\nline2\x1b[201~");
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[cfg(windows)]
mod pty {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "pty: Windows ConPTY with a dedicated local cmd child"]
    fn pending_paste_rejects_actual_shell_exit_before_and_after_model_retirement() {
        let command = harbor_pty::ShellCommand {
            program: Some("cmd.exe".into()),
            args: vec!["/D".into(), "/Q".into()],
            ..Default::default()
        };
        let endpoints = harbor_pty::PtyEndpoints::spawn_shell(
            harbor_pty::TerminalSize { rows: 8, cols: 40 },
            &command,
        )
        .unwrap();
        let receipt = endpoints.shutdown_receipt();
        let (exited, exit) = std::sync::mpsc::channel();
        endpoints
            .observe_exit(move || {
                let _ = exited.send(());
            })
            .unwrap();
        let terminal = Terminal::new_headless(8, 40)
            .start_session_from_endpoints(endpoints, || true)
            .unwrap();
        #[allow(clippy::arc_with_non_send_sync)]
        let terminal = Arc::new(Mutex::new(terminal));
        let gate = Arc::new(AtomicBool::new(false));
        let mut confirmations =
            ConfirmationCoordinator::new(gate.clone(), harbor_config::Osc52WritePolicy::Confirm);
        let ui = harbor_app::workspace::WorkspaceUiController::new(
            Vec::new(),
            harbor_app::terminal_view::TerminalWidgetBridge::new(
                harbor_widget::scene::primitive::ExternalDrawId::new(1),
                terminal.clone(),
                gate.clone(),
            ),
            800.0,
        );
        let (_, completion) = confirmations
            .paste_text(
                &ui,
                Some(&terminal),
                Some(binding(1)),
                "must not be delivered\nline two".into(),
                true,
            )
            .unwrap();
        assert_eq!(completion, CommandCompletion::PendingConfirmation);
        assert!(ui.confirmation_is_open());
        assert!(gate.load(Ordering::Acquire));

        let target = PasteTarget::new(binding(1), &terminal);
        terminal.lock().unwrap().write_pty(b"exit\r").unwrap();
        exit.recv_timeout(Duration::from_secs(15)).unwrap();
        assert!(terminal.lock().unwrap().shell_process_exited());
        assert_eq!(
            complete_paste_confirmation(
                Some("must not be delivered\nline two"),
                Some(&target),
                Some((binding(1), &terminal))
            ),
            Err("Rejected: paste target retired")
        );
        terminal.lock().unwrap().retire_session();
        assert_eq!(
            complete_paste_confirmation(
                Some("must not be delivered\nline two"),
                Some(&target),
                Some((binding(1), &terminal))
            ),
            Err("Rejected: paste target retired")
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        while !receipt.is_complete() {
            assert!(
                Instant::now() < deadline,
                "source native teardown incomplete"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            confirmations.retire_paste_target(&ui),
            Some(Err("Rejected: paste target retired"))
        );
        assert_eq!(
            confirmations.retire_paste_target(&ui),
            None,
            "retirement completion is reported once"
        );
        assert!(!gate.load(Ordering::Acquire));
        assert!(!ui.confirmation_is_open());
        assert_eq!(confirmations.paste_source(), None);
        assert_eq!(
            confirmations
                .paste_text(
                    &ui,
                    Some(&terminal),
                    Some(binding(1)),
                    "must not be delivered\n".into(),
                    true,
                )
                .unwrap_err(),
            "Rejected: paste target retired"
        );
    }
}
