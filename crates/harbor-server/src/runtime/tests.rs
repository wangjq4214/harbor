use super::*;
use harbor_ipc::codec::read_message;
use harbor_ipc::endpoint::InstallMode;
use harbor_ipc::protocol::{ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome};

#[test]
fn sibling_frontend_resolves_beside_server_exe() {
    let server = Path::new(r"C:\Apps\Harbor\harbor-server.exe");
    assert_eq!(
        resolve_sibling_frontend_exe(server).as_deref(),
        Some(Path::new(r"C:\Apps\Harbor\harbor.exe"))
    );
}

#[test]
fn flush_drain_outcome_sends_host_effects_even_without_terminal_update() {
    let pipe = format!(r"\\.\pipe\harbor-server-flush-test-{}", std::process::id());
    let listener = PipeListener::bind(&pipe).expect("bind test pipe");
    let client_handle = thread::spawn(move || {
        let mut client = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("connect");
        let msg: ServerMessage = read_message(&mut client).expect("read host effect");
        msg
    });

    let server_stream = listener.accept().expect("accept");
    let (_reader, writer) = server_stream.try_split().expect("split");
    let (control_tx, _control_rx) = mpsc::channel();
    let mut state = ServerState {
        workspace: ServerWorkspace::new(
            None,
            harbor_config::SettingsLoad {
                settings: harbor_config::Settings::default(),
                diagnostics: Vec::new(),
            },
        ),
        updater: UpdateCoordinator::new(harbor_config::UpdateSettings::default(), None),
        attached: Some(AttachedClient {
            id: 1,
            client_pid: std::process::id(),
            writer,
            reader_thread: None,
            write_broken: false,
        }),
        client_window_focused: true,
        next_client_id: 2,
        control_tx,
        quitting: Arc::new(AtomicBool::new(false)),
        endpoint: PipeEndpoint {
            pipe_name: r"\\.\pipe\harbor-server-flush-test".to_owned(),
            mode: InstallMode::Dev,
            instance_key: Some("dev-test".to_owned()),
            instance_name: None,
            pipe_overridden: true,
        },
        #[cfg(windows)]
        tray_handle: None,
    };

    let sent = state.flush_drain_outcome(crate::workspace::DrainOutcome {
        terminal_update: None,
        image_messages: Vec::new(),
        host_effects: vec![HostEffectDto::SetWindowTitle("final-title".into())],
        tray_notifications: Vec::new(),
        topology_changed: false,
        more_pending: false,
    });
    assert!(sent);
    if let Some(client) = state.attached.take() {
        client.close();
    }
    let received = client_handle.join().expect("client join");
    assert_eq!(
        received,
        ServerMessage::HostEffect(HostEffectDto::SetWindowTitle("final-title".into()))
    );
}

#[test]
fn control_channel_serves_requests_without_displacing_attached_client() {
    use harbor_ipc::transport::client_handshake;

    let pipe = format!(r"\\.\pipe\harbor-server-ctl-test-{}", std::process::id());
    let handle = spawn_server_in_process(ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(PathBuf::from(r"C:\nonexistent-harbor-ctl-test.toml")),
        enable_tray: false,
    })
    .expect("spawn server");

    let mut gui = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("gui connect");
    let gui_hello = client_handshake(&mut gui, ConnectMode::Attach).expect("gui hello");
    assert_eq!(gui_hello.outcome, HandshakeOutcome::Accepted);
    let (mut gui_reader, mut gui_writer) = gui.try_split().expect("split gui");
    let initial: ServerMessage = read_message(&mut gui_reader).expect("initial snapshot");
    assert!(matches!(initial, ServerMessage::WorkspaceSnapshot { .. }));
    // Drain GUI pipe continuously so PTY output never backpressures the server event loop.
    let (focus_tx, focus_rx) = mpsc::channel();
    let (topo_tx, topo_rx) = mpsc::channel();
    let gui_drain = thread::spawn(move || {
        while let Ok(msg) = read_message::<_, ServerMessage>(&mut gui_reader) {
            match msg {
                ServerMessage::FocusWindow => {
                    let _ = focus_tx.send(());
                }
                ServerMessage::WorkspaceTopologyChanged(topo) => {
                    let _ = topo_tx.send(topo);
                }
                _ => {}
            }
        }
    });

    // Run a one-shot ctl ls while GUI stays attached.
    let mut ctl = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("ctl connect");
    let ctl_hello = client_handshake(&mut ctl, ConnectMode::Control).expect("ctl hello");
    assert_eq!(ctl_hello.outcome, HandshakeOutcome::Accepted);
    write_message(&mut ctl, &ControlRequest::Ls).expect("write ctl ls");
    let resp: ControlResponse = read_message(&mut ctl).expect("read ctl ls");
    let ControlResponse::Ls(payload) = resp else {
        panic!("expected ControlResponse::Ls, got {resp:?}");
    };
    assert_eq!(payload.tabs.len(), 1);
    let target_pane = payload.tabs[0].focused_pane;
    let target_tab = payload.tabs[0].id;
    drop(ctl);

    // Run ctl tab while GUI remains attached and verify topology broadcast arrives.
    let mut ctl = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("ctl connect tab");
    let ctl_hello = client_handshake(&mut ctl, ConnectMode::Control).expect("ctl hello tab");
    assert_eq!(ctl_hello.outcome, HandshakeOutcome::Accepted);
    write_message(
        &mut ctl,
        &ControlRequest::Tab {
            target: Some(harbor_ipc::protocol::ControlFocusTarget::Tab(target_tab)),
            title: Some(harbor_ipc::protocol::ControlTabTitleUpdate::Set(
                "Deploy".to_owned(),
            )),
            color_tag: Some(harbor_ipc::protocol::ControlTabColorUpdate::Set(
                harbor_ipc::protocol::TabColorTagDto::Green,
            )),
            pinned: Some(true),
        },
    )
    .expect("write ctl tab");
    let tab_resp: ControlResponse = read_message(&mut ctl).expect("read ctl tab");
    assert!(matches!(
        tab_resp,
        ControlResponse::Tab(ref r)
            if r.tab_id == target_tab
                && r.custom_title.as_deref() == Some("Deploy")
                && r.color_tag == Some(harbor_ipc::protocol::TabColorTagDto::Green)
                && r.pinned
    ));
    drop(ctl);

    let updated_topo = topo_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("attached GUI should receive WorkspaceTopologyChanged after ctl tab");
    let updated_tab = updated_topo
        .tabs
        .iter()
        .find(|t| t.id == target_tab)
        .expect("target tab in topology");
    assert_eq!(updated_tab.custom_title.as_deref(), Some("Deploy"));
    assert_eq!(
        updated_tab.color_tag,
        Some(harbor_ipc::protocol::TabColorTagDto::Green)
    );
    assert!(updated_tab.pinned);

    // Run ctl focus while GUI remains attached and verify FocusWindow arrives.
    let mut ctl = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("ctl connect 2");
    let ctl_hello = client_handshake(&mut ctl, ConnectMode::Control).expect("ctl hello 2");
    assert_eq!(ctl_hello.outcome, HandshakeOutcome::Accepted);
    write_message(
        &mut ctl,
        &ControlRequest::Focus {
            target: harbor_ipc::protocol::ControlFocusTarget::Pane(target_pane),
        },
    )
    .expect("write ctl focus");
    let focus_resp: ControlResponse = read_message(&mut ctl).expect("read ctl focus");
    assert!(matches!(
        focus_resp,
        ControlResponse::Focused(r) if r.tab_id == target_tab && r.pane_id == target_pane
    ));
    drop(ctl);

    assert!(
        focus_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
        "attached GUI should stay connected and receive FocusWindow"
    );

    let _ = write_message(&mut gui_writer, &ClientMessage::Detach);
    drop(gui_writer);
    handle.join().expect("server clean shutdown");
    let _ = gui_drain.join();
}

