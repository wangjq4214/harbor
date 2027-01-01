use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, HandshakeOutcome, HostEffectDto, PaneActionDto, PaneNodeDto,
    PaneResizeDto, ServerMessage, ServerStatusDto, SessionIdDto, TabActionDto,
    TerminalProjectionDto, WorkspaceTopologyDto,
};
use harbor_ipc::transport::{PipeReader, PipeStream, PipeWriter, client_handshake};
use harbor_server::{ServerOptions, spawn_server_in_process};
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};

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
    let send_key = |writer: &mut PipeWriter, key: TerminalKey| {
        write_message(
            writer,
            &ClientMessage::TerminalInput {
                session_id,
                event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                    key,
                    TerminalModifiers::default(),
                )),
            },
        )
        .expect("send key down");
        write_message(
            writer,
            &ClientMessage::TerminalInput {
                session_id,
                event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                    key,
                    TerminalModifiers::default(),
                )),
            },
        )
        .expect("send key up");
    };
    for ch in line.chars() {
        send_key(writer, TerminalKey::Character(ch));
    }
    send_key(writer, TerminalKey::Enter);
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
        instance_override: None,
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
    std::fs::write(
        &config_path,
        "[colors]\nbackground = \"#112233\"\n[appearance]\nmode = \"light\"\nreduced_transparency = true\nreduced_motion = false\n",
    )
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
            assert_eq!(
                cfg.appearance,
                harbor_config::AppearanceSettings {
                    mode: harbor_config::AppearanceMode::Light,
                    reduced_transparency: harbor_config::AccessibilityOverride::Enabled,
                    reduced_motion: harbor_config::AccessibilityOverride::Disabled,
                }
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
        instance_override: None,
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
                ..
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
    // Disable automatic shell integration so prompt hooks do not overwrite the synthetic OSC 7/133 markers.
    std::fs::write(&config_path, "[shell]\nintegration = false\n").expect("write config");
    let _ = default_dir;

    let pipe = unique_pipe("shell_workflows_v4");
    let server = spawn_server_in_process(ServerOptions {
        instance_override: None,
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

    // Wait for topology change carrying harbor_terminal::events::CommandStatus::Finished(Some(2)).
    let mut saw_status = false;
    let status_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = status_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem)
            && let ServerMessage::WorkspaceTopologyChanged(topo) = msg
            && topo.tabs[0].command_status
                == Some(harbor_terminal::events::CommandStatus::Finished(Some(2)))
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
        &ClientMessage::SessionAction {
            session_id: SessionIdDto(999_999),
            action: harbor_ipc::protocol::SessionActionDto::CopyCommandOutput,
        },
    )
    .expect("send stale copy");

    // Live SessionIdDto CopyCommandOutput highlights selection and sends SetClipboard.
    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::CopyCommandOutput,
        },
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
            && topo.tabs[0].command_status
                == Some(harbor_terminal::events::CommandStatus::Finished(Some(2)))
        {
            saw_restored_focus_status = true;
            break;
        }
    }
    assert!(
        saw_restored_focus_status,
        "focusing original pane in tab 1 must expose Finished(Some(2))"
    );

    // Detach and reattach: verify harbor_terminal::events::CommandStatus::Finished(Some(2)) is preserved on tab 0.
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
        Some(harbor_terminal::events::CommandStatus::Finished(Some(2)))
    );

    write_message(&mut rwriter, &ClientMessage::QuitServer).expect("send quit");
    rwriter.close();
    drop(rwriter);
    drop(rrx);
    server.join().expect("server clean shutdown");
}

#[test]
fn cmd_exe_conpty_fallback_keeps_command_status_none_and_degrades_cleanly() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "[shell]\nprogram = \"cmd.exe\"\n").expect("write cmd config");

    let pipe = unique_pipe("cmd_fallback");
    let server = spawn_server_in_process(ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(config_path),
        enable_tray: false,
    })
    .expect("spawn server");

    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);
    send_line(&mut writer, session_id, "echo CMD_FALLBACK_OK");

    let mut saw_ok = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() || saw_ok {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem) {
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
                    proj = next;
                    let _ = write_message(
                        &mut writer,
                        &ClientMessage::AcknowledgeUpdate {
                            session_id,
                            update_id,
                        },
                    );
                    if snapshot_text(&proj).contains("CMD_FALLBACK_OK") {
                        saw_ok = true;
                    }
                }
                ServerMessage::WorkspaceTopologyChanged(topo) => {
                    assert_eq!(topo.tabs[0].command_status, None);
                }
                ServerMessage::HostEffect(HostEffectDto::SetClipboard(text)) => {
                    panic!("unexpected clipboard write on cmd.exe fallback: {text:?}");
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_ok,
        "expected CMD_FALLBACK_OK from cmd.exe ConPTY session"
    );

    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::PreviousPrompt,
        },
    )
    .expect("prev prompt");
    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::NextPrompt,
        },
    )
    .expect("next prompt");
    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::CopyCommandOutput,
        },
    )
    .expect("copy output");
    send_line(&mut writer, session_id, "echo CMD_AFTER_WORKFLOWS");

    let mut saw_after = false;
    let after_deadline = Instant::now() + Duration::from_secs(10);
    while let Some(rem) = after_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() || saw_after {
            break;
        }
        if let Ok(msg) = rx.recv_timeout(rem) {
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
                    proj = next;
                    let _ = write_message(
                        &mut writer,
                        &ClientMessage::AcknowledgeUpdate {
                            session_id,
                            update_id,
                        },
                    );
                    if snapshot_text(&proj).contains("CMD_AFTER_WORKFLOWS") {
                        saw_after = true;
                    }
                }
                ServerMessage::WorkspaceTopologyChanged(topo) => {
                    assert_eq!(
                        topo.tabs[0].command_status, None,
                        "cmd.exe fallback must keep command_status None"
                    );
                }
                ServerMessage::HostEffect(HostEffectDto::SetClipboard(text)) => {
                    panic!("unexpected clipboard write without OSC 133: {text:?}");
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_after,
        "cmd.exe session must stay responsive after shell workflow commands"
    );

    write_message(&mut writer, &ClientMessage::QuitServer).expect("send quit");
    writer.close();
    drop(writer);
    drop(rx);
    server.join().expect("server clean shutdown");
}

