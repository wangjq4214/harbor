use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, HandshakeOutcome, ServerMessage, ServerStatusDto, SessionIdDto,
    TabActionDto, TerminalProjectionDto,
};
use harbor_ipc::transport::{PipeReader, PipeStream, PipeWriter, client_handshake};
use harbor_server::{ServerOptions, spawn_server_in_process};
use harbor_terminal::{TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers};

static PIPE_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_pipe(label: &str) -> String {
    let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        r"\\.\pipe\harbor-server-test-{label}-{}-{seq}",
        std::process::id()
    )
}

fn snapshot_text(proj: &harbor_terminal::TerminalProjection) -> String {
    let mut out = String::new();
    for row in 0..proj.snapshot.rows {
        for col in 0..proj.snapshot.cols {
            out.push(proj.snapshot.cell_char(row, col));
        }
        out.push('\n');
    }
    out
}

fn send_line(writer: &mut PipeWriter, session_id: SessionIdDto, line: &str) {
    for ch in line.chars() {
        write_message(
            writer,
            &ClientMessage::TerminalInput {
                session_id,
                event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                    TerminalKey::Character(ch),
                    TerminalModifiers::default(),
                )),
            },
        )
        .expect("send char");
    }
    write_message(
        writer,
        &ClientMessage::TerminalInput {
            session_id,
            event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Enter,
                TerminalModifiers::default(),
            )),
        },
    )
    .expect("send enter");
}

fn spawn_reader(mut reader: PipeReader) -> std::sync::mpsc::Receiver<ServerMessage> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(msg) = read_message::<_, ServerMessage>(&mut reader) {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    rx
}

