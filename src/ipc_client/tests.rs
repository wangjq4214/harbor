use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use harbor_config::{AppearanceSettings, Palette, RawKeybindings};
use harbor_ipc::endpoint::InstallMode;
use harbor_ipc::protocol::{
    ConfigUpdateDto, HandshakeOutcome, PaneIdDto, PaneNodeDto, SessionIdDto, SessionSnapshotDto,
    TabIdDto, TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
};
use harbor_ipc::transport::{PipeListener, server_read_hello, server_send_hello};
use harbor_terminal::Terminal;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn test_endpoint(label: &str) -> PipeEndpoint {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    PipeEndpoint {
        pipe_name: format!(
            r"\\.\pipe\harbor-client-test-{label}-{}-{seq}",
            std::process::id()
        ),
        mode: InstallMode::Dev,
        instance_key: Some(format!("dev-test-{seq}")),
        instance_name: None,
        pipe_overridden: true,
    }
}

fn sample_snapshot() -> ServerMessage {
    let mut term = Terminal::new_headless(4, 10);
    term.put_str("hi");
    let now = Instant::now();
    let dto = TerminalProjectionDto::from_projection(term.read_update(now).projection(), true, now);
    ServerMessage::WorkspaceSnapshot {
        topology: WorkspaceTopologyDto {
            groups: Vec::new(),
            rail_order: Vec::new(),
            tabs: vec![TabSummaryDto {
                id: TabIdDto(1),
                group_id: None,
                title: "pwsh".to_owned(),
                focused_pane: PaneIdDto(1),
                maximized_pane: None,
                unread: false,
                command_status: None,
                progress: harbor_terminal::ProgressState::Hidden,
                program_status: None,
                needs_attention: false,
                broadcast_input: false,
                tree: PaneNodeDto::Leaf {
                    pane_id: PaneIdDto(1),
                    session_id: SessionIdDto(1),
                },
            }],
            active_tab: Some(TabIdDto(1)),
        },
        sessions: vec![SessionSnapshotDto {
            session_id: SessionIdDto(1),
            update_id: 1,
            projection: dto,
        }],
        config: ConfigUpdateDto {
            font_family: None,
            font_size: 14.0,
            palette: Palette::default(),
            appearance: AppearanceSettings::default(),
            raw_keybindings: RawKeybindings::default(),
            profiles: std::collections::BTreeMap::new(),
            diagnostics: Vec::new(),
        },
    }
}

#[test]
fn sibling_server_resolves_beside_client_exe() {
    let client = Path::new(r"C:\Program Files\Harbor\harbor.exe");
    assert_eq!(
        resolve_sibling_server_exe(client).as_deref(),
        Some(Path::new(r"C:\Program Files\Harbor\harbor-server.exe"))
    );
}

#[test]
fn connect_or_start_attaches_focuses_duplicate_and_detects_disconnect() {
    let endpoint = test_endpoint("attach-focus-drop");
    let pipe = endpoint.pipe_name.clone();
    let (server_started_tx, server_started_rx) = mpsc::channel();
    let (msg_tx, msg_rx) = mpsc::channel();
    let (disc_tx, disc_rx) = mpsc::channel();

    let server_handle = std::thread::spawn(move || {
        let listener = PipeListener::bind(&pipe).expect("bind test pipe");
        server_started_tx.send(()).unwrap();

        // 1. Accept first client
        let mut s1 = listener.accept().expect("accept s1");
        let h1 = server_read_hello(&mut s1).expect("h1");
        assert_eq!(h1.mode, ConnectMode::Attach);
        server_send_hello(&mut s1, HandshakeOutcome::Accepted).expect("accept");
        let (_r1, mut w1) = s1.try_split().expect("split s1");
        write_message(&mut w1, &sample_snapshot()).expect("send snapshot");

        // 2. Accept duplicate launch -> reply FocusedExisting and notify s1
        let mut s2 = listener.accept().expect("accept s2");
        let _h2 = server_read_hello(&mut s2).expect("h2");
        server_send_hello(&mut s2, HandshakeOutcome::FocusedExisting).expect("focus");
        write_message(&mut w1, &ServerMessage::FocusWindow).expect("send FocusWindow");

        // 3. Drop writer abruptly to simulate unexpected server exit
        drop(w1);
    });

    let outcome = connect_or_start_with(&endpoint, || {
        server_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        Ok(())
    })
    .expect("connect first client");

    let ConnectOutcome::Connected(pending) = outcome else {
        panic!("expected Connected");
    };

    let ServerMessage::WorkspaceSnapshot { sessions, .. } = &pending.initial_snapshot else {
        panic!("expected workspace snapshot");
    };
    let received_sessions = sessions.as_ptr();
    let (_managed, initial) = pending
        .into_managed_client(
            move |msg| {
                let _ = msg_tx.send(msg);
            },
            move |reason| {
                let _ = disc_tx.send(reason);
            },
        )
        .unwrap();
    assert_eq!(initial.sessions.as_ptr(), received_sessions);
    assert_eq!(initial.sessions[0].session_id, SessionIdDto(1));

    // Duplicate launch returns FocusedExisting and does not open a window.
    let dup = connect_or_start_with(&endpoint, || panic!("must not respawn when server up"))
        .expect("connect dup");
    assert!(matches!(dup, ConnectOutcome::FocusedExisting));

    let focus = msg_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("receive FocusWindow");
    assert_eq!(focus, ServerMessage::FocusWindow);

    // Unexpected server drop triggers disconnect callback promptly.
    let reason = disc_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("receive disconnect notification");
    assert!(!reason.is_empty());

    server_handle.join().expect("server thread");
}