#[test]
fn push_coalesced_control_merges_consecutive_matching_pointer_moves_only() {
    use harbor_terminal::input::{
        TerminalEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
        TerminalPointerPhase,
    };

    let mut queue = VecDeque::new();
    let make_move = |session: u64, x: f32, y: f32, button: TerminalPointerButton, ctrl: bool| {
        let modifiers = TerminalModifiers {
            ctrl,
            ..Default::default()
        };
        ServerControl::ClientMessage {
            client_id: 1,
            message: Box::new(ClientMessage::TerminalInput {
                session_id: SessionIdDto(session),
                event: TerminalEvent::Pointer(
                    TerminalPointerEvent::new((x, y), TerminalPointerPhase::Move, button, 9)
                        .with_modifiers(modifiers),
                ),
            }),
        }
    };

    // Consecutive identical-key PointerMoves coalesce to the latest coordinates.
    push_coalesced_control(
        &mut queue,
        make_move(1, 10.0, 20.0, TerminalPointerButton::None, false),
    );
    push_coalesced_control(
        &mut queue,
        make_move(1, 30.0, 40.0, TerminalPointerButton::None, false),
    );
    assert_eq!(queue.len(), 1);

    // Different session_id does not coalesce.
    push_coalesced_control(
        &mut queue,
        make_move(2, 50.0, 60.0, TerminalPointerButton::None, false),
    );
    assert_eq!(queue.len(), 2);

    // Different modifiers or button do not coalesce.
    push_coalesced_control(
        &mut queue,
        make_move(2, 55.0, 65.0, TerminalPointerButton::None, true),
    );
    push_coalesced_control(
        &mut queue,
        make_move(2, 60.0, 70.0, TerminalPointerButton::Left, true),
    );
    assert_eq!(queue.len(), 4);

    // Interleaved Down/Up prevents coalescing across it.
    push_coalesced_control(
        &mut queue,
        ServerControl::ClientMessage {
            client_id: 1,
            message: Box::new(ClientMessage::TerminalInput {
                session_id: SessionIdDto(2),
                event: TerminalEvent::Pointer(TerminalPointerEvent::new(
                    (60.0, 70.0),
                    TerminalPointerPhase::Up,
                    TerminalPointerButton::Left,
                    9,
                )),
            }),
        },
    );
    push_coalesced_control(
        &mut queue,
        make_move(2, 80.0, 90.0, TerminalPointerButton::Left, true),
    );
    assert_eq!(queue.len(), 6);

    let Some(ServerControl::ClientMessage { message, .. }) = queue.front() else {
        panic!("expected client message");
    };
    assert!(matches!(
        message.as_ref(),
        ClientMessage::TerminalInput {
            session_id: SessionIdDto(1),
            event: TerminalEvent::Pointer(p),
        } if p.position == (30.0, 40.0)
    ));
}

#[test]
fn control_worker_pool_enforces_cap_and_releases_on_drop() {
    let pool = ControlWorkerPool::new(2);
    assert_eq!(pool.active_count(), 0);

    let p1 = pool.try_acquire().expect("first permit");
    let p2 = pool.try_acquire().expect("second permit");
    assert_eq!(pool.active_count(), 2);
    assert!(pool.try_acquire().is_none(), "pool must reject over cap");

    drop(p1);
    assert_eq!(pool.active_count(), 1);
    let p3 = pool.try_acquire().expect("reacquired after drop");
    assert_eq!(pool.active_count(), 2);
    drop(p2);
    drop(p3);
    assert_eq!(pool.active_count(), 0);
}
