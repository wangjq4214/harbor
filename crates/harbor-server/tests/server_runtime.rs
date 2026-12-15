use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::protocol::{
    ClientMessage, CommandStatusDto, ConnectMode, HandshakeOutcome, HostEffectDto, PaneActionDto,
    PaneNodeDto, ServerMessage, ServerStatusDto, SessionIdDto, TabActionDto, TerminalProjectionDto,
    WorkspaceTopologyDto,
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

fn find_focused_session(topology: &WorkspaceTopologyDto) -> Option<SessionIdDto> {
    let active_tab = topology.active_tab?;
    let tab = topology.tabs.iter().find(|t| t.id == active_tab)?;
    fn find_in_tree(
        node: &PaneNodeDto,
        pane: harbor_ipc::protocol::PaneIdDto,
    ) -> Option<SessionIdDto> {
        match node {
            PaneNodeDto::Leaf {
                pane_id,
                session_id,
            } => (*pane_id == pane).then_some(*session_id),
            PaneNodeDto::Split { first, second, .. } => {
                find_in_tree(first, pane).or_else(|| find_in_tree(second, pane))
            }
        }
    }
    find_in_tree(&tab.tree, tab.focused_pane)
}

#[test]
fn osc7_split_inheritance_vs_new_tab_and_ipc_v4_shell_workflows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_dir = temp.path().join("default_root");
    let split_dir = temp.path().join("split_child");
    std::fs::create_dir_all(&default_dir).expect("create default_root");
    std::fs::create_dir_all(&split_dir).expect("create split_child");

    let config_path = temp.path().join("config.toml");
    // Leave [shell].directory unset so SplitPane inherits OSC 7 while NewTab uses process cwd.
    std::fs::write(&config_path, "").expect("write empty config");
    let _ = default_dir;

    let pipe = unique_pipe("shell_workflows_v4");
    let server = spawn_server_in_process(ServerOptions {
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(config_path),
        enable_tray: false,
    })
    .expect("spawn server");

    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);

    let split_uri = format!(
        "file://localhost/{}",
        split_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    // Emit OSC 7 for split_dir + OSC 133 A/B/C/D;2 with output "HARBOR_CMD_OUT_V4".
    let cmd = format!(
        "[Console]::Write(\"$([char]27)]7;{split_uri}$([char]7)$([char]27)]133;A$([char]7)$([char]27)]133;B$([char]7)$([char]27)]133;C$([char]7)`nHARBOR_CMD_OUT_V4`n$([char]27)]133;D;2$([char]7)\")"
    );
    send_line(&mut writer, session_id, &cmd);
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "HARBOR_CMD_OUT_V4",
            Duration::from_secs(10),
        ),
        "expected OSC 133 command output, got:\n{}",
        snapshot_text(&proj)
    );

    // Wait for topology change carrying CommandStatusDto::Finished(Some(2)).
    let mut saw_status = false;
    let status_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = status_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem)
            && let ServerMessage::WorkspaceTopologyChanged(topo) = msg
            && topo.tabs[0].command_status == Some(CommandStatusDto::Finished(Some(2)))
        {
            saw_status = true;
            break;
        }
    }
    assert!(
        saw_status,
        "expected WorkspaceTopologyChanged with Finished(Some(2))"
    );

    // Stale SessionIdDto CopyCommandOutput must produce no clipboard effect.
    write_message(
        &mut writer,
        &ClientMessage::CopyCommandOutput {
            session_id: SessionIdDto(999_999),
        },
    )
    .expect("send stale copy");

    // Live SessionIdDto CopyCommandOutput highlights selection and sends SetClipboard.
    write_message(
        &mut writer,
        &ClientMessage::CopyCommandOutput { session_id },
    )
    .expect("send live copy");
    let mut copied_text = None;
    let mut saw_selection = false;
    let copy_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = copy_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() || (copied_text.is_some() && saw_selection) {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem) {
            match msg {
                ServerMessage::HostEffect(HostEffectDto::SetClipboard(text)) => {
                    copied_text = Some(text);
                }
                ServerMessage::TerminalUpdate {
                    session_id: sid,
                    projection,
                    ..
                } if sid == session_id && projection.selection.is_some() => {
                    saw_selection = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_selection,
        "expected TerminalUpdate with selection highlight"
    );
    assert_eq!(copied_text.as_deref(), Some("HARBOR_CMD_OUT_V4"));

    // SplitVertical inherits split_dir from OSC 7.
    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::SplitVertical),
    )
    .expect("send split vertical");
    let mut split_session = None;
    let split_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = split_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::WorkspaceTopologyChanged(topo)) = rx.recv_timeout(rem)
            && let Some(sid) = find_focused_session(&topo)
            && sid != session_id
        {
            split_session = Some(sid);
            break;
        }
    }
    let split_session = split_session.expect("split pane created new session");
    let mut split_proj = proj.clone();
    send_line(
        &mut writer,
        split_session,
        "Write-Output \"SPLIT_CWD:$((Get-Location).Path)\"",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            split_session,
            &mut split_proj,
            "SPLIT_CWD:",
            Duration::from_secs(10),
        ),
        "expected split pane cwd output"
    );
    let split_screen_text = snapshot_text(&split_proj);
    assert!(
        split_screen_text.contains("split_child"),
        "expected split pane to inherit split_child CWD, got:\n{split_screen_text}"
    );

    // NewTab does NOT inherit split_child OSC 7.
    write_message(&mut writer, &ClientMessage::TabAction(TabActionDto::New)).expect("send new tab");
    let mut new_tab_session = None;
    let tab_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = tab_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::WorkspaceTopologyChanged(topo)) = rx.recv_timeout(rem)
            && topo.tabs.len() == 2
            && let Some(sid) = find_focused_session(&topo)
        {
            new_tab_session = Some(sid);
            break;
        }
    }
    let new_tab_session = new_tab_session.expect("new tab session");
    let mut new_tab_proj = proj.clone();
    send_line(
        &mut writer,
        new_tab_session,
        "Write-Output \"NEWTAB_CWD:$((Get-Location).Path)\"",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            new_tab_session,
            &mut new_tab_proj,
            "NEWTAB_CWD:",
            Duration::from_secs(10),
        ),
        "expected new tab cwd output"
    );
    let new_tab_text = snapshot_text(&new_tab_proj);
    assert!(
        !new_tab_text.contains("split_child"),
        "NewTab must not inherit source pane OSC 7 directory, got:\n{new_tab_text}"
    );

    // Switch back to the original pane in tab 0 and verify its OSC 133 status
    // is restored across detach/reattach.
    write_message(
        &mut writer,
        &ClientMessage::TabAction(TabActionDto::Activate(harbor_ipc::protocol::TabIdDto(1))),
    )
    .expect("activate tab 1");
    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::Previous),
    )
    .expect("focus previous pane in tab 1");

    let mut saw_restored_focus_status = false;
    let focus_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = focus_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::WorkspaceTopologyChanged(topo)) = rx.recv_timeout(rem)
            && topo.tabs[0].command_status == Some(CommandStatusDto::Finished(Some(2)))
        {
            saw_restored_focus_status = true;
            break;
        }
    }
    assert!(
        saw_restored_focus_status,
        "focusing original pane in tab 1 must expose Finished(Some(2))"
    );

    // Detach and reattach: verify CommandStatusDto::Finished(Some(2)) is preserved on tab 0.
    write_message(&mut writer, &ClientMessage::Detach).expect("send detach");
    writer.close();
    drop(writer);
    drop(rx);
    let _ = wait_for_status(&pipe, Duration::from_secs(2), |s| !s.attached);

    let mut reattach_stream = PipeStream::connect(&pipe, Duration::from_secs(3)).expect("reattach");
    let hello =
        client_handshake(&mut reattach_stream, ConnectMode::Attach).expect("reattach hello");
    assert_eq!(hello.outcome, HandshakeOutcome::Accepted);
    let (rreader, mut rwriter) = reattach_stream.try_split().expect("split");
    let rrx = spawn_reader(rreader);
    let ServerMessage::WorkspaceSnapshot { topology, .. } = rrx
        .recv_timeout(Duration::from_secs(3))
        .expect("reattach snapshot")
    else {
        panic!("expected WorkspaceSnapshot on reattach");
    };
    assert_eq!(
        topology.tabs[0].command_status,
        Some(CommandStatusDto::Finished(Some(2)))
    );

    write_message(&mut rwriter, &ClientMessage::QuitServer).expect("send quit");
    rwriter.close();
    drop(rwriter);
    drop(rrx);
    server.join().expect("server clean shutdown");
}