#[test]
fn dropping_managed_client_joins_blocked_reader_thread_cleanly() {
    let endpoint = test_endpoint("drop-joins-reader");
    let pipe = endpoint.pipe_name.clone();
    let (server_started_tx, server_started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let (disc_tx, disc_rx) = mpsc::channel();

    let server_handle = std::thread::spawn(move || {
        let listener = PipeListener::bind(&pipe).expect("bind test pipe");
        server_started_tx.send(()).unwrap();
        let mut stream = listener.accept().expect("accept");
        let _hello = server_read_hello(&mut stream).expect("hello");
        server_send_hello(&mut stream, HandshakeOutcome::Accepted).expect("accept");
        let (_r, mut w) = stream.try_split().expect("split");
        write_message(&mut w, &sample_snapshot()).expect("send snapshot");
        // Keep the pipe open until the client finishes dropping.
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("client drop completed");
    });

    let ConnectOutcome::Connected(pending) = connect_or_start_with(&endpoint, || {
        server_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        Ok(())
    })
    .expect("connect") else {
        panic!("expected Connected");
    };

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let thread_exited = Arc::new(AtomicBool::new(false));
    let drop_flag = DropFlag(Arc::clone(&thread_exited));
    let (managed, _) = pending
        .into_managed_client(
            move |_| {
                let _ = &drop_flag;
            },
            move |reason| {
                let _ = disc_tx.send(reason);
            },
        )
        .unwrap();
    drop(managed);

    assert!(
        thread_exited.load(Ordering::Acquire),
        "ManagedIpcClient::drop must join the reader thread before returning"
    );
    assert!(
        disc_rx.try_recv().is_err(),
        "explicit close must suppress unexpected disconnect callback"
    );
    done_tx.send(()).unwrap();
    server_handle.join().expect("server thread");
}

#[test]
fn configure_sibling_server_command_propagates_instance_and_pipe() {
    let mut cmd = std::process::Command::new("harbor-server.exe");
    let ep = PipeEndpoint {
        pipe_name: r"\\.\pipe\custom-srv-pipe".to_owned(),
        mode: InstallMode::NamedInstance,
        instance_key: Some("named-1".to_owned()),
        instance_name: Some("dev-debug-xyz".to_owned()),
        pipe_overridden: true,
    };
    configure_sibling_server_command(&mut cmd, &ep);
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "--pipe",
            r"\\.\pipe\custom-srv-pipe",
            "--instance",
            "dev-debug-xyz"
        ]
    );
    let envs: Vec<_> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(envs.contains(&(
        PIPE_ENV_VAR.to_owned(),
        Some(r"\\.\pipe\custom-srv-pipe".to_owned())
    )));
    assert!(envs.contains(&(
        INSTANCE_ENV_VAR.to_owned(),
        Some("dev-debug-xyz".to_owned())
    )));
}

#[test]
fn quit_server_returns_false_when_missing_and_sends_request_quit_when_running() {
    let missing = test_endpoint("quit-missing");
    assert!(!quit_server(&missing, Duration::from_secs(1)).expect("quit missing server"));

    let running = test_endpoint("quit-running");
    let pipe = running.pipe_name.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let server_handle = std::thread::spawn(move || {
        let listener = PipeListener::bind(&pipe).expect("bind test pipe");
        ready_tx.send(()).unwrap();
        let mut stream = listener.accept().expect("accept quit");
        let hello = server_read_hello(&mut stream).expect("read hello");
        assert_eq!(hello.mode, ConnectMode::RequestQuit);
        server_send_hello(&mut stream, HandshakeOutcome::Quitting).expect("reply quitting");
        drop(stream);
        listener.shutdown();
    });
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    assert!(quit_server(&running, Duration::from_secs(2)).expect("quit running server"));
    server_handle.join().expect("server thread");
}