#[test]
fn shell_directory_override_and_prompt_navigation_across_resize_and_alt_screen() {
    let temp = tempfile::tempdir().expect("tempdir");
    let configured_dir = temp.path().join("configured_root");
    let osc7_dir = temp.path().join("osc7_preferred");
    std::fs::create_dir_all(&configured_dir).expect("create configured_root");
    std::fs::create_dir_all(&osc7_dir).expect("create osc7_preferred");

    let config_path = temp.path().join("config.toml");
    let configured_toml = configured_dir.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &config_path,
        format!("[shell]\ndirectory = \"{configured_toml}\"\nintegration = false\n"),
    )
    .expect("write configured directory");

    let pipe = unique_pipe("override_resize_nav");
    let server = spawn_server_in_process(ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        config_path_override: Some(config_path),
        enable_tray: false,
    })
    .expect("spawn server");

    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);
    write_message(
        &mut writer,
        &ClientMessage::ResizePanes(vec![PaneResizeDto {
            session_id,
            rows: 10,
            cols: 36,
        }]),
    )
    .expect("resize to 10x36");

    let osc7_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    let wrap_payload = "WRAP_START_0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_WRAP_END";
    let setup_cmd = format!(
        "[Console]::Write(\"$([char]27)]7;{osc7_uri}$([char]7)$([char]27)]133;A$([char]7)$([char]27)]133;B$([char]7)$([char]27)]133;C$([char]7)`n{wrap_payload}`n$([char]27)]133;D;0$([char]7)\"); 1..15 | ForEach-Object {{ Write-Output \"PAD_LINE_$_\" }}; [Console]::Write(\"$([char]27)]133;A$([char]7)$([char]27)]133;B$([char]7)$([char]27)]133;C$([char]7)`nSECOND_OUT`n$([char]27)]133;D;1$([char]7)\")"
    );
    send_line(&mut writer, session_id, &setup_cmd);
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "SECOND_OUT",
            Duration::from_secs(12),
        ),
        "expected wrapped + second OSC 133 command output, got:\n{}",
        snapshot_text(&proj)
    );

    // Resize width narrower (reflow) before navigating prompts.
    write_message(
        &mut writer,
        &ClientMessage::ResizePanes(vec![PaneResizeDto {
            session_id,
            rows: 10,
            cols: 24,
        }]),
    )
    .expect("resize to 10x24");
    let resize_deadline = Instant::now() + Duration::from_secs(5);
    while proj.snapshot.cols != 24 {
        let remaining = resize_deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for resize to 10x24");
        match rx
            .recv_timeout(remaining)
            .expect("receive update while waiting for 10x24 resize")
        {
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
                proj = next;
                let _ = write_message(
                    &mut writer,
                    &ClientMessage::AcknowledgeUpdate {
                        session_id,
                        update_id,
                    },
                );
            }
            _ => {}
        }
    }

    // Verify PreviousPrompt scrolls viewport back up toward the earlier prompt/wrapped command,
    // and NextPrompt advances back toward the second prompt. Step up to 4 times because shell
    // prompts (e.g. Starship) may emit an extra OSC 133;A marker after SECOND_OUT.
    let mut revealed_wrap = false;
    for _ in 0..4 {
        write_message(
            &mut writer,
            &ClientMessage::SessionAction {
                session_id,
                action: harbor_ipc::protocol::SessionActionDto::PreviousPrompt,
            },
        )
        .expect("prev");
        if wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "WRAP_START_",
            Duration::from_secs(2),
        ) {
            revealed_wrap = true;
            break;
        }
    }
    assert!(
        revealed_wrap,
        "PreviousPrompt across ConPTY scrollback + width resize must reveal earlier command, got:\n{}",
        snapshot_text(&proj)
    );
    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::NextPrompt,
        },
    )
    .expect("next");
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "SECOND_OUT",
            Duration::from_secs(5),
        ),
        "NextPrompt must navigate back to second prompt/output, got:\n{}",
        snapshot_text(&proj)
    );

    // Alt-screen entry + exit must leave latest primary OSC 133 output/status intact
    // and unwrapped CopyCommandOutput extraction must return the primary command output.
    send_line(
        &mut writer,
        session_id,
        "[Console]::Write(\"$([char]27)[?1049hALT_BODY$([char]27)[?1049lALT_DONE\")",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "ALT_DONE",
            Duration::from_secs(10),
        ),
        "expected alt-screen exit marker"
    );
    write_message(
        &mut writer,
        &ClientMessage::SessionAction {
            session_id,
            action: harbor_ipc::protocol::SessionActionDto::CopyCommandOutput,
        },
    )
    .expect("copy primary output after alt screen");
    let mut copied_after_alt = None;
    let alt_copy_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = alt_copy_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() || copied_after_alt.is_some() {
            break;
        }
        if let Ok(ServerMessage::HostEffect(HostEffectDto::SetClipboard(text))) =
            rx.recv_timeout(rem)
        {
            copied_after_alt = Some(text);
        }
    }
    assert_eq!(
        copied_after_alt.as_deref(),
        Some("SECOND_OUT"),
        "alt-screen enter/exit must preserve primary OSC 133 command output extraction"
    );

    // Active-pane validated local OSC 7 overrides [shell].directory when splitting (ADR 0128).
    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::SplitVertical),
    )
    .expect("split vertical");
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
    let split_session = split_session.expect("split session created");
    let mut split_proj = proj.clone();
    send_line(
        &mut writer,
        split_session,
        "Write-Output \"SPLIT_CFG:$((Get-Location).Path)\"",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            split_session,
            &mut split_proj,
            "SPLIT_CFG:",
            Duration::from_secs(10),
        ),
        "expected split cwd output"
    );
    let split_text = snapshot_text(&split_proj).replace('\n', "");
    assert!(
        split_text.contains("osc7_preferred") && !split_text.contains("configured_root"),
        "active-pane OSC 7 must win over [shell].directory on split, got:\n{}",
        snapshot_text(&split_proj)
    );

    write_message(&mut writer, &ClientMessage::QuitServer).expect("send quit");
    writer.close();
    drop(writer);
    drop(rx);
    server.join().expect("server clean shutdown");
}