fn wait_for_status(
    pipe: &str,
    timeout: Duration,
    pred: impl Fn(&ServerStatusDto) -> bool,
) -> ServerStatusDto {
    let deadline = Instant::now() + timeout;
    loop {
        let mut probe = PipeStream::connect(pipe, Duration::from_secs(2)).expect("probe connect");
        let hello =
            client_handshake(&mut probe, ConnectMode::ProbeStatus).expect("probe handshake");
        let HandshakeOutcome::Status(status) = hello.outcome else {
            panic!("expected Status outcome, got {:?}", hello.outcome);
        };
        if pred(&status) {
            return status;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for expected server status; last observed: {status:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn connect_attach(
    pipe: &str,
) -> (
    std::sync::mpsc::Receiver<ServerMessage>,
    PipeWriter,
    SessionIdDto,
    harbor_terminal::TerminalProjection,
) {
    let mut stream = PipeStream::connect(pipe, Duration::from_secs(3)).expect("connect");
    let hello = client_handshake(&mut stream, ConnectMode::Attach).expect("attach handshake");
    assert_eq!(hello.outcome, HandshakeOutcome::Accepted);
    let (reader, mut writer) = stream.try_split().expect("split");
    let rx = spawn_reader(reader);

    let msg = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("read workspace snapshot");
    let ServerMessage::WorkspaceSnapshot {
        topology, sessions, ..
    } = msg
    else {
        panic!("expected WorkspaceSnapshot, got {msg:?}");
    };
    assert!(!topology.tabs.is_empty(), "server must create default tab");
    let first = &sessions[0];
    let now = Instant::now();
    let (proj, _) = first
        .projection
        .clone()
        .into_projection(None, now)
        .expect("reconstruct initial projection");
    write_message(
        &mut writer,
        &ClientMessage::AcknowledgeUpdate {
            session_id: first.session_id,
            update_id: first.update_id,
        },
    )
    .expect("ack initial snapshot");
    (rx, writer, first.session_id, proj)
}

fn wait_for_text(
    rx: &std::sync::mpsc::Receiver<ServerMessage>,
    writer: &mut PipeWriter,
    session_id: SessionIdDto,
    proj: &mut harbor_terminal::TerminalProjection,
    needle: &str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    if snapshot_text(proj).contains(needle) {
        return true;
    }

    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if remaining.is_zero() {
            break;
        }
        let msg = match rx.recv_timeout(remaining) {
            Ok(msg) => msg,
            Err(_) => break,
        };
        match msg {
            ServerMessage::TerminalUpdate {
                session_id: sid,
                update_id,
                projection,
            } if sid == session_id => {
                let (next, _) = TerminalProjectionDto::into_projection(
                    projection,
                    Some(&proj.snapshot),
                    Instant::now(),
                )
                .expect("apply update");
                *proj = next;
                let _ = write_message(
                    writer,
                    &ClientMessage::AcknowledgeUpdate {
                        session_id,
                        update_id,
                    },
                );
                if snapshot_text(proj).contains(needle) {
                    return true;
                }
            }
            ServerMessage::WorkspaceSnapshot { sessions, .. } => {
                if let Some(s) = sessions.into_iter().find(|s| s.session_id == session_id) {
                    let (next, _) = s
                        .projection
                        .into_projection(None, Instant::now())
                        .expect("apply snapshot");
                    *proj = next;
                    if snapshot_text(proj).contains(needle) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

#[test]
fn attach_auto_creates_tab_persists_across_detach_and_handles_last_tab_and_quit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "").expect("write initial empty config");

    let pipe = unique_pipe("lifecycle");
    let server = spawn_server_in_process(ServerOptions {
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(config_path.clone()),
        enable_tray: false,
    })
    .expect("spawn server");

    // 1. Initial attach auto-creates a default tab and runs an interactive shell.
    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);
    let marker = "HARBOR_T0002_PERSIST_MARKER";
    send_line(&mut writer, session_id, &format!("echo {marker}"));
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            marker,
            Duration::from_secs(10),
        ),
        "expected marker in live terminal output, got:\n{}",
        snapshot_text(&proj)
    );

    // 2. Duplicate attach / focus handoff signals FocusWindow to attached client.
    let mut dup_stream = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("dup connect");
    let dup_hello = client_handshake(&mut dup_stream, ConnectMode::Attach).expect("dup handshake");
    assert_eq!(dup_hello.outcome, HandshakeOutcome::FocusedExisting);
    drop(dup_stream);

    let mut saw_focus = false;
    let focus_deadline = Instant::now() + Duration::from_secs(3);
    while let Some(rem) = focus_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem)
            && matches!(msg, ServerMessage::FocusWindow)
        {
            saw_focus = true;
            break;
        }
    }
    assert!(
        saw_focus,
        "attached client must receive FocusWindow on duplicate attach"
    );

    // 3. Detach client while a delayed shell command runs inside server-owned PTY.
    let detached_marker = "HARBOR_DETACHED_OUTPUT_OK";
    send_line(
        &mut writer,
        session_id,
        &format!("Start-Sleep -Milliseconds 900; echo {detached_marker}"),
    );
    write_message(&mut writer, &ClientMessage::Detach).expect("send detach");
    writer.close();
    drop(writer);
    drop(rx);

    // Confirm server is still alive with 1 tab and 0 attached clients while detached.
    let status = wait_for_status(&pipe, Duration::from_secs(2), |s| !s.attached);
    assert_eq!(status.tab_count, 1);
    assert!(!status.attached);

    // Wait briefly for the detached command to execute inside the server-owned PTY.
    std::thread::sleep(Duration::from_millis(2000));

    // Reattach and confirm full session & detached output are intact!
    let (rx, mut writer, reattached_session, mut proj) = connect_attach(&pipe);
    assert_eq!(reattached_session, session_id);
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            detached_marker,
            Duration::from_secs(8),
        ),
        "expected output produced while detached in restored snapshot, got:\n{}",
        snapshot_text(&proj)
    );

    // 4. Live config.toml reload applies and broadcasts ConfigReloaded.
    std::fs::write(&config_path, "[colors]\nbackground = \"#112233\"\n")
        .expect("update config.toml");

    let mut saw_config_reload = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::ConfigReloaded(cfg)) =
            rx.recv_timeout(rem.min(Duration::from_millis(200)))
        {
            assert_eq!(
                cfg.palette.background,
                harbor_config::Rgba::from_rgb8(0x11, 0x22, 0x33)
            );
            saw_config_reload = true;
            break;
        }
    }
    assert!(saw_config_reload, "expected ConfigReloaded broadcast");

    // 5. Closing the last tab emits LastTabClosed and leaves server alive with 0 tabs.
    write_message(
        &mut writer,
        &ClientMessage::TabAction(TabActionDto::CloseActive),
    )
    .expect("close last tab");
    let mut saw_last_tab = false;
    let close_deadline = Instant::now() + Duration::from_secs(3);
    while let Some(rem) = close_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        match rx.recv_timeout(rem) {
            Ok(ServerMessage::LastTabClosed) => {
                saw_last_tab = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(saw_last_tab, "expected LastTabClosed");
    writer.close();
    drop(writer);
    drop(rx);

    // Probe status: server still alive with 0 tabs and detached.
    let status2 = wait_for_status(&pipe, Duration::from_secs(2), |s| {
        s.tab_count == 0 && !s.attached
    });
    assert_eq!(status2.tab_count, 0);
    assert!(!status2.attached);

    // Reattaching when 0 tabs exist auto-creates a fresh tab with a new session ID.
    let (rx, mut writer, fresh_session, _) = connect_attach(&pipe);
    assert_ne!(fresh_session, session_id);

    // 6. Explicit Quit notifies attached client and cleanly exits the server.
    write_message(&mut writer, &ClientMessage::QuitServer).expect("send quit");
    let mut saw_quitting = false;
    let quit_deadline = Instant::now() + Duration::from_secs(3);
    while let Some(rem) = quit_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        match rx.recv_timeout(rem) {
            Ok(ServerMessage::ServerQuitting) => {
                saw_quitting = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(saw_quitting, "expected ServerQuitting");
    writer.close();
    drop(writer);
    drop(rx);

    server.join().expect("server clean shutdown");
}

#[test]
fn detach_after_input_burst_drains_buffered_client_messages() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "").expect("write initial empty config");

    let pipe = unique_pipe("detach-drain");
    let server = spawn_server_in_process(ServerOptions {
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(config_path),
        enable_tray: false,
    })
    .expect("spawn server");

    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);
    let ready_marker = "HARBOR_DRAIN_READY";
    send_line(&mut writer, session_id, &format!("echo {ready_marker}"));
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            ready_marker,
            Duration::from_secs(10),
        ),
        "expected ready marker, got:\n{}",
        snapshot_text(&proj)
    );

    // Burst many TerminalInput messages followed immediately by Detach and pipe close
    // without draining server replies, forcing server-side writes to fail mid-burst.
    let padding = "a".repeat(180);
    send_line(
        &mut writer,
        session_id,
        &format!("$null = '{padding}'; echo ('HARBOR_DETACH_' + 'DRAIN_OK')"),
    );
    write_message(&mut writer, &ClientMessage::Detach).expect("send detach");
    writer.close();
    drop(writer);
    drop(rx);

    let status = wait_for_status(&pipe, Duration::from_secs(3), |s| !s.attached);
    assert_eq!(status.tab_count, 1);
    assert!(!status.attached);

    let (rx, mut writer, reattached_session, mut proj) = connect_attach(&pipe);
    assert_eq!(reattached_session, session_id);
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "HARBOR_DETACH_DRAIN_OK",
            Duration::from_secs(8),
        ),
        "expected full input burst before detach to execute, got:\n{}",
        snapshot_text(&proj)
    );

    write_message(&mut writer, &ClientMessage::QuitServer).expect("send quit");
    writer.close();
    drop(writer);
    drop(rx);

    server.join().expect("server clean shutdown");
}