#[test]
fn quick_save_and_profile_launch_osc7_round_trip_over_ipc() {
    let temp = tempfile::tempdir().expect("temp dir");
    let config_path = temp.path().join("config.toml");
    std::fs::write(
        &config_path,
        "# Keep this comment\n[shell]\nintegration = false\n",
    )
    .expect("write initial config");

    let osc7_dir = temp.path().join("profile_osc7_dir");
    std::fs::create_dir_all(&osc7_dir).expect("create osc7 dir");
    let osc7_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );

    let pipe = unique_pipe("quicksave-profile-osc7");
    let opts = ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    };
    let server = spawn_server_in_process(opts).expect("spawn server");

    let (rx, mut writer, session_id, mut proj) = connect_attach(&pipe);

    // 1. Capture Quick Save draft from live server session.
    write_message(&mut writer, &ClientMessage::CaptureQuickSave { session_id })
        .expect("send CaptureQuickSave");
    let draft = loop {
        match rx
            .recv_timeout(Duration::from_secs(5))
            .expect("wait QuickSaveCaptured")
        {
            ServerMessage::QuickSaveCaptured { result } => break result.expect("capture ok"),
            _ => continue,
        }
    };
    assert_eq!(draft.session_id, session_id);
    assert!(draft.launch.program.is_some());

    // 2. Commit Quick Save profile and wait for ConfigReloaded + QuickSaveFinished.
    let profile = harbor_config::SessionProfile {
        name: "Saved Shell".to_owned(),
        launch: harbor_config::ShellSettings {
            program: draft.launch.program.clone(),
            args: draft.launch.args.clone(),
            environment: std::collections::BTreeMap::new(),
            directory: None,
            integration: true,
            exit_behavior: harbor_config::ExitBehavior::Close,
        },
        project: None,
        integration: None,
        exit_behavior: None,
    };
    write_message(
        &mut writer,
        &ClientMessage::CommitQuickSave {
            generation: 42,
            profile,
        },
    )
    .expect("send CommitQuickSave");

    let mut saved_profile_id = None;
    let mut finished = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while (!finished || saved_profile_id.is_none())
        && let Some(rem) = deadline.checked_duration_since(Instant::now())
    {
        if rem.is_zero() {
            break;
        }
        match rx.recv_timeout(rem) {
            Ok(ServerMessage::ConfigReloaded(cfg)) => {
                if let Some((id, _)) = cfg.profiles.iter().find(|(_, p)| p.name == "Saved Shell") {
                    saved_profile_id = Some(id.as_str().to_owned());
                }
            }
            Ok(ServerMessage::QuickSaveFinished {
                generation: 42,
                result,
            }) => {
                result.expect("quick save commit ok");
                finished = true;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let profile_id = saved_profile_id.expect("ConfigReloaded must include saved profile");
    assert!(finished, "expected QuickSaveFinished");
    let persisted = std::fs::read_to_string(&config_path).expect("read saved config");
    assert!(persisted.contains("# Keep this comment"));
    assert!(persisted.contains("Saved Shell"));

    // 3. Emit local OSC 7 in the source session, then launch the saved profile with source_session.
    send_line(
        &mut writer,
        session_id,
        &format!(
            "[Console]::Write(\"$([char]27)]7;{osc7_uri}$([char]7)\" + \"OSC7_\" + \"READY\")"
        ),
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            session_id,
            &mut proj,
            "OSC7_READY",
            Duration::from_secs(10),
        ),
        "expected OSC7_READY marker, got:\n{}",
        snapshot_text(&proj)
    );

    write_message(
        &mut writer,
        &ClientMessage::LaunchProfile {
            profile_id,
            in_new_tab: true,
            source_session: Some(session_id),
            target_group: None,
        },
    )
    .expect("send LaunchProfile");

    let mut launched_session = None;
    let launch_deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = launch_deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::WorkspaceTopologyChanged(topo)) = rx.recv_timeout(rem)
            && let Some(sid) = find_focused_session(&topo)
            && sid != session_id
        {
            launched_session = Some(sid);
            break;
        }
    }
    let launched_session = launched_session.expect("profile launch created new tab session");
    let mut launched_proj = proj.clone();
    send_line(
        &mut writer,
        launched_session,
        "Write-Output (\"PROF_\" + \"CWD:\" + (Get-Location).Path)",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            launched_session,
            &mut launched_proj,
            "PROF_CWD:",
            Duration::from_secs(10),
        ),
        "expected profile launch cwd output, got:\n{}",
        snapshot_text(&launched_proj)
    );
    let launched_text = snapshot_text(&launched_proj).replace('\n', "");
    assert!(
        launched_text.contains("profile_osc7_dir"),
        "named profile without explicit/configured dir must inherit source OSC 7 dir, got:\n{}",
        snapshot_text(&launched_proj)
    );

    write_message(&mut writer, &ClientMessage::QuitServer).expect("send quit");
    writer.close();
    drop(writer);
    drop(rx);
    server.join().expect("server clean shutdown");
}

fn wait_for_topology_match(
    rx: &std::sync::mpsc::Receiver<ServerMessage>,
    timeout: Duration,
    pred: impl Fn(&WorkspaceTopologyDto) -> bool,
) -> Option<WorkspaceTopologyDto> {
    let deadline = Instant::now() + timeout;
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::WorkspaceTopologyChanged(topo)) = rx.recv_timeout(rem)
            && pred(&topo)
        {
            return Some(topo);
        }
    }
    None
}

#[test]
fn server_tab_group_new_tab_inherits_directory_and_missing_dir_emits_error_notice() {
    use harbor_ipc::protocol::{GroupActionDto, GroupIdDto};

    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("config.toml");
    let shell_dir = temp.path().join("shell_dir");
    let group_dir = temp.path().join("group_dir");
    let missing_dir = temp.path().join("missing_group_dir");
    std::fs::create_dir_all(&shell_dir).expect("create shell_dir");
    std::fs::create_dir_all(&group_dir).expect("create group_dir");

    std::fs::write(
        &config_path,
        format!(
            "[shell]\ndirectory = '{}'\nargs = [\"-NoLogo\", \"-NoProfile\"]\n",
            shell_dir.to_string_lossy().replace('\\', "\\\\")
        ),
    )
    .expect("write config");

    let pipe = unique_pipe("tab-groups");
    let opts = ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    };
    let server = spawn_server_in_process(opts).expect("spawn server");
    let (rx, mut writer, _first_session, mut proj) = connect_attach(&pipe);

    // Create a group with group_dir (overriding [shell].directory) and spawn via NewInGroup.
    write_message(
        &mut writer,
        &ClientMessage::GroupAction(GroupActionDto::Create {
            name: "Repo".to_owned(),
            default_directory: Some(group_dir.to_string_lossy().into_owned()),
            persistent: false,
        }),
    )
    .expect("create group");
    let topo = wait_for_topology_match(&rx, Duration::from_secs(5), |t| t.groups.len() == 1)
        .expect("group created");
    let gid = topo.groups[0].id;
    assert_eq!(gid, GroupIdDto(1));

    write_message(
        &mut writer,
        &ClientMessage::TabAction(TabActionDto::NewInGroup(gid)),
    )
    .expect("new in group");
    let topo = wait_for_topology_match(&rx, Duration::from_secs(5), |t| t.tabs.len() == 2)
        .expect("new tab in group");
    let group_tab_session = find_focused_session(&topo).expect("focused session");

    send_line(
        &mut writer,
        group_tab_session,
        "Write-Output (\"GRP_\" + \"CWD:\" + (Get-Location).Path)",
    );
    assert!(
        wait_for_text(
            &rx,
            &mut writer,
            group_tab_session,
            &mut proj,
            "GRP_CWD:",
            Duration::from_secs(10),
        ),
        "expected GRP_CWD output, got:\n{}",
        snapshot_text(&proj)
    );
    let text = snapshot_text(&proj).replace('\n', "");
    assert!(
        text.contains("group_dir"),
        "expected group tab cwd to use group_dir, got:\n{}",
        snapshot_text(&proj)
    );

    // Ctrl+T (TabActionDto::New) while active tab is in the group also spawns inside the group.
    write_message(&mut writer, &ClientMessage::TabAction(TabActionDto::New))
        .expect("new tab from active group tab");
    let topo = wait_for_topology_match(&rx, Duration::from_secs(5), |t| t.tabs.len() == 3)
        .expect("ctrl+t in group");
    assert_eq!(
        topo.tabs.iter().filter(|t| t.group_id == Some(gid)).count(),
        2
    );

    // Group with missing directory fails visibly via HostEffectDto::Notice without opening a tab.
    write_message(
        &mut writer,
        &ClientMessage::GroupAction(GroupActionDto::Create {
            name: "Broken".to_owned(),
            default_directory: Some(missing_dir.to_string_lossy().into_owned()),
            persistent: false,
        }),
    )
    .expect("create broken group");
    let topo = wait_for_topology_match(&rx, Duration::from_secs(5), |t| t.groups.len() == 2)
        .expect("broken group created");
    let broken_gid = topo.groups[1].id;
    write_message(
        &mut writer,
        &ClientMessage::TabAction(TabActionDto::NewInGroup(broken_gid)),
    )
    .expect("attempt new tab in broken group");

    let mut saw_error_notice = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        if let Ok(ServerMessage::HostEffect(HostEffectDto::Notice { is_error: true, .. })) =
            rx.recv_timeout(rem)
        {
            saw_error_notice = true;
            break;
        }
    }
    assert!(
        saw_error_notice,
        "expected visible error notice on missing group dir"
    );

    write_message(&mut writer, &ClientMessage::QuitServer).expect("quit");
    writer.close();
    drop(writer);
    drop(rx);
    server.join().expect("server join");
}

fn attach_with_snapshot(
    pipe: &str,
) -> (
    std::sync::mpsc::Receiver<ServerMessage>,
    PipeWriter,
    WorkspaceTopologyDto,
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
    for session in &sessions {
        write_message(
            &mut writer,
            &ClientMessage::AcknowledgeUpdate {
                session_id: session.session_id,
                update_id: session.update_id,
            },
        )
        .expect("ack snapshot");
    }
    (rx, writer, topology)
}

#[test]
fn server_persists_only_persistent_groups_across_restart_without_relaunching_shells_or_mutating_config()
 {
    use harbor_ipc::protocol::GroupActionDto;

    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("config.toml");
    let group_dir = temp.path().join("saved_dir");
    std::fs::create_dir_all(&group_dir).expect("create saved_dir");
    let initial_config =
        b"# Comment preserved byte-for-byte\n[shell]\nargs = [\"-NoLogo\", \"-NoProfile\"]\n";
    std::fs::write(&config_path, initial_config).expect("write config");

    // First server run: create Temp (persistent=false) and Saved (persistent=true, collapsed=true).
    let restart_instance = format!("persist-restart-{}", std::process::id());
    let restart_ep =
        harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&restart_instance), None);
    let pipe1 = unique_pipe("persist-restart-1");
    let server1 = spawn_server_in_process(ServerOptions {
        instance_override: Some(restart_instance.clone()),
        pipe_override: Some(pipe1.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .expect("spawn server 1");
    let (rx1, mut writer1, _) = attach_with_snapshot(&pipe1);

    write_message(
        &mut writer1,
        &ClientMessage::GroupAction(GroupActionDto::Create {
            name: "Temp".to_owned(),
            default_directory: None,
            persistent: false,
        }),
    )
    .expect("create temp");
    let topo1 = wait_for_topology_match(&rx1, Duration::from_secs(5), |t| t.groups.len() == 1)
        .expect("temp created");
    let temp_gid = topo1.groups[0].id;

    write_message(
        &mut writer1,
        &ClientMessage::GroupAction(GroupActionDto::Create {
            name: "Saved".to_owned(),
            default_directory: Some(group_dir.to_string_lossy().into_owned()),
            persistent: true,
        }),
    )
    .expect("create saved");
    let topo1 = wait_for_topology_match(&rx1, Duration::from_secs(5), |t| t.groups.len() == 2)
        .expect("saved created");
    let saved_gid = topo1.groups[1].id;

    write_message(
        &mut writer1,
        &ClientMessage::TabAction(TabActionDto::NewInGroup(temp_gid)),
    )
    .expect("tab in temp");
    write_message(
        &mut writer1,
        &ClientMessage::TabAction(TabActionDto::NewInGroup(saved_gid)),
    )
    .expect("tab in saved");
    let _ = wait_for_topology_match(&rx1, Duration::from_secs(5), |t| t.tabs.len() == 3)
        .expect("tabs opened");

    write_message(
        &mut writer1,
        &ClientMessage::GroupAction(GroupActionDto::SetCollapsed {
            group_id: saved_gid,
            collapsed: true,
        }),
    )
    .expect("collapse saved");
    let _ = wait_for_topology_match(&rx1, Duration::from_secs(5), |t| t.groups[1].collapsed)
        .expect("saved collapsed");

    write_message(&mut writer1, &ClientMessage::QuitServer).expect("quit 1");
    writer1.close();
    drop(writer1);
    drop(rx1);
    server1.join().expect("server 1 shutdown");

    assert_eq!(std::fs::read(&config_path).unwrap(), initial_config);
    assert!(
        harbor_config::tab_groups_path_in_dir(temp.path(), restart_ep.instance_key.as_deref())
            .is_file()
    );

    // Second server run: Saved restores as empty group with collapsed=true; Temp is absent; no shells auto-relaunch.
    let pipe2 = unique_pipe("persist-restart-2");
    let server2 = spawn_server_in_process(ServerOptions {
        instance_override: Some(restart_instance.clone()),
        pipe_override: Some(pipe2.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .expect("spawn server 2");
    let (rx2, mut writer2, topo2) = attach_with_snapshot(&pipe2);

    assert_eq!(topo2.groups.len(), 1);
    assert_eq!(topo2.groups[0].id, saved_gid);
    assert_eq!(topo2.groups[0].name, "Saved");
    assert_eq!(
        topo2.groups[0].default_directory.as_deref(),
        Some(group_dir.to_string_lossy().as_ref())
    );
    assert!(topo2.groups[0].collapsed);
    assert!(topo2.groups[0].persistent);
    assert_eq!(topo2.tabs.len(), 1, "only the attach default tab may exist");
    assert_eq!(topo2.tabs[0].group_id, None);

    // Open a tab in Saved, then toggle persistent off: live group and tab stay open,
    // while tab-groups.json drops Saved so a third restart does not restore it.
    write_message(
        &mut writer2,
        &ClientMessage::TabAction(TabActionDto::NewInGroup(saved_gid)),
    )
    .expect("open tab in restored saved");
    let _ = wait_for_topology_match(&rx2, Duration::from_secs(5), |t| t.tabs.len() == 2)
        .expect("tab in saved");

    write_message(
        &mut writer2,
        &ClientMessage::GroupAction(GroupActionDto::SetPersistent {
            group_id: saved_gid,
            persistent: false,
        }),
    )
    .expect("toggle persistent off");
    let topo2_after =
        wait_for_topology_match(&rx2, Duration::from_secs(5), |t| !t.groups[0].persistent)
            .expect("persistent toggled off");
    assert_eq!(topo2_after.groups.len(), 1);
    assert_eq!(topo2_after.tabs.len(), 2);

    write_message(&mut writer2, &ClientMessage::QuitServer).expect("quit 2");
    writer2.close();
    drop(writer2);
    drop(rx2);
    server2.join().expect("server 2 shutdown");

    // Third server run: Saved is gone.
    let pipe3 = unique_pipe("persist-restart-3");
    let server3 = spawn_server_in_process(ServerOptions {
        instance_override: Some(restart_instance),
        pipe_override: Some(pipe3.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .expect("spawn server 3");
    let (rx3, mut writer3, topo3) = attach_with_snapshot(&pipe3);
    assert!(topo3.groups.is_empty());
    assert_eq!(std::fs::read(&config_path).unwrap(), initial_config);

    write_message(&mut writer3, &ClientMessage::QuitServer).expect("quit 3");
    writer3.close();
    drop(writer3);
    drop(rx3);
    server3.join().expect("server 3 shutdown");
}

#[test]
fn workspace_restore_opt_out_ignores_saved_state_file() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "[workspace]\nrestore_session = false\n").unwrap();
    let instance = format!("ws-optout-{}", std::process::id());
    let ep = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&instance), None);
    let state_path =
        harbor_config::workspace_state_path_in_dir(temp.path(), ep.instance_key.as_deref());
    std::fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    std::fs::write(
        &state_path,
        r#"{
  "version": 1,
  "groups": [],
  "rail_order": [{ "type": "tab", "id": 1 }, { "type": "tab", "id": 2 }],
  "tabs": [
    { "id": 1, "group_id": null, "focused_pane": 1, "maximized_pane": null, "tree": { "type": "leaf", "pane_id": 1 }, "panes": [{ "id": 1, "profile_id": null, "cwd": null }] },
    { "id": 2, "group_id": null, "focused_pane": 2, "maximized_pane": null, "tree": { "type": "leaf", "pane_id": 2 }, "panes": [{ "id": 2, "profile_id": null, "cwd": null }] }
  ],
  "active_tab": 2
}"#,
    )
    .unwrap();

    let pipe = unique_pipe("ws-optout");
    let server = spawn_server_in_process(ServerOptions {
        instance_override: Some(instance),
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();
    let (rx, mut writer, topo) = attach_with_snapshot(&pipe);
    assert_eq!(topo.tabs.len(), 1);
    write_message(&mut writer, &ClientMessage::QuitServer).unwrap();
    writer.close();
    drop(writer);
    drop(rx);
    server.join().unwrap();
}

#[test]
fn workspace_restore_hot_reattach_vs_cold_restart_and_empty_snapshot() {
    use harbor_ipc::protocol::SplitAxisDto;
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    let work_dir = temp.path().join("proj");
    std::fs::create_dir_all(&work_dir).unwrap();
    std::fs::write(
        &config_path,
        format!(
            "[workspace]\nrestore_session = true\n\n[profiles.custom]\nname = \"Custom\"\nprogram = \"cmd.exe\"\ndirectory = {:?}\n",
            work_dir.to_string_lossy()
        ),
    )
    .unwrap();
    let instance = format!("ws-lifecycle-{}", std::process::id());
    let ep = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&instance), None);
    let state_path =
        harbor_config::workspace_state_path_in_dir(temp.path(), ep.instance_key.as_deref());

    let pipe1 = unique_pipe("ws-life-1");
    let server1 = spawn_server_in_process(ServerOptions {
        instance_override: Some(instance.clone()),
        pipe_override: Some(pipe1.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .unwrap();
    let (rx1, mut writer1, topo1) = attach_with_snapshot(&pipe1);
    assert_eq!(topo1.tabs.len(), 1);
    let PaneNodeDto::Leaf {
        session_id: initial_sid,
        ..
    } = topo1.tabs[0].tree
    else {
        panic!("expected leaf");
    };

    // Detach and hot-reattach while server stays alive: same live session ID preserved.
    write_message(&mut writer1, &ClientMessage::Detach).unwrap();
    writer1.close();
    drop(writer1);
    drop(rx1);
    let _ = wait_for_status(&pipe1, Duration::from_secs(3), |s| !s.attached);

    let (rx1b, mut writer1b, topo1b) = attach_with_snapshot(&pipe1);
    let PaneNodeDto::Leaf {
        session_id: reattach_sid,
        ..
    } = topo1b.tabs[0].tree
    else {
        panic!("expected leaf");
    };
    assert_eq!(reattach_sid, initial_sid);

    // Create a persistent group, a temp group with a tab, and a split with broadcast_input enabled.
    write_message(
        &mut writer1b,
        &ClientMessage::GroupAction(harbor_ipc::protocol::GroupActionDto::Create {
            name: "SavedGroup".to_owned(),
            default_directory: None,
            persistent: true,
        }),
    )
    .unwrap();
    let t =
        wait_for_topology_match(&rx1b, Duration::from_secs(5), |t| t.groups.len() == 1).unwrap();
    let saved_gid = t.groups[0].id;

    write_message(
        &mut writer1b,
        &ClientMessage::GroupAction(harbor_ipc::protocol::GroupActionDto::Create {
            name: "TempGroup".to_owned(),
            default_directory: None,
            persistent: false,
        }),
    )
    .unwrap();
    let t =
        wait_for_topology_match(&rx1b, Duration::from_secs(5), |t| t.groups.len() == 2).unwrap();
    let temp_gid = t.groups[1].id;

    write_message(
        &mut writer1b,
        &ClientMessage::LaunchProfile {
            profile_id: "custom".to_owned(),
            in_new_tab: true,
            source_session: None,
            target_group: Some(temp_gid),
        },
    )
    .unwrap();
    let _ = wait_for_topology_match(&rx1b, Duration::from_secs(5), |t| t.tabs.len() == 2).unwrap();

    write_message(
        &mut writer1b,
        &ClientMessage::PaneAction(PaneActionDto::SplitHorizontal),
    )
    .unwrap();
    let _ = wait_for_topology_match(&rx1b, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .any(|tab| matches!(tab.tree, PaneNodeDto::Split { .. }))
    })
    .unwrap();
    write_message(
        &mut writer1b,
        &ClientMessage::PaneAction(PaneActionDto::SetSplitRatio {
            path: Vec::new(),
            ratio: 0.35,
        }),
    )
    .unwrap();
    write_message(
        &mut writer1b,
        &ClientMessage::PaneAction(PaneActionDto::ToggleBroadcastInput),
    )
    .unwrap();
    let t_before = wait_for_topology_match(&rx1b, Duration::from_secs(5), |t| {
        t.tabs.iter().any(|tab| {
            tab.broadcast_input
                && matches!(
                    tab.tree,
                    PaneNodeDto::Split {
                        axis: SplitAxisDto::Horizontal,
                        ratio,
                        ..
                    } if (ratio - 0.35).abs() < 1e-3
                )
        })
    })
    .unwrap();
    let expected_active = t_before.active_tab;

    write_message(&mut writer1b, &ClientMessage::QuitServer).unwrap();
    writer1b.close();
    drop(writer1b);
    drop(rx1b);
    server1.join().unwrap();
    assert!(state_path.is_file());

    // Cold-start server2: restores groups without duplicating SavedGroup, temp group with tab,
    // split tree + ratio, active tab, and resets broadcast_input = false.
    let pipe2 = unique_pipe("ws-life-2");
    let server2 = spawn_server_in_process(ServerOptions {
        instance_override: Some(instance.clone()),
        pipe_override: Some(pipe2.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .unwrap();
    let (rx2, mut writer2, topo2) = attach_with_snapshot(&pipe2);
    assert_eq!(topo2.groups.len(), 2);
    assert_eq!(topo2.groups.iter().filter(|g| g.id == saved_gid).count(), 1);
    assert!(
        topo2
            .groups
            .iter()
            .any(|g| g.id == temp_gid && !g.persistent)
    );
    assert_eq!(topo2.tabs.len(), 2);
    assert_eq!(topo2.active_tab, expected_active);
    let restored_split = topo2
        .tabs
        .iter()
        .find(|t| t.group_id == Some(temp_gid))
        .unwrap();
    assert!(!restored_split.broadcast_input);
    assert!(matches!(
        restored_split.tree,
        PaneNodeDto::Split {
            axis: SplitAxisDto::Horizontal,
            ratio,
            ..
        } if (ratio - 0.35).abs() < 1e-3
    ));

    // Close every tab -> empty snapshot written -> next cold start opens a single fresh default tab.
    let tab_ids: Vec<_> = topo2.tabs.iter().map(|t| t.id).collect();
    for tid in tab_ids {
        write_message(
            &mut writer2,
            &ClientMessage::TabAction(TabActionDto::Close(tid)),
        )
        .unwrap();
    }
    let _ = wait_for_status(&pipe2, Duration::from_secs(5), |s| s.tab_count == 0);
    drop(writer2);
    drop(rx2);
    server2.join().unwrap();

    let pipe3 = unique_pipe("ws-life-3");
    let server3 = spawn_server_in_process(ServerOptions {
        instance_override: Some(instance),
        pipe_override: Some(pipe3.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();
    let (rx3, mut writer3, topo3) = attach_with_snapshot(&pipe3);
    assert_eq!(topo3.tabs.len(), 1);
    write_message(&mut writer3, &ClientMessage::QuitServer).unwrap();
    writer3.close();
    drop(writer3);
    drop(rx3);
    server3.join().unwrap();
}

#[test]
fn workspace_restore_missing_profile_emits_notice_and_isolates_instances() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "[workspace]\nrestore_session = true\n").unwrap();

    let inst_a = format!("ws-iso-a-{}", std::process::id());
    let inst_b = format!("ws-iso-b-{}", std::process::id());
    let ep_a = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&inst_a), None);
    let ep_b = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&inst_b), None);
    let state_a =
        harbor_config::workspace_state_path_in_dir(temp.path(), ep_a.instance_key.as_deref());
    let state_b =
        harbor_config::workspace_state_path_in_dir(temp.path(), ep_b.instance_key.as_deref());
    assert_ne!(state_a, state_b);

    std::fs::create_dir_all(state_a.parent().unwrap()).unwrap();
    std::fs::write(
        &state_a,
        r#"{
  "version": 1,
  "groups": [],
  "rail_order": [{ "type": "tab", "id": 1 }],
  "tabs": [{
    "id": 1,
    "group_id": null,
    "focused_pane": 1,
    "maximized_pane": null,
    "tree": { "type": "leaf", "pane_id": 1 },
    "panes": [{
      "id": 1,
      "profile_id": "missing-prof",
      "cwd": "Z:\\definitely-does-not-exist-harbor",
      "resume": { "protocol": 7577 }
    }]
  }],
  "active_tab": 1
}"#,
    )
    .unwrap();

    let pipe_a = unique_pipe("ws-iso-a");
    let server_a = spawn_server_in_process(ServerOptions {
        instance_override: Some(inst_a),
        pipe_override: Some(pipe_a.clone()),
        enable_tray: false,
        config_path_override: Some(config_path.clone()),
    })
    .unwrap();
    let (rx_a, mut writer_a, topo_a) = attach_with_snapshot(&pipe_a);
    assert_eq!(topo_a.tabs.len(), 1);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_notice = false;
    while Instant::now() < deadline {
        match rx_a.recv_timeout(Duration::from_millis(200)) {
            Ok(ServerMessage::HostEffect(HostEffectDto::Notice {
                is_error: false,
                message,
            })) if message.contains("missing-prof") => {
                saw_notice = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    assert!(saw_notice, "expected non-blocking missing-profile notice");

    write_message(&mut writer_a, &ClientMessage::QuitServer).unwrap();
    writer_a.close();
    drop(writer_a);
    drop(rx_a);
    server_a.join().unwrap();

    // Instance B is completely unaffected by Instance A's state file.
    assert!(!state_b.exists());
    let pipe_b = unique_pipe("ws-iso-b");
    let server_b = spawn_server_in_process(ServerOptions {
        instance_override: Some(inst_b),
        pipe_override: Some(pipe_b.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();
    let (rx_b, mut writer_b, topo_b) = attach_with_snapshot(&pipe_b);
    assert_eq!(topo_b.tabs.len(), 1);
    write_message(&mut writer_b, &ClientMessage::QuitServer).unwrap();
    writer_b.close();
    drop(writer_b);
    drop(rx_b);
    server_b.join().unwrap();
    assert!(state_b.is_file());
}

#[test]
fn scratchpad_survives_hot_reattach_and_promotes_or_closes_cleanly() {
    use harbor_ipc::protocol::ScratchpadActionDto;

    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "[workspace]\nrestore_session = true\n").unwrap();
    let instance = format!("sp-rt-{}", std::process::id());
    let pipe = unique_pipe("scratchpad-lifecycle");

    let server = spawn_server_in_process(ServerOptions {
        instance_override: Some(instance),
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();

    let (rx1, mut writer1, topo1) = attach_with_snapshot(&pipe);
    assert!(topo1.scratchpad.is_none());
    assert_eq!(topo1.tabs.len(), 1);

    // Open scratchpad over IPC.
    write_message(
        &mut writer1,
        &ClientMessage::ScratchpadAction(ScratchpadActionDto::EnsureOpen),
    )
    .unwrap();
    let topo_opened =
        wait_for_topology_match(&rx1, Duration::from_secs(5), |t| t.scratchpad.is_some())
            .expect("scratchpad opened");
    let sp_sid = topo_opened.scratchpad.as_ref().unwrap().session_id;
    assert_eq!(topo_opened.tabs.len(), 1);

    // Detach client 1 and hot-reattach client 2: scratchpad SessionIdDto survives.
    write_message(&mut writer1, &ClientMessage::Detach).unwrap();
    writer1.close();
    drop(writer1);
    drop(rx1);

    let (rx2, mut writer2, topo2) = attach_with_snapshot(&pipe);
    assert_eq!(
        topo2.scratchpad.as_ref().map(|s| s.session_id),
        Some(sp_sid)
    );

    // Promote scratchpad to regular tab without changing SessionIdDto.
    write_message(
        &mut writer2,
        &ClientMessage::ScratchpadAction(ScratchpadActionDto::PromoteToTab),
    )
    .unwrap();
    let topo_promoted = wait_for_topology_match(&rx2, Duration::from_secs(5), |t| {
        t.scratchpad.is_none() && t.tabs.len() == 2
    })
    .expect("scratchpad promoted");
    assert_eq!(
        find_focused_session(&topo_promoted),
        Some(sp_sid),
        "promoted tab must retain exact scratchpad SessionIdDto"
    );

    // Open a new scratchpad and explicitly close it.
    write_message(
        &mut writer2,
        &ClientMessage::ScratchpadAction(ScratchpadActionDto::EnsureOpen),
    )
    .unwrap();
    let topo_reopened =
        wait_for_topology_match(&rx2, Duration::from_secs(5), |t| t.scratchpad.is_some())
            .expect("scratchpad reopened");
    assert_ne!(
        topo_reopened.scratchpad.as_ref().unwrap().session_id,
        sp_sid
    );

    write_message(
        &mut writer2,
        &ClientMessage::ScratchpadAction(ScratchpadActionDto::Close),
    )
    .unwrap();
    let topo_closed =
        wait_for_topology_match(&rx2, Duration::from_secs(5), |t| t.scratchpad.is_none())
            .expect("scratchpad closed");
    assert_eq!(topo_closed.tabs.len(), 2);

    write_message(&mut writer2, &ClientMessage::QuitServer).unwrap();
    writer2.close();
    drop(writer2);
    drop(rx2);
    server.join().unwrap();
}

#[test]
fn multi_pane_resize_burst_converges_all_panes_without_dropped_updates() {
    use std::collections::HashMap;

    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let pipe = unique_pipe("multi-pane-resize-burst");

    let server = spawn_server_in_process(ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();

    let (rx, mut writer, topo1) = attach_with_snapshot(&pipe);
    let tab1_id = topo1.tabs[0].id;
    let focused_sid = find_focused_session(&topo1).expect("tab 1 focused session");

    // Create a background tab (tab 2), then switch back to tab 1 and split vertically.
    write_message(&mut writer, &ClientMessage::TabAction(TabActionDto::New)).unwrap();
    let topo2 = wait_for_topology_match(&rx, Duration::from_secs(5), |t| t.tabs.len() == 2)
        .expect("tab 2 created");
    let bg_sid = find_focused_session(&topo2).expect("tab 2 session");

    write_message(
        &mut writer,
        &ClientMessage::TabAction(TabActionDto::Activate(tab1_id)),
    )
    .unwrap();
    wait_for_topology_match(&rx, Duration::from_secs(5), |t| {
        t.active_tab == Some(tab1_id)
    })
    .expect("tab 1 reactivated");

    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::SplitVertical),
    )
    .unwrap();
    let topo3 = wait_for_topology_match(&rx, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .find(|tab| tab.id == tab1_id)
            .is_some_and(|tab| tab.panes_len_or_walk() == 2)
    })
    .expect("tab 1 split into 2 panes");
    let secondary_sid = find_focused_session(&topo3).expect("split pane focused");
    assert_ne!(secondary_sid, focused_sid);
    // Focus original first pane so focused_sid is Tier 1 and secondary_sid is Tier 2.
    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::Previous),
    )
    .unwrap();
    wait_for_topology_match(&rx, Duration::from_secs(5), |t| {
        find_focused_session(t) == Some(focused_sid)
    })
    .expect("focus returned to first pane");

    let mut projections: HashMap<SessionIdDto, harbor_terminal::TerminalProjection> =
        HashMap::new();
    for sid in [focused_sid, secondary_sid, bg_sid] {
        write_message(
            &mut writer,
            &ClientMessage::RequestFullSync { session_id: sid },
        )
        .unwrap();
    }
    let sync_deadline = Instant::now() + Duration::from_secs(5);
    while projections.len() < 3 {
        let remaining = sync_deadline
            .checked_duration_since(Instant::now())
            .expect("timed out syncing initial projections");
        if let ServerMessage::TerminalUpdate {
            session_id,
            update_id,
            projection,
        } = rx.recv_timeout(remaining).expect("read sync update")
        {
            if !projections.contains_key(&session_id)
                && !matches!(
                    projection.cells,
                    harbor_ipc::protocol::ProjectionCellsDto::Full(_)
                )
            {
                continue;
            }
            let prev = projections.get(&session_id).map(|p| p.snapshot.as_ref());
            let (proj, _) =
                TerminalProjectionDto::into_projection(projection, prev, Instant::now())
                    .expect("decode initial projection");
            projections.insert(session_id, proj);
            let _ = write_message(
                &mut writer,
                &ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                },
            );
        }
    }

    // Burst overlapping targets in reverse priority order; final targets must all converge.
    let burst_steps = [
        ((16, 48), (16, 44), (16, 50)),
        ((28, 110), (28, 96), (28, 84)),
        ((20, 62), (20, 58), (20, 66)),
        ((22, 92), (22, 64), (22, 70)),
    ];
    for ((fr, fc), (sr, sc), (br, bc)) in burst_steps {
        write_message(
            &mut writer,
            &ClientMessage::ResizePanes(vec![
                PaneResizeDto {
                    session_id: bg_sid,
                    rows: br,
                    cols: bc,
                },
                PaneResizeDto {
                    session_id: secondary_sid,
                    rows: sr,
                    cols: sc,
                },
                PaneResizeDto {
                    session_id: focused_sid,
                    rows: fr,
                    cols: fc,
                },
            ]),
        )
        .unwrap();
    }

    let targets: HashMap<SessionIdDto, (usize, usize)> = HashMap::from([
        (focused_sid, (22, 92)),
        (secondary_sid, (22, 64)),
        (bg_sid, (22, 70)),
    ]);

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut converged: HashMap<SessionIdDto, (usize, usize)> = HashMap::new();
    while converged.len() < targets.len() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for multi-pane resize convergence");
        if let ServerMessage::TerminalUpdate {
            session_id,
            update_id,
            projection,
        } = rx.recv_timeout(remaining).expect("read update")
        {
            let prev = projections.get(&session_id).map(|p| p.snapshot.as_ref());
            let (next, _) =
                TerminalProjectionDto::into_projection(projection, prev, Instant::now())
                    .expect("projection must reconstruct cleanly during resize burst");
            let size = (next.snapshot.rows, next.snapshot.cols);
            projections.insert(session_id, next);
            let _ = write_message(
                &mut writer,
                &ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                },
            );
            if targets.get(&session_id) == Some(&size) {
                converged.insert(session_id, size);
            }
        }
    }

    // Confirm no superseded intermediate size overwrites final dimensions.
    let settle_deadline = Instant::now() + Duration::from_millis(250);
    while let Some(remaining) = settle_deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(remaining) {
            Ok(ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            }) => {
                let prev = projections.get(&session_id).map(|p| p.snapshot.as_ref());
                let (next, _) =
                    TerminalProjectionDto::into_projection(projection, prev, Instant::now())
                        .expect("settle projection must decode cleanly");
                let size = (next.snapshot.rows, next.snapshot.cols);
                projections.insert(session_id, next);
                let _ = write_message(
                    &mut writer,
                    &ClientMessage::AcknowledgeUpdate {
                        session_id,
                        update_id,
                    },
                );
                if let Some(&expected) = targets.get(&session_id) {
                    assert_eq!(
                        size, expected,
                        "superseded resize target must not overwrite final geometry for {session_id:?}"
                    );
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    write_message(&mut writer, &ClientMessage::QuitServer).unwrap();
    writer.close();
    drop(writer);
    drop(rx);
    server.join().unwrap();
}

#[test]
fn multi_pane_resize_storm_with_concurrent_pty_output_preserves_order_and_intent() {
    use std::collections::HashMap;

    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    std::fs::write(&config_path, "").unwrap();
    let pipe = unique_pipe("multi-pane-resize-storm");

    let server = spawn_server_in_process(ServerOptions {
        instance_override: None,
        pipe_override: Some(pipe.clone()),
        enable_tray: false,
        config_path_override: Some(config_path),
    })
    .unwrap();

    let (rx, mut writer, topo1) = attach_with_snapshot(&pipe);
    let p1 = find_focused_session(&topo1).expect("pane 1");
    write_message(
        &mut writer,
        &ClientMessage::PaneAction(PaneActionDto::SplitVertical),
    )
    .unwrap();
    let topo2 = wait_for_topology_match(&rx, Duration::from_secs(5), |t| {
        t.tabs
            .first()
            .is_some_and(|tab| tab.panes_len_or_walk() == 2)
    })
    .expect("split into 2 panes");
    let p2 = find_focused_session(&topo2).expect("pane 2");
    assert_ne!(p1, p2);

    let mut projections: HashMap<SessionIdDto, harbor_terminal::TerminalProjection> =
        HashMap::new();
    for sid in [p1, p2] {
        write_message(
            &mut writer,
            &ClientMessage::RequestFullSync { session_id: sid },
        )
        .unwrap();
    }
    let sync_deadline = Instant::now() + Duration::from_secs(5);
    while projections.len() < 2 {
        let remaining = sync_deadline
            .checked_duration_since(Instant::now())
            .expect("sync initial projections");
        if let ServerMessage::TerminalUpdate {
            session_id,
            update_id,
            projection,
        } = rx.recv_timeout(remaining).expect("read sync update")
        {
            if !projections.contains_key(&session_id)
                && !matches!(
                    projection.cells,
                    harbor_ipc::protocol::ProjectionCellsDto::Full(_)
                )
            {
                continue;
            }
            let prev = projections.get(&session_id).map(|p| p.snapshot.as_ref());
            let (proj, _) =
                TerminalProjectionDto::into_projection(projection, prev, Instant::now())
                    .expect("decode initial projection");
            projections.insert(session_id, proj);
            let _ = write_message(
                &mut writer,
                &ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                },
            );
        }
    }

    let initial_p1 = (
        projections[&p1].snapshot.rows,
        projections[&p1].snapshot.cols,
    );
    // Start continuous PTY output on p1 while driving overlapping resize targets (including returning to initial).
    send_line(
        &mut writer,
        p1,
        "1..20 | ForEach-Object { Write-Output ('BURST_' + $_.ToString('00')) }; Write-Output 'STORM_DONE'",
    );
    for (r1, c1, r2, c2) in [
        (14, 42, 14, 40),
        (26, 98, 26, 80),
        (initial_p1.0, initial_p1.1, 20, 60),
        (16, 54, 16, 46),
        (18, 74, 18, 52),
    ] {
        write_message(
            &mut writer,
            &ClientMessage::ResizePanes(vec![
                PaneResizeDto {
                    session_id: p1,
                    rows: r1,
                    cols: c1,
                },
                PaneResizeDto {
                    session_id: p2,
                    rows: r2,
                    cols: c2,
                },
            ]),
        )
        .unwrap();
    }

    let mut saw_done = false;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let p1_ok = projections
            .get(&p1)
            .is_some_and(|p| (p.snapshot.rows, p.snapshot.cols) == (18, 74));
        let p2_ok = projections
            .get(&p2)
            .is_some_and(|p| (p.snapshot.rows, p.snapshot.cols) == (18, 52));
        if saw_done && p1_ok && p2_ok {
            break;
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or_else(|| {
                panic!(
                    "timed out waiting for storm convergence: saw_done={saw_done}, p1={:?}, p2={:?}",
                    projections.get(&p1).map(|p| (p.snapshot.rows, p.snapshot.cols)),
                    projections.get(&p2).map(|p| (p.snapshot.rows, p.snapshot.cols)),
                )
            });
        if let ServerMessage::TerminalUpdate {
            session_id,
            update_id,
            projection,
        } = rx.recv_timeout(remaining).expect("read storm update")
        {
            let prev = projections.get(&session_id).map(|p| p.snapshot.as_ref());
            let (next, _) =
                TerminalProjectionDto::into_projection(projection, prev, Instant::now())
                    .expect("barrier/geometry ordering must prevent projection delta mismatch");
            if session_id == p1 && snapshot_text(&next).contains("STORM_DONE") {
                saw_done = true;
            }
            projections.insert(session_id, next);
            let _ = write_message(
                &mut writer,
                &ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                },
            );
        }
    }

    write_message(&mut writer, &ClientMessage::QuitServer).unwrap();
    writer.close();
    drop(writer);
    drop(rx);
    server.join().unwrap();
}

trait TabSummaryTestExt {
    fn panes_len_or_walk(&self) -> usize;
}

impl TabSummaryTestExt for harbor_ipc::protocol::TabSummaryDto {
    fn panes_len_or_walk(&self) -> usize {
        fn count(node: &PaneNodeDto) -> usize {
            match node {
                PaneNodeDto::Leaf { .. } => 1,
                PaneNodeDto::Split { first, second, .. } => count(first) + count(second),
            }
        }
        count(&self.tree)
    }
}
