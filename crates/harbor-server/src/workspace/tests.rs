use std::time::Instant;

use harbor_ipc::protocol::{
    GroupActionDto, PaneActionDto, PaneResizeDto, RailItemDto, SplitAxisDto, TabActionDto,
};
use harbor_terminal::events::TerminalOutputEvent;

use super::pane_tree::PaneTree;
use super::*;

fn canonical_dos_path(path: &std::path::Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).expect("canonicalize test path");
    let raw = canonical.to_string_lossy();
    PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(&raw))
}

fn test_workspace_with_headless_session() -> (ServerWorkspace, SessionIdDto) {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let sid = SessionIdDto(42);
    let tab_id = TabIdDto(1);
    let pane_id = PaneIdDto(1);
    let term = Terminal::new_headless(8, 20);
    ws.sessions.insert(
        sid,
        ServerSession {
            id: sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: term,
            title: "pwsh".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology.tabs.push(ServerTab {
        id: tab_id,
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: pane_id,
        maximized_pane: None,
        broadcast_input: false,
        tree: PaneTree::Leaf {
            pane_id,
            session_id: sid,
        },
        panes: vec![ServerPane {
            id: pane_id,
            session_id: sid,
        }],
    });
    ws.topology.rail_order.push(RailItemDto::Tab(tab_id));
    ws.topology.active_tab = Some(tab_id);
    (ws, sid)
}

#[test]
fn incremental_image_sync_reattach_resync_and_stale_session_rejection() {
    let (mut ws, sid) = test_workspace_with_headless_session();

    // Feed a Kitty graphics image transmit + display into the server session.
    ws.sessions
        .get_mut(&sid)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b_Ga=T,i=9,f=32,s=1,v=1,c=2,r=2;AQIDBA==\x1b\\");

    // Initial incremental sync emits TerminalImageData once; second poll emits nothing.
    let initial = ws.collect_all_image_sync_messages();
    assert_eq!(initial.len(), 1);
    assert!(matches!(
        &initial[0],
        ServerMessage::TerminalImageData {
            session_id,
            image_id: 9,
            image,
            ..
        } if *session_id == sid && image.width == 1 && image.height == 1 && image.rgba == [1, 2, 3, 4]
    ));
    assert!(ws.collect_all_image_sync_messages().is_empty());

    // Simulate client detach -> reset_client_image_sync -> reattach -> surviving image resyncs.
    ws.reset_client_image_sync();
    let resync = ws.collect_all_image_sync_messages();
    assert_eq!(resync.len(), 1);
    assert!(matches!(
        &resync[0],
        ServerMessage::TerminalImageData {
            session_id,
            image_id: 9,
            ..
        } if *session_id == sid
    ));

    // On-demand request succeeds for live session and rejects stale session IDs.
    assert!(ws.handle_request_image_data(sid, 9, 1).is_some());
    assert!(
        ws.handle_request_image_data(SessionIdDto(999), 9, 1)
            .is_none()
    );

    // Deleting with free_data emits TerminalImageEvict.
    ws.sessions
        .get_mut(&sid)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b_Ga=d,d=I,i=9\x1b\\");
    let evict = ws.collect_all_image_sync_messages();
    assert_eq!(
        evict,
        vec![ServerMessage::TerminalImageEvict {
            session_id: sid,
            image_ids: vec![9],
        }]
    );

    // Removing the pane retires the session and rejects subsequent image requests.
    let (removed, last_closed) = ws.remove_session_pane(sid);
    assert!(removed && last_closed);
    assert!(ws.handle_request_image_data(sid, 9, 1).is_none());
}

#[test]
fn resize_panes_emits_full_projection_after_acknowledged_snapshot() {
    use harbor_ipc::protocol::ProjectionCellsDto;

    let (mut ws, sid) = test_workspace_with_headless_session();
    ws.sessions
        .get_mut(&sid)
        .unwrap()
        .terminal
        .use_host_resize_scheduling();
    let now = Instant::now();
    ws.sessions
        .get_mut(&sid)
        .unwrap()
        .terminal
        .put_str("hello world across width");

    let ServerMessage::WorkspaceSnapshot { mut sessions, .. } = ws.build_workspace_snapshot(now)
    else {
        panic!("expected workspace snapshot");
    };
    let initial = sessions.remove(0);
    ws.acknowledge_update(sid, initial.update_id);
    let (mut current_proj, _) = initial.projection.into_projection(None, now).unwrap();

    for cols in [12, 30, 20] {
        ws.resize_panes(vec![PaneResizeDto {
            session_id: sid,
            rows: 8,
            cols,
        }]);
        assert_eq!(
            ws.sessions.get(&sid).unwrap().size.cols,
            current_proj.snapshot.cols
        );

        let msgs = ws.poll_pending_resizes(true, now);
        assert_eq!(msgs.len(), 1);
        let ServerMessage::TerminalUpdate {
            session_id,
            update_id,
            projection,
        } = msgs.into_iter().next().unwrap()
        else {
            panic!("expected terminal update");
        };
        assert_eq!(session_id, sid);
        assert!(matches!(projection.cells, ProjectionCellsDto::Full(_)));
        let (next_proj, _) = projection
            .into_projection(Some(&current_proj.snapshot), now)
            .expect("resize projection must apply cleanly without delta mismatch");
        assert_eq!(next_proj.snapshot.cols, cols);
        assert_eq!(ws.sessions.get(&sid).unwrap().size.cols, cols);
        ws.acknowledge_update(sid, update_id);
        current_proj = next_proj;
    }
}

#[test]
fn split_command_prioritizes_active_pane_cwd_over_shell_and_group_directory_and_rejects_untrusted()
{
    let temp = tempfile::tempdir().expect("tempdir");
    let osc7_dir = temp.path().join("split_osc7_target");
    let osc99_dir = temp.path().join("split osc99;target");
    let group_dir = temp.path().join("group_dir");
    let configured_dir = temp.path().join("configured_dir");
    std::fs::create_dir_all(&osc7_dir).expect("create osc7 dir");
    std::fs::create_dir_all(&osc99_dir).expect("create osc99 dir");
    std::fs::create_dir_all(&group_dir).expect("create group dir");
    std::fs::create_dir_all(&configured_dir).expect("create configured dir");

    let valid_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );

    let (mut ws, sid) = test_workspace_with_headless_session();

    // Feed valid local OSC 7 metadata into the source session.
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.put_str(&format!("\x1b]7;{valid_uri}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    // With [shell].directory unset, SplitPane inherits validated local OSC 7 directory,
    // while ungrouped NewTab (default_shell_command / shell_command_for_group(None)) uses ~.
    let default_dir = harbor_config::default_launch_directory().unwrap();
    let (split_cmd, pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(split_cmd.directory, Some(canonical_dos_path(&osc7_dir)));
    assert!(pinned.is_some());
    assert_eq!(
        ws.default_shell_command().directory.as_deref(),
        Some(default_dir.as_path())
    );

    // Even when [shell].directory AND owning group.default_directory are configured,
    // SplitPane still prioritizes the active pane's validated local CWD.
    ws.settings.shell.directory = Some(configured_dir.clone());
    ws.execute_group_action(GroupActionDto::Create {
        name: "Repo".to_owned(),
        default_directory: Some(group_dir.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(GroupIdDto(1)),
        index: None,
    })
    .unwrap();
    let (override_cmd, override_pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(override_cmd.directory, Some(canonical_dos_path(&osc7_dir)));
    assert!(override_pinned.is_some());

    // Quoted OSC 9;9 with space and semicolon overrides prior OSC 7 and still beats config/group.
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        let osc99_raw = osc99_dir.to_string_lossy();
        session
            .terminal
            .put_str(&format!("\x1b]9;9;\"{osc99_raw}\"\x1b\\"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }
    let (osc99_cmd, osc99_pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(osc99_cmd.directory, Some(canonical_dos_path(&osc99_dir)));
    assert!(osc99_pinned.is_some());

    // Ungrouped NewTab still ignores active CWD and keeps [shell].directory.
    let (new_ungrouped_cmd, new_ungrouped_pinned) = ws.shell_command_for_group(None).unwrap();
    assert_eq!(
        new_ungrouped_cmd.directory.as_deref(),
        Some(configured_dir.as_path())
    );
    assert!(new_ungrouped_pinned.is_none());

    // When CWD is absent/untrusted, SplitPane falls back to owning group.default_directory.
    for bad_seq in [
        "\x1b]7;file://remote-host/C:/Windows\x07",
        "\x1b]7;file://127.0.0.1/C:/Windows\x07",
        "\x1b]7;file:////remote-host/share\x07",
        "\x1b]7;file:///C:/../Windows\x07",
        "\x1b]7;file:///C:/%5C%5Cremote/share\x07",
        "\x1b]7;file:///C:/harbor-nonexistent-osc7-dir-99999\x07",
        "\x1b]9;9;\\\\remote-host\\share\x07",
        "\x1b]9;9;relative\\path\x07",
        "\x1b]9;9;C:\\harbor-nonexistent-osc99-dir-99999\x07",
    ] {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.working_directory = None;
        session.terminal.put_str(bad_seq);
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
        let (fallback_cmd, fallback_pinned, _) = ws.resolve_split_command(sid).unwrap();
        assert_eq!(
            fallback_cmd.directory.as_deref(),
            Some(group_dir.as_path()),
            "sequence must not inherit: {bad_seq:?}"
        );
        assert!(
            fallback_pinned.is_none(),
            "sequence must not pin: {bad_seq:?}"
        );
    }

    // Without owning group default_directory, fallback is [shell].directory -> ~.
    ws.execute_group_action(GroupActionDto::Update {
        group_id: GroupIdDto(1),
        name: "Repo".to_owned(),
        default_directory: None,
    })
    .unwrap();
    ws.sessions.get_mut(&sid).unwrap().working_directory = None;
    let (shell_fb, shell_fb_pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(
        shell_fb.directory.as_deref(),
        Some(configured_dir.as_path())
    );
    assert!(shell_fb_pinned.is_none());

    ws.settings.shell.directory = None;
    let (home_fb, home_fb_pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(home_fb.directory.as_deref(), Some(default_dir.as_path()));
    assert!(home_fb_pinned.is_none());

    // Without valid CWD, an invalid/missing owning group default_directory fails visibly.
    let missing_group_dir = temp.path().join("missing-split-group-dir");
    ws.execute_group_action(GroupActionDto::Update {
        group_id: GroupIdDto(1),
        name: "Repo".to_owned(),
        default_directory: Some(missing_group_dir.to_string_lossy().into_owned()),
    })
    .unwrap();
    assert!(ws.resolve_split_command(sid).is_err());
}

#[test]
fn command_workflows_sync_status_across_reattach_and_reject_stale_sessions() {
    let (mut ws, sid) = test_workspace_with_headless_session();
    let now = Instant::now();

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.put_str(
            "\x1b]133;A\x07$ \x1b]133;B\x07echo first\x1b]133;C\x07\r\nfirst-out\r\n\x1b]133;D;0\x07",
        );
        session.terminal.put_str(
            "\x1b]133;A\x07$ \x1b]133;B\x07fail\x1b]133;C\x07\r\nsecond-out\r\n\x1b]133;D;2\x07",
        );
        session.command_status = session.terminal.latest_command_status();
    }

    // Detach/reattach snapshot preserves latest CommandStatus.
    let ServerMessage::WorkspaceSnapshot { topology, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    assert_eq!(
        topology.tabs[0].command_status,
        Some(CommandStatus::Finished(Some(2)))
    );

    // Prompt navigation + CopyCommandOutput target navigated command.
    use harbor_ipc::protocol::SessionActionDto;
    assert!(
        ws.execute_session_action(sid, SessionActionDto::PreviousPrompt, now)
            .update
            .is_some()
    );
    assert!(
        ws.execute_session_action(sid, SessionActionDto::PreviousPrompt, now)
            .update
            .is_some()
    );
    let copied = ws.execute_session_action(sid, SessionActionDto::CopyCommandOutput, now);
    assert!(copied.update.is_some());
    assert_eq!(
        copied.effects,
        vec![HostEffectDto::SetClipboard("first-out".to_owned())]
    );

    // Stale / unknown session IDs are rejected cleanly without side effects.
    let stale = SessionIdDto(999);
    for action in [
        SessionActionDto::PreviousPrompt,
        SessionActionDto::NextPrompt,
        SessionActionDto::PreviousFailedCommand,
        SessionActionDto::NextFailedCommand,
        SessionActionDto::CopyCommandOutput,
        SessionActionDto::OpenOutputInEditor,
    ] {
        let res = ws.execute_session_action(stale, action, now);
        assert!(res.update.is_none());
        assert!(res.effects.is_empty());
    }
}

#[test]
fn scrollbar_marks_and_failed_navigation_sync_across_reattach_and_scratchpad() {
    use harbor_terminal::snapshot::CommandMarkKind;

    let (mut ws, sid) = test_workspace_with_headless_session();
    let now = Instant::now();
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        for i in 0..30 {
            let code = if i == 5 || i == 15 { 1 } else { 0 };
            session.terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07cmd-{i}\x1b]133;C\x07\r\nout-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
    }

    // Reattach snapshot carries bounded pass/fail scrollbar marks.
    let ServerMessage::WorkspaceSnapshot { sessions, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    let marks = &sessions
        .iter()
        .find(|s| s.session_id == sid)
        .unwrap()
        .projection
        .scrollbar_marks;
    assert!(!marks.is_empty());
    assert!(marks.len() <= 256);
    assert_eq!(
        marks
            .iter()
            .filter(|m| m.kind == CommandMarkKind::Fail)
            .count(),
        2
    );

    // Bidirectional failed-command navigation targets the two failures and clamps.
    use harbor_ipc::protocol::SessionActionDto;
    assert!(
        ws.execute_session_action(sid, SessionActionDto::PreviousFailedCommand, now)
            .update
            .is_some()
    );
    assert!(
        ws.execute_session_action(sid, SessionActionDto::PreviousFailedCommand, now)
            .update
            .is_some()
    );
    assert!(
        ws.execute_session_action(sid, SessionActionDto::PreviousFailedCommand, now)
            .update
            .is_none()
    );
    let copied = ws.execute_session_action(sid, SessionActionDto::CopyCommandOutput, now);
    assert_eq!(
        copied.effects,
        vec![HostEffectDto::SetClipboard("out-5".to_owned())]
    );
    assert!(
        ws.execute_session_action(sid, SessionActionDto::NextFailedCommand, now)
            .update
            .is_some()
    );
    assert!(
        ws.execute_session_action(sid, SessionActionDto::NextFailedCommand, now)
            .update
            .is_none()
    );
    let copied = ws.execute_session_action(sid, SessionActionDto::CopyCommandOutput, now);
    assert_eq!(
        copied.effects,
        vec![HostEffectDto::SetClipboard("out-15".to_owned())]
    );

    // Scratchpad session shares the exact same navigation and projection path.
    let sp_sid = SessionIdDto(777);
    insert_io_session(&mut ws, sp_sid, SharedWriter::default());
    {
        let sp_term = &mut ws.sessions.get_mut(&sp_sid).unwrap().terminal;
        for i in 0..30 {
            let code = if i == 2 { 3 } else { 0 };
            sp_term.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07sp-{i}\x1b]133;C\x07\r\nsp-out-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
    }
    ws.topology.scratchpad_session = Some(sp_sid);
    let sp_update = ws
        .execute_session_action(sp_sid, SessionActionDto::PreviousFailedCommand, now)
        .update;
    assert!(sp_update.is_some());
    let sp_copied = ws.execute_session_action(sp_sid, SessionActionDto::CopyCommandOutput, now);
    assert_eq!(
        sp_copied.effects,
        vec![HostEffectDto::SetClipboard("sp-out-2".to_owned())]
    );
    let ServerMessage::WorkspaceSnapshot { sessions, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    let sp_marks = &sessions
        .iter()
        .find(|s| s.session_id == sp_sid)
        .unwrap()
        .projection
        .scrollbar_marks;
    assert!(sp_marks.iter().any(|m| m.kind == CommandMarkKind::Fail));
}

#[test]
fn sticky_prompt_header_syncs_across_reattach_and_scratchpad() {
    let (mut ws, sid) = test_workspace_with_headless_session();
    let now = Instant::now();
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_str("\x1b]133;A\x07$ \x1b]133;B\x07sticky-main\r\n\x1b]133;C\x07");
        for i in 0..40 {
            session.terminal.put_str(&format!("main-out-{i}\r\n"));
        }
        session.terminal.put_str("\x1b]133;D;0\x07");
        session.terminal.command_scroll_up(15);
    }

    let ServerMessage::WorkspaceSnapshot { sessions, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    let main_sticky = sessions
        .iter()
        .find(|s| s.session_id == sid)
        .unwrap()
        .projection
        .sticky_prompt
        .as_ref()
        .expect("main pane sticky prompt");
    let main_row0: String = main_sticky.rows[0].iter().map(|c| c.ch).collect();
    assert!(main_row0.contains("sticky-main"));

    // Scratchpad shares identical sticky header projection sync.
    let sp_sid = SessionIdDto(778);
    insert_io_session(&mut ws, sp_sid, SharedWriter::default());
    {
        let sp_term = &mut ws.sessions.get_mut(&sp_sid).unwrap().terminal;
        sp_term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07sticky-sp\r\n\x1b]133;C\x07");
        for i in 0..40 {
            sp_term.put_str(&format!("sp-out-{i}\r\n"));
        }
        sp_term.put_str("\x1b]133;D;0\x07");
        sp_term.command_scroll_up(15);
    }
    ws.topology.scratchpad_session = Some(sp_sid);
    let ServerMessage::WorkspaceSnapshot { sessions, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    let sp_sticky = sessions
        .iter()
        .find(|s| s.session_id == sp_sid)
        .unwrap()
        .projection
        .sticky_prompt
        .as_ref()
        .expect("scratchpad sticky prompt");
    let sp_row0: String = sp_sticky.rows[0].iter().map(|c| c.ch).collect();
    assert!(sp_row0.contains("sticky-sp"));
}

#[test]
fn open_output_in_editor_extracts_osc133_fallback_notice_and_config_dto() {
    // Empty session emits a non-error Notice rather than launching an empty snapshot.
    use harbor_ipc::protocol::SessionActionDto;
    let (mut ws, sid) = test_workspace_with_headless_session();
    let now = Instant::now();
    assert_eq!(
        ws.execute_session_action(sid, SessionActionDto::OpenOutputInEditor, now)
            .effects,
        vec![HostEffectDto::Notice {
            is_error: false,
            message: "No command output or screen text available to open in editor.".to_owned(),
        }]
    );

    // Non-OSC-133 visible text falls back to viewport capture.
    ws.sessions
        .get_mut(&sid)
        .unwrap()
        .terminal
        .put_str("plain visible output\r\n");
    let fallback_effects = ws
        .execute_session_action(sid, SessionActionDto::OpenOutputInEditor, now)
        .effects;
    assert!(matches!(
        fallback_effects.as_slice(),
        [HostEffectDto::OpenInExternalEditor { text }] if text.contains("plain visible output")
    ));

    // OSC 133 command output takes precedence when present.
    ws.sessions.get_mut(&sid).unwrap().terminal.put_str(
        "\x1b]133;A\x07$ \x1b]133;B\x07echo ok\x1b]133;C\x07\r\nosc-out\r\n\x1b]133;D;0\x07",
    );
    assert_eq!(
        ws.execute_session_action(sid, SessionActionDto::OpenOutputInEditor, now)
            .effects,
        vec![HostEffectDto::OpenInExternalEditor {
            text: "osc-out".to_owned(),
        }]
    );

    // Stale SessionId produces no effect.
    assert!(
        ws.execute_session_action(SessionIdDto(999), SessionActionDto::OpenOutputInEditor, now)
            .effects
            .is_empty()
    );

    // ConfigUpdateDto propagates [editor] across reload.
    let mut next = ws.settings.clone();
    next.editor = Some(harbor_config::EditorSettings {
        program: r"C:\Tools\Code.exe".to_owned(),
        args: vec!["--wait".to_owned()],
    });
    let (dto, _) = ws.apply_settings(
        harbor_config::SettingsLoad {
            settings: next,
            diagnostics: Vec::new(),
        },
        Instant::now(),
    );
    assert_eq!(
        dto.editor,
        Some(harbor_config::EditorSettings {
            program: r"C:\Tools\Code.exe".to_owned(),
            args: vec!["--wait".to_owned()],
        })
    );
}

#[test]
fn profile_launch_precedence_honors_explicit_configured_osc7_and_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let explicit_dir = temp.path().join("explicit");
    let configured_dir = temp.path().join("configured");
    let osc7_dir = temp.path().join("osc7");
    let project_dir = temp.path().join("project");
    std::fs::create_dir_all(&explicit_dir).unwrap();
    std::fs::create_dir_all(&configured_dir).unwrap();
    std::fs::create_dir_all(&osc7_dir).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();

    let (mut ws, sid) = test_workspace_with_headless_session();
    let osc7_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.put_str(&format!("\x1b]7;{osc7_uri}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    // Legacy [shell] overrides must never leak into named profiles (ADR 0106).
    ws.settings.shell.directory = Some(configured_dir.clone());
    ws.settings
        .shell
        .environment
        .insert("SHELL_ONLY".into(), "1".into());

    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("plain").unwrap(),
        harbor_config::SessionProfile {
            name: "Plain".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: vec!["-NoLogo".into()],
                environment: BTreeMap::from([("PROF".into(), "yes".into())]),
                directory: None,
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );
    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("configured").unwrap(),
        harbor_config::SessionProfile {
            name: "Configured".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: Some(configured_dir.clone()),
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );
    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("invalid_dir").unwrap(),
        harbor_config::SessionProfile {
            name: "InvalidDir".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: Some(temp.path().join("missing-profile-dir")),
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );
    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("proj").unwrap(),
        harbor_config::SessionProfile {
            name: "Project".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: None,
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: Some(harbor_config::ProjectRecipe {
                environment: harbor_config::ProjectEnvironment::LocalPwsh,
                directory: project_dir.to_string_lossy().into_owned(),
                agent: None,
            }),
            integration: None,
            exit_behavior: None,
        },
    );

    // 1. Explicit directory wins over configured profile dir and OSC 7.
    let (cmd, pinned) = ws
        .resolve_profile_launch("configured", Some(sid), None, Some(&explicit_dir))
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(explicit_dir.as_path()));
    assert!(pinned.is_none());

    // 2. Configured profile directory wins over OSC 7.
    let (cmd, pinned) = ws
        .resolve_profile_launch("configured", Some(sid), None, None)
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(configured_dir.as_path()));
    assert!(pinned.is_none());

    // 3. Invalid configured directory fails visibly without falling back to OSC 7 or cwd.
    assert!(
        ws.resolve_profile_launch("invalid_dir", Some(sid), None, None)
            .is_err()
    );

    // 4. Plain profile inherits validated local OSC 7 directory and isolates [shell] env.
    let (cmd, pinned) = ws
        .resolve_profile_launch("plain", Some(sid), None, None)
        .unwrap();
    assert_eq!(cmd.directory, Some(canonical_dos_path(&osc7_dir)));
    assert!(pinned.is_some());
    assert!(!cmd.environment.contains_key("SHELL_ONLY"));
    assert_eq!(cmd.environment.get("PROF").map(String::as_str), Some("yes"));

    // 5. Remote/unusable OSC 7 falls back to default_launch_directory (~).
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.working_directory = None;
        session
            .terminal
            .put_str("\x1b]7;file://remote-host/C:/Windows\x07");
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }
    let (cmd, pinned) = ws
        .resolve_profile_launch("plain", Some(sid), None, None)
        .unwrap();
    assert_eq!(
        cmd.directory,
        Some(harbor_config::default_launch_directory().unwrap())
    );
    assert!(pinned.is_none());

    // 6. Project preset uses its saved project directory (never OSC 7 or explicit dir).
    let (cmd, _) = ws
        .resolve_profile_launch("proj", Some(sid), None, None)
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(project_dir.as_path()));
    assert!(
        ws.resolve_profile_launch("proj", Some(sid), None, Some(&explicit_dir))
            .is_err()
    );
}

#[test]
fn quick_save_transaction_preserves_comments_and_rejects_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    let initial = "# User header comment\n[font]\nsize = 15\n";
    std::fs::write(&config_path, initial).unwrap();

    let mut tx = crate::profile_save::SaveTransaction::begin(config_path.clone()).unwrap();
    let profile = harbor_config::SessionProfile {
        name: "My Shell".into(),
        launch: harbor_config::ShellSettings {
            program: Some("pwsh".into()),
            args: vec!["-NoLogo".into()],
            environment: BTreeMap::new(),
            directory: None,
            integration: true,
            exit_behavior: harbor_config::ExitBehavior::Close,
        },
        project: None,
        integration: None,
        exit_behavior: None,
    };

    // External modification blocks commit without clobbering disk content.
    let external = "# User header comment\n# Edited externally\n[font]\nsize = 16\n";
    std::fs::write(&config_path, external).unwrap();
    let err = tx.commit(&profile).unwrap_err();
    assert!(err.contains("changed externally"));
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), external);

    // Refreshing baseline allows conflict-free commit while preserving comments.
    tx.refresh().unwrap();
    let loaded = tx.commit(&profile).unwrap();
    assert!(
        loaded
            .settings
            .profiles
            .values()
            .any(|p| p.name == "My Shell")
    );
    let saved_text = std::fs::read_to_string(&config_path).unwrap();
    assert!(saved_text.contains("# User header comment"));
    assert!(saved_text.contains("# Edited externally"));
    assert!(saved_text.contains("size = 16"));

    // Duplicate preset names are rejected cleanly on a fresh transaction.
    let mut dup_tx = crate::profile_save::SaveTransaction::begin(config_path).unwrap();
    assert!(dup_tx.commit(&profile).is_err());
}

fn add_headless_tab(
    ws: &mut ServerWorkspace,
    group_id: Option<GroupIdDto>,
) -> (TabIdDto, SessionIdDto) {
    let tab_id = ws.topology.alloc_tab_id();
    let pane_id = ws.topology.alloc_pane_id();
    let sid = ws.alloc_session_id();
    ws.sessions.insert(
        sid,
        ServerSession {
            id: sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: format!("tab-{}", tab_id.0),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology.tabs.push(ServerTab {
        id: tab_id,
        group_id,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: pane_id,
        maximized_pane: None,
        broadcast_input: false,
        tree: PaneTree::Leaf {
            pane_id,
            session_id: sid,
        },
        panes: vec![ServerPane {
            id: pane_id,
            session_id: sid,
        }],
    });
    if group_id.is_none() {
        ws.topology.rail_order.push(RailItemDto::Tab(tab_id));
    }
    ws.topology.normalize_tab_order();
    (tab_id, sid)
}

#[test]
fn group_crud_ungrouped_coexistence_empty_retention_and_safe_ungroup_on_delete() {
    let (mut ws, _sid1) = test_workspace_with_headless_session();
    ws.topology.next_tab_id = 2;
    ws.topology.next_pane_id = 2;
    ws.next_session_id = 100;

    // Create two groups with ungrouped tab 1 coexisting.
    assert!(
        ws.execute_group_action(GroupActionDto::Create {
            name: "  Work  ".to_owned(),
            default_directory: Some("  ".to_owned()),
            persistent: false,
        })
        .unwrap()
    );
    assert!(
        ws.execute_group_action(GroupActionDto::Create {
            name: "".to_owned(),
            default_directory: Some("D:\\Code\\harbor".to_owned()),
            persistent: true,
        })
        .unwrap()
    );

    let topo = ws.topology();
    assert_eq!(topo.groups.len(), 2);
    assert_eq!(topo.groups[0].name, "Work");
    assert_eq!(topo.groups[0].default_directory, None);
    assert!(!topo.groups[0].persistent);
    assert_eq!(topo.groups[1].name, "Group 2");
    assert!(topo.groups[1].persistent);
    assert_eq!(
        topo.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Group(GroupIdDto(1)),
            RailItemDto::Group(GroupIdDto(2)),
        ]
    );

    // Update, collapse, and toggle persistent.
    assert!(
        ws.execute_group_action(GroupActionDto::Update {
            group_id: GroupIdDto(1),
            name: "Repo".to_owned(),
            default_directory: Some("~/repo".to_owned()),
        })
        .unwrap()
    );
    assert!(
        ws.execute_group_action(GroupActionDto::SetCollapsed {
            group_id: GroupIdDto(1),
            collapsed: true,
        })
        .unwrap()
    );
    assert!(
        !ws.execute_group_action(GroupActionDto::SetCollapsed {
            group_id: GroupIdDto(1),
            collapsed: true,
        })
        .unwrap()
    );
    assert!(
        ws.execute_group_action(GroupActionDto::SetPersistent {
            group_id: GroupIdDto(1),
            persistent: true,
        })
        .unwrap()
    );

    // Add tabs into Group 1 and Group 2.
    let (t2, s2) = add_headless_tab(&mut ws, Some(GroupIdDto(1)));
    let (t3, s3) = add_headless_tab(&mut ws, Some(GroupIdDto(2)));
    let (t4, s4) = add_headless_tab(&mut ws, Some(GroupIdDto(2)));

    // Closing the last tab inside Group 1 retains the empty group.
    assert!(!ws.close_tab(t2));
    assert!(!ws.sessions.contains_key(&s2));
    assert!(ws.topology.groups.iter().any(|g| g.id == GroupIdDto(1)));

    // Deleting Group 2 moves t3 and t4 to ungrouped without closing their sessions.
    assert!(
        ws.execute_group_action(GroupActionDto::Delete {
            group_id: GroupIdDto(2),
        })
        .unwrap()
    );
    assert!(ws.sessions.contains_key(&s3));
    assert!(ws.sessions.contains_key(&s4));
    let topo = ws.topology();
    assert_eq!(topo.groups.len(), 1);
    assert_eq!(
        topo.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Group(GroupIdDto(1)),
            RailItemDto::Tab(t3),
            RailItemDto::Tab(t4),
        ]
    );
    assert!(topo.tabs.iter().all(|t| t.group_id.is_none()));
}

#[test]
fn group_directory_inheritance_tilde_expansion_and_missing_dir_error() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let sub = home.join("projects").join("repo");
    let shell_dir = temp.path().join("shell_default");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&shell_dir).unwrap();

    // Tilde expansion supports ~, ~/..., and ~\...
    assert_eq!(
        resolve_group_directory_with_home("~", Some(&home)).unwrap(),
        home
    );
    assert_eq!(
        resolve_group_directory_with_home("~/projects/repo", Some(&home)).unwrap(),
        sub
    );
    assert_eq!(
        resolve_group_directory_with_home(r"~\projects\repo", Some(&home)).unwrap(),
        sub
    );
    assert!(resolve_group_directory_with_home("relative/path", Some(&home)).is_err());
    assert!(resolve_group_directory_with_home("~/does-not-exist", Some(&home)).is_err());

    let (mut ws, _sid) = test_workspace_with_headless_session();
    ws.settings.shell.directory = Some(shell_dir.clone());

    // Group with valid absolute directory overrides [shell].directory and ~.
    ws.execute_group_action(GroupActionDto::Create {
        name: "Repo".to_owned(),
        default_directory: Some(sub.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    let (cmd, _) = ws.shell_command_for_group(Some(GroupIdDto(1))).unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(sub.as_path()));

    // Group without default_directory falls back to [shell].directory.
    ws.execute_group_action(GroupActionDto::Create {
        name: "Plain".to_owned(),
        default_directory: None,
        persistent: false,
    })
    .unwrap();
    let (plain_cmd, _) = ws.shell_command_for_group(Some(GroupIdDto(2))).unwrap();
    assert_eq!(plain_cmd.directory.as_deref(), Some(shell_dir.as_path()));

    // Group with missing directory fails visibly (never falls back to [shell].directory).
    let missing = temp.path().join("missing-group-dir");
    ws.execute_group_action(GroupActionDto::Create {
        name: "Broken".to_owned(),
        default_directory: Some(missing.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    assert!(ws.shell_command_for_group(Some(GroupIdDto(3))).is_err());
}

#[test]
fn in_group_new_tab_prioritizes_active_pane_cwd_only_for_active_group() {
    let temp = tempfile::tempdir().unwrap();
    let active_cwd = temp.path().join("active_cwd");
    let group_a_dir = temp.path().join("group_a_dir");
    let group_b_dir = temp.path().join("group_b_dir");
    let shell_dir = temp.path().join("shell_dir");
    std::fs::create_dir_all(&active_cwd).unwrap();
    std::fs::create_dir_all(&group_a_dir).unwrap();
    std::fs::create_dir_all(&group_b_dir).unwrap();
    std::fs::create_dir_all(&shell_dir).unwrap();

    let (mut ws, sid) = test_workspace_with_headless_session();
    ws.settings.shell.directory = Some(shell_dir.clone());
    ws.execute_group_action(GroupActionDto::Create {
        name: "GroupA".to_owned(),
        default_directory: Some(group_a_dir.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::Create {
        name: "GroupB".to_owned(),
        default_directory: Some(group_b_dir.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(GroupIdDto(1)),
        index: None,
    })
    .unwrap();

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        let raw = active_cwd.to_string_lossy();
        session.terminal.put_str(&format!("\x1b]9;9;{raw}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    // Active tab belongs to GroupA: new tab in GroupA prioritizes active pane CWD over GroupA default and [shell].directory.
    let (same_cmd, same_pinned) = ws.shell_command_for_group(Some(GroupIdDto(1))).unwrap();
    assert_eq!(same_cmd.directory, Some(canonical_dos_path(&active_cwd)));
    assert!(same_pinned.is_some());

    // GroupB is inactive/empty: ignores GroupA's active pane CWD and uses GroupB default_directory.
    let (other_cmd, other_pinned) = ws.shell_command_for_group(Some(GroupIdDto(2))).unwrap();
    assert_eq!(other_cmd.directory.as_deref(), Some(group_b_dir.as_path()));
    assert!(other_pinned.is_none());

    // Ungrouped NewTab keeps [shell].directory.
    let (ungrouped_cmd, ungrouped_pinned) = ws.shell_command_for_group(None).unwrap();
    assert_eq!(
        ungrouped_cmd.directory.as_deref(),
        Some(shell_dir.as_path())
    );
    assert!(ungrouped_pinned.is_none());

    // If GroupA's active pane has no valid CWD, falls back to GroupA default_directory (and fails visibly if broken).
    ws.sessions.get_mut(&sid).unwrap().working_directory = None;
    let (fb_cmd, fb_pinned) = ws.shell_command_for_group(Some(GroupIdDto(1))).unwrap();
    assert_eq!(fb_cmd.directory.as_deref(), Some(group_a_dir.as_path()));
    assert!(fb_pinned.is_none());

    let missing = temp.path().join("missing-group-a");
    ws.execute_group_action(GroupActionDto::Update {
        group_id: GroupIdDto(1),
        name: "GroupA".to_owned(),
        default_directory: Some(missing.to_string_lossy().into_owned()),
    })
    .unwrap();
    assert!(ws.shell_command_for_group(Some(GroupIdDto(1))).is_err());
}

#[test]
fn profile_and_hover_merge_accept_osc99_with_existing_precedence() {
    let temp = tempfile::tempdir().unwrap();
    let osc99_dir = temp.path().join("osc99-repo");
    let group_dir = temp.path().join("group-override");
    std::fs::create_dir_all(&osc99_dir).unwrap();
    std::fs::create_dir_all(&group_dir).unwrap();

    let (mut ws, _sid1) = test_workspace_with_headless_session();
    ws.topology.next_tab_id = 2;
    ws.topology.next_pane_id = 2;
    ws.next_session_id = 100;
    let (t2, s2) = add_headless_tab(&mut ws, None);
    {
        let session = ws.sessions.get_mut(&s2).unwrap();
        let raw = osc99_dir.to_string_lossy();
        session.terminal.put_str(&format!("\x1b]9;9;{raw}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("no_dir").unwrap(),
        harbor_config::SessionProfile {
            name: "NoDir".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: None,
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );

    // Ungrouped profile without directory inherits OSC 9;9.
    let (cmd, pinned) = ws
        .resolve_profile_launch("no_dir", Some(s2), None, None)
        .unwrap();
    assert_eq!(cmd.directory, Some(canonical_dos_path(&osc99_dir)));
    assert!(pinned.is_some());

    // Hover-merge infers group name and default_directory from OSC 9;9.
    assert!(
        ws.execute_group_action(GroupActionDto::CreateFromTabs {
            dragged_tab: TabIdDto(1),
            target_tab: t2,
        })
        .unwrap()
    );
    let topo = ws.topology();
    assert_eq!(topo.groups[0].name, "osc99-repo");
    assert_eq!(
        topo.groups[0]
            .default_directory
            .as_deref()
            .map(std::path::Path::new),
        Some(osc99_dir.as_path())
    );

    // Once grouped with a distinct default_directory, profile precedence keeps group dir > OSC 9;9.
    ws.execute_group_action(GroupActionDto::Update {
        group_id: GroupIdDto(1),
        name: "osc99-repo".to_owned(),
        default_directory: Some(group_dir.to_string_lossy().into_owned()),
    })
    .unwrap();
    let (grouped_cmd, _) = ws
        .resolve_profile_launch("no_dir", Some(s2), None, None)
        .unwrap();
    assert_eq!(grouped_cmd.directory.as_deref(), Some(group_dir.as_path()));
}

#[cfg(windows)]
#[test]
fn junction_uses_logical_path_for_hover_merge_and_canonical_path_for_split_spawn() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("physical_target");
    let junction = temp.path().join("logical_project");
    std::fs::create_dir_all(&target).unwrap();
    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink /J");
    assert!(status.success(), "mklink /J failed: {status}");

    let (mut ws, _sid1) = test_workspace_with_headless_session();
    ws.topology.next_tab_id = 2;
    ws.topology.next_pane_id = 2;
    ws.next_session_id = 100;
    let (t2, s2) = add_headless_tab(&mut ws, None);
    {
        let session = ws.sessions.get_mut(&s2).unwrap();
        let raw = junction.to_string_lossy();
        session.terminal.put_str(&format!("\x1b]9;9;{raw}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    let (split_cmd, pinned, _) = ws.resolve_split_command(s2).unwrap();
    assert_eq!(split_cmd.directory, Some(canonical_dos_path(&target)));
    assert!(pinned.is_some());

    ws.execute_group_action(GroupActionDto::CreateFromTabs {
        dragged_tab: TabIdDto(1),
        target_tab: t2,
    })
    .unwrap();
    let topo = ws.topology();
    assert_eq!(topo.groups[0].name, "logical_project");
    assert_eq!(
        topo.groups[0]
            .default_directory
            .as_deref()
            .map(std::path::Path::new),
        Some(junction.as_path())
    );

    let _ = std::fs::remove_dir(&junction);
}

#[test]
fn cwd_output_event_updates_session_without_marking_topology_changed_and_marks_workspace_dirty() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("quiet_cwd");
    std::fs::create_dir_all(&dir).unwrap();
    let (mut ws, sid) = test_workspace_with_headless_session();
    ws.settings.workspace.restore_session = true;
    ws.persistence
        .set_workspace_state_path(Some(temp.path().join("workspace-state.json")));

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_str(&format!("\x1b]9;9;{}\x07", dir.to_string_lossy()));
    }
    let outcome = ws.drain_session_output(sid, false, false, Instant::now());
    assert!(!outcome.topology_changed);
    assert!(ws.sessions.get(&sid).unwrap().working_directory.is_some());
    assert!(ws.persistence.deadline().is_some());

    ws.persistence.set_deadline(None);
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.put_str("\x1b]9;9;\x07");
    }
    let reset = ws.drain_session_output(sid, false, false, Instant::now());
    assert!(!reset.topology_changed);
    assert!(ws.sessions.get(&sid).unwrap().working_directory.is_none());
    assert!(ws.persistence.deadline().is_some());
}

#[test]
fn split_profile_strictness_hot_reload_and_group_precedence() {
    let temp = tempfile::tempdir().unwrap();
    let group_dir = temp.path().join("group_dir");
    let shell_v1 = temp.path().join("shell_v1");
    let shell_v2 = temp.path().join("shell_v2");
    std::fs::create_dir_all(&group_dir).unwrap();
    std::fs::create_dir_all(&shell_v1).unwrap();
    std::fs::create_dir_all(&shell_v2).unwrap();

    let (mut ws, sid) = test_workspace_with_headless_session();
    let work_id = harbor_config::ProfileId::new("work").unwrap();
    ws.settings.profiles.insert(
        work_id.clone(),
        harbor_config::SessionProfile {
            name: "Work".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh.exe".into()),
                args: vec!["-NoLogo".into()],
                environment: BTreeMap::new(),
                directory: None,
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );
    ws.settings.shell.directory = Some(shell_v1);
    ws.execute_group_action(GroupActionDto::Create {
        name: "G".into(),
        default_directory: Some(group_dir.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(GroupIdDto(1)),
        index: None,
    })
    .unwrap();

    // Named profile preserves Strict policy, propagates profile_id, and obeys group.default_directory.
    ws.sessions.get_mut(&sid).unwrap().profile_id = Some(work_id.clone());
    let (cmd, _, propagated_id) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(cmd.executable_policy, harbor_pty::ExecutablePolicy::Strict);
    assert_eq!(propagated_id, Some(work_id.clone()));
    assert_eq!(cmd.directory.as_deref(), Some(group_dir.as_path()));

    // Removing the profile falls back cleanly to latest accepted [shell].
    ws.settings.profiles.remove(&work_id);
    ws.settings.shell.program = Some("cmd.exe".into());
    ws.settings.shell.directory = Some(shell_v2.clone());
    ws.execute_group_action(GroupActionDto::Update {
        group_id: GroupIdDto(1),
        name: "G".into(),
        default_directory: None,
    })
    .unwrap();
    let (fb_cmd, _, fb_pid) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(fb_cmd.program.as_deref(), Some("cmd.exe"));
    assert_eq!(fb_cmd.directory.as_deref(), Some(shell_v2.as_path()));
    assert_eq!(fb_pid, None);

    // Resumed OSC 7577 session falls back to default [shell] and recomputes token flag.
    ws.settings.resume.policy = harbor_config::ResumePolicy::Deny;
    ws.sessions.get_mut(&sid).unwrap().is_resumed_session = true;
    let (resumed_split, _, resumed_pid) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(resumed_split.program.as_deref(), Some("cmd.exe"));
    assert!(!resumed_split.inject_osc7577_token);
    assert_eq!(resumed_pid, None);
}

#[test]
fn git_bash_msys_translation_is_symmetric_and_wsl_handles_direct_commands_and_local_hosts() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("msys_target");
    std::fs::create_dir_all(&target).unwrap();
    let raw = target.to_string_lossy().replace('\\', "/");
    let drive = raw.chars().next().unwrap().to_ascii_lowercase();
    let msys_path = format!("/{drive}{}", &raw[2..]);

    let (mut ws, sid) = test_workspace_with_headless_session();
    ws.topology.next_tab_id = 2;
    ws.topology.next_pane_id = 2;
    ws.next_session_id = 100;
    let (t2, s2) = add_headless_tab(&mut ws, None);
    ws.settings.shell.program = Some(r"C:\Program Files\Git\bin\bash.exe".to_owned());
    {
        let session = ws.sessions.get_mut(&s2).unwrap();
        session
            .terminal
            .put_str(&format!("\x1b]9;9;{msys_path}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    // 1. Split pane
    let (bash_cmd, bash_pinned, _) = ws.resolve_split_command(s2).unwrap();
    assert_eq!(bash_cmd.directory, Some(canonical_dos_path(&target)));
    assert!(bash_pinned.is_some());

    // 2. Hover-merge (CreateFromTabs)
    ws.execute_group_action(GroupActionDto::CreateFromTabs {
        dragged_tab: TabIdDto(1),
        target_tab: t2,
    })
    .unwrap();
    let topo = ws.topology();
    assert_eq!(topo.groups[0].name, "msys_target");
    assert_eq!(
        topo.groups[0]
            .default_directory
            .as_deref()
            .map(std::path::Path::new),
        Some(target.as_path())
    );

    // 3. Same-group new tab
    ws.topology.active_tab = Some(t2);
    let (group_cmd, group_pinned) = ws.shell_command_for_group(Some(GroupIdDto(1))).unwrap();
    assert_eq!(group_cmd.directory, Some(canonical_dos_path(&target)));
    assert!(group_pinned.is_some());

    // WSL direct command without --exec + OSC 7 file://localhost/... + OSC 9;9 WSL UNC
    ws.settings.shell.program = Some("wsl.exe".to_owned());
    ws.settings.shell.args = vec!["-d".to_owned(), "Ubuntu".to_owned(), "bash".to_owned()];
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_str("\x1b]7;file://localhost/home/alice/repo\x07");
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }
    let (wsl_local_cmd, wsl_local_pinned, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(
        wsl_local_cmd.args,
        vec!["-d", "Ubuntu", "--cd", "/home/alice/repo", "bash"]
    );
    assert!(wsl_local_pinned.is_none());
    assert!(!wsl_local_cmd.inject_osc7577_token);

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_str("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\\alice\x07");
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }
    let (wsl_unc_cmd, _, _) = ws.resolve_split_command(sid).unwrap();
    assert_eq!(
        wsl_unc_cmd.args,
        vec!["-d", "Ubuntu", "--cd", "/home/alice", "bash"]
    );
}

#[test]
fn profile_launch_precedence_with_group_fallback_and_missing_group_dir_error() {
    let temp = tempfile::tempdir().unwrap();
    let profile_dir = temp.path().join("profile_dir");
    let group_dir = temp.path().join("group_dir");
    let osc7_dir = temp.path().join("osc7_dir");
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::create_dir_all(&group_dir).unwrap();
    std::fs::create_dir_all(&osc7_dir).unwrap();

    let (mut ws, sid) = test_workspace_with_headless_session();
    let osc7_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.put_str(&format!("\x1b]7;{osc7_uri}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("with_dir").unwrap(),
        harbor_config::SessionProfile {
            name: "WithDir".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: Some(profile_dir.clone()),
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );
    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("no_dir").unwrap(),
        harbor_config::SessionProfile {
            name: "NoDir".into(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".into()),
                args: Vec::new(),
                environment: BTreeMap::new(),
                directory: None,
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        },
    );

    ws.execute_group_action(GroupActionDto::Create {
        name: "Repo".into(),
        default_directory: Some(group_dir.to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(GroupIdDto(1)),
        index: None,
    })
    .unwrap();

    // Profile directory wins over active group's default_directory.
    let (cmd, _) = ws
        .resolve_profile_launch("with_dir", Some(sid), None, None)
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(profile_dir.as_path()));

    // Profile without directory inherits active group's default_directory over OSC 7.
    let (cmd, _) = ws
        .resolve_profile_launch("no_dir", Some(sid), None, None)
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(group_dir.as_path()));

    // Invalid target group directory fails visibly instead of falling back to OSC 7.
    ws.execute_group_action(GroupActionDto::Create {
        name: "Missing".into(),
        default_directory: Some(temp.path().join("missing").to_string_lossy().into_owned()),
        persistent: false,
    })
    .unwrap();
    assert!(
        ws.resolve_profile_launch("no_dir", Some(sid), Some(GroupIdDto(2)), None)
            .is_err()
    );
}

#[test]
fn group_move_tab_and_create_from_tabs_infer_osc7_and_basename() {
    let temp = tempfile::tempdir().unwrap();
    let osc7_dir = temp.path().join("my-repo");
    std::fs::create_dir_all(&osc7_dir).unwrap();
    let osc7_uri = format!(
        "file://localhost/{}",
        osc7_dir
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );

    let (mut ws, _sid1) = test_workspace_with_headless_session();
    ws.topology.next_tab_id = 2;
    ws.topology.next_pane_id = 2;
    ws.next_session_id = 100;
    let (t2, s2) = add_headless_tab(&mut ws, None);
    {
        let session = ws.sessions.get_mut(&s2).unwrap();
        session.terminal.put_str(&format!("\x1b]7;{osc7_uri}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
    }

    // Hover-merge t1 onto t2 creates a non-persistent group named after t2's OSC 7 basename.
    assert!(
        ws.execute_group_action(GroupActionDto::CreateFromTabs {
            dragged_tab: TabIdDto(1),
            target_tab: t2,
        })
        .unwrap()
    );
    let topo = ws.topology();
    assert_eq!(topo.groups.len(), 1);
    assert_eq!(topo.groups[0].name, "my-repo");
    assert_eq!(
        topo.groups[0]
            .default_directory
            .as_deref()
            .map(std::path::Path::new),
        Some(osc7_dir.as_path())
    );
    assert!(!topo.groups[0].persistent);
    assert_eq!(
        topo.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        vec![t2, TabIdDto(1)]
    );

    // Reorder t1 before t2 within the group.
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(GroupIdDto(1)),
        index: Some(0),
    })
    .unwrap();
    assert_eq!(
        ws.topology().tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        vec![TabIdDto(1), t2]
    );

    // Ungroup t1 back to top-level index 0.
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: None,
        index: Some(0),
    })
    .unwrap();
    let topo = ws.topology();
    assert_eq!(
        topo.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Group(GroupIdDto(1))
        ]
    );
    assert_eq!(topo.tabs[0].group_id, None);
    assert_eq!(topo.tabs[1].group_id, Some(GroupIdDto(1)));
}

#[test]
fn per_group_persistence_isolates_instance_key_from_default_tab_groups_file() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    let config_bytes = b"[font]\nsize = 15\n";
    std::fs::write(&config_path, config_bytes).unwrap();
    let default_state_path = temp.path().join(harbor_config::TAB_GROUPS_FILENAME);
    let seeded_default = br#"{"version":1,"groups":[{"id":9,"name":"Daily","default_directory":null,"collapsed":false}]}"#;
    std::fs::write(&default_state_path, seeded_default).unwrap();

    let mut ws = ServerWorkspace::new_with_instance_key(
        Some(config_path.clone()),
        harbor_config::load_from_path(&config_path),
        Some("dev-0123456789abcdef"),
    );
    // Shares config.toml while ignoring the default tab-groups.json file.
    assert_eq!(ws.settings.font.size, 15.0);
    assert!(ws.topology().groups.is_empty());

    ws.execute_group_action(GroupActionDto::Create {
        name: "DevOnly".to_owned(),
        default_directory: None,
        persistent: true,
    })
    .unwrap();

    // Default state file stays byte-for-byte untouched.
    assert_eq!(std::fs::read(&default_state_path).unwrap(), seeded_default);
    let isolated_path =
        harbor_config::tab_groups_path_in_dir(temp.path(), Some("dev-0123456789abcdef"));
    assert!(isolated_path.is_file());
    let loaded = harbor_config::load_from_path(&config_path);
    let ws_reloaded = ServerWorkspace::new_with_instance_key(
        Some(config_path),
        loaded,
        Some("dev-0123456789abcdef"),
    );
    assert_eq!(ws_reloaded.topology().groups.len(), 1);
    assert_eq!(ws_reloaded.topology().groups[0].name, "DevOnly");
}

#[test]
fn per_group_persistence_survives_restart_without_mutating_config_or_spawning_tabs() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("config.toml");
    let config_bytes = b"# Keep exact config bytes\n[font]\nsize = 14\n";
    std::fs::write(&config_path, config_bytes).unwrap();
    let state_path = temp.path().join(harbor_config::TAB_GROUPS_FILENAME);

    let loaded = harbor_config::load_from_path(&config_path);
    let mut ws = ServerWorkspace::new(Some(config_path.clone()), loaded);

    // Create transient group (id 1), saved group A (id 2), and saved group B (id 3).
    ws.execute_group_action(GroupActionDto::Create {
        name: "Temp".to_owned(),
        default_directory: None,
        persistent: false,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::Create {
        name: "Saved A".to_owned(),
        default_directory: Some("~/projects/a".to_owned()),
        persistent: true,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::Create {
        name: "Saved B".to_owned(),
        default_directory: None,
        persistent: true,
    })
    .unwrap();
    ws.execute_group_action(GroupActionDto::SetCollapsed {
        group_id: GroupIdDto(2),
        collapsed: true,
    })
    .unwrap();

    // Add live tabs to Saved A and Temp.
    let (tab_temp, _) = add_headless_tab(&mut ws, Some(GroupIdDto(1)));
    let (tab_saved, sid_saved) = add_headless_tab(&mut ws, Some(GroupIdDto(2)));
    assert_eq!(ws.topology.tabs.len(), 2);
    assert_eq!(std::fs::read(&config_path).unwrap(), config_bytes);
    assert!(state_path.is_file());

    // Simulate server restart: only Saved A and Saved B restore as empty groups.
    let ws2 = ServerWorkspace::new(
        Some(config_path.clone()),
        harbor_config::load_from_path(&config_path),
    );
    let topo2 = ws2.topology();
    assert!(
        topo2.tabs.is_empty(),
        "restart must never auto-relaunch tabs"
    );
    assert_eq!(topo2.groups.len(), 2);
    assert_eq!(topo2.groups[0].id, GroupIdDto(2));
    assert_eq!(topo2.groups[0].name, "Saved A");
    assert_eq!(
        topo2.groups[0].default_directory.as_deref(),
        Some("~/projects/a")
    );
    assert!(topo2.groups[0].collapsed);
    assert!(topo2.groups[0].persistent);
    assert_eq!(topo2.groups[1].id, GroupIdDto(3));
    assert_eq!(topo2.groups[1].name, "Saved B");
    assert!(!topo2.groups[1].collapsed);
    assert!(topo2.groups[1].persistent);

    // Newly created group after restart allocates strictly above max restored ID (3).
    let mut ws2 = ws2;
    ws2.execute_group_action(GroupActionDto::Create {
        name: "After Restart".to_owned(),
        default_directory: None,
        persistent: false,
    })
    .unwrap();
    assert_eq!(ws2.topology().groups[2].id, GroupIdDto(4));
    drop(ws2);

    // Toggling persistent off on Saved A keeps the live group & its tab intact,
    // while immediately removing Saved A from tab-groups.json.
    assert!(
        ws.execute_group_action(GroupActionDto::SetPersistent {
            group_id: GroupIdDto(2),
            persistent: false,
        })
        .unwrap()
    );
    assert!(ws.topology.tabs.iter().any(|t| t.id == tab_saved));
    assert!(ws.topology.tabs.iter().any(|t| t.id == tab_temp));
    assert!(ws.sessions.contains_key(&sid_saved));
    assert!(!ws.topology().groups[1].persistent);

    let ws3 = ServerWorkspace::new(
        Some(config_path.clone()),
        harbor_config::load_from_path(&config_path),
    );
    let topo3 = ws3.topology();
    assert_eq!(topo3.groups.len(), 1);
    assert_eq!(topo3.groups[0].id, GroupIdDto(3));

    // Corrupted tab-groups.json recovers cleanly without crashing or touching config.toml.
    std::fs::write(&state_path, b"{corrupt json!!!").unwrap();
    let ws_corrupt = ServerWorkspace::new(
        Some(config_path.clone()),
        harbor_config::load_from_path(&config_path),
    );
    assert!(ws_corrupt.topology().groups.is_empty());
    assert!(ws_corrupt.topology().tabs.is_empty());
    assert_eq!(std::fs::read(&config_path).unwrap(), config_bytes);
}

#[test]
fn clear_scrollback_and_reset_terminal_preserve_working_directory_and_reset_session_metadata() {
    let (mut ws, sid) = test_workspace_with_headless_session();
    let now = Instant::now();

    use harbor_ipc::protocol::SessionActionDto;
    assert!(
        ws.execute_session_action(sid, SessionActionDto::ClearScrollback, now)
            .update
            .is_none()
    );

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        for i in 0..20 {
            session.terminal.put_str(&format!("scroll-{i}\r\n"));
        }
        session.terminal.put_str("active-line");
        assert!(session.terminal.screen().scroll_count() > 0);
    }

    assert!(
        ws.execute_session_action(sid, SessionActionDto::ClearScrollback, now)
            .update
            .is_some()
    );
    assert_eq!(
        ws.sessions
            .get(&sid)
            .unwrap()
            .terminal
            .screen()
            .scroll_count(),
        0
    );

    // Populate title, command_status, unread, working_directory (via OSC 7), alt screen, and search.
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_bytes(b"\x1b]7;file:///D:/Code/harbor\x07");
    }
    let _ = ws.drain_session_output(sid, true, true, now);
    let cwd = ws.sessions.get(&sid).unwrap().working_directory.clone();
    assert_eq!(cwd.as_ref().map(|m| m.path()), Some("/D:/Code/harbor"));
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.title = "vim".to_owned();
        session.command_status = Some(CommandStatus::Finished(Some(1)));
        session.unread = true;
        session.terminal.put_bytes(b"\x1b[?1049hALT");
    }
    let outcome = ws.search_query(
        sid,
        Some("ALT"),
        harbor_ipc::protocol::SearchOptionsDto::default(),
        harbor_ipc::protocol::SearchScopeDto::CurrentPane,
        None,
        now,
    );
    assert!(matches!(
        outcome.messages.as_slice(),
        [ServerMessage::SearchMatches {
            status: harbor_ipc::protocol::SearchStatusDto::Searching,
            ..
        }]
    ));
    let mut search = outcome.messages.into_iter().last().unwrap();
    while ws.has_pending_search() {
        if let Some(msg) = ws.advance_search().into_iter().last() {
            search = msg;
        }
    }
    assert!(matches!(
        search,
        ServerMessage::SearchMatches {
            status: harbor_ipc::protocol::SearchStatusDto::Complete,
            total: 1,
            ..
        }
    ));

    let reset = ws.execute_session_action(sid, SessionActionDto::ResetTerminal, now);
    assert!(reset.update.is_some());
    assert!(reset.topology_changed);
    assert_eq!(reset.clear_search_session, Some(sid));

    let session = ws.sessions.get(&sid).unwrap();
    assert!(!session.terminal.is_alt_screen());
    assert_eq!(session.title, "pwsh");
    assert_eq!(session.command_status, None);
    assert!(!session.unread);
    assert_eq!(session.working_directory, cwd);
}

fn workspace_with_tree(tree: PaneTree, focused: PaneIdDto) -> ServerWorkspace {
    fn collect_leaves(node: &PaneTree, out: &mut Vec<(PaneIdDto, SessionIdDto)>) {
        match node {
            PaneTree::Leaf {
                pane_id,
                session_id,
            } => out.push((*pane_id, *session_id)),
            PaneTree::Split { first, second, .. } => {
                collect_leaves(first, out);
                collect_leaves(second, out);
            }
        }
    }

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let mut leaves = Vec::new();
    collect_leaves(&tree, &mut leaves);
    let mut panes = Vec::with_capacity(leaves.len());
    for (pane_id, sid) in leaves {
        ws.sessions.insert(
            sid,
            ServerSession {
                id: sid,
                profile_id: None,
                is_resumed_session: false,
                launch_command: harbor_pty::ShellCommand::default(),
                exit_state: None,
                terminal: Terminal::new_headless(8, 20),
                title: format!("pane-{}", pane_id.0),
                shell_fallback: "pwsh".to_owned(),
                working_directory: None,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                pending_command_status: None,
                pending_program_status: None,
                needs_attention: false,
                unread: false,
                size: TerminalSize { rows: 8, cols: 20 },
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
                project_recognition: Default::default(),
                pending_resize_retry: None,
                resize_retry_attempts: 0,
            },
        );
        panes.push(ServerPane {
            id: pane_id,
            session_id: sid,
        });
    }
    let tab_id = TabIdDto(1);
    ws.topology.next_tab_id = ws.topology.next_tab_id.max(2);
    ws.topology.tabs.push(ServerTab {
        id: tab_id,
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: focused,
        maximized_pane: None,
        broadcast_input: false,
        tree,
        panes,
    });
    ws.topology.rail_order.push(RailItemDto::Tab(tab_id));
    ws.topology.active_tab = Some(tab_id);
    ws
}

fn leaf(id: u64) -> PaneTree {
    PaneTree::Leaf {
        pane_id: PaneIdDto(id),
        session_id: SessionIdDto(id),
    }
}

#[test]
fn spatial_focus_navigates_asymmetric_splits_prefers_overlap_and_clamps_edges() {
    use harbor_ipc::protocol::{PaneActionDto, PaneDirectionDto};

    let (wake_tx, _wake_rx) = std::sync::mpsc::channel();

    // Layout:
    // Left (0..0.4): split vertically 0.3 -> P1 (top), P2 (bottom)
    // Right (0.4..1.0): split horizontally 0.5 ->
    //   Middle (0.4..0.7): split vertically 0.7 -> P3 (top, 0..0.7), P4 (bottom, 0.7..1.0)
    //   FarRight (0.7..1.0): P5 (full height, 0..1.0)
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.4,
        first: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.3,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        }),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.7,
                first: Box::new(leaf(3)),
                second: Box::new(leaf(4)),
            }),
            second: Box::new(leaf(5)),
        }),
    };
    let mut ws = workspace_with_tree(tree, PaneIdDto(1));

    // Outer edge left/up from P1 must not wrap.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Left),
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Up),
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));

    // Down from P1 goes to P2; right from P2 (0.3..1.0) sees adjacent P3 (0..0.7, overlap 0.4)
    // and P4 (0.7..1.0, overlap 0.3) and picks P3 due to larger perpendicular overlap, never skipping to P5.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Down),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Right),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(3));

    // Right from P3 reaches P5; right from P5 clamps at outer right edge.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Right),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(5));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Right),
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );

    // Left from P5 prefers P3 (overlap 0.7 > P4 overlap 0.3).
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Left),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(3));

    // Left from P3 (0..0.7) prefers P2 (0.3..1.0, overlap 0.4) over P1 (0..0.3, overlap 0.3).
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Left),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));

    // Maximized pane auto-restores when directional focus runs.
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(2));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Up),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));

    // Single-pane tab is a no-op.
    let mut single = workspace_with_tree(leaf(1), PaneIdDto(1));
    assert_eq!(
        single
            .execute_pane_action(
                PaneActionDto::FocusDirection(PaneDirectionDto::Right),
                &wake_tx
            )
            .unwrap(),
        (false, false)
    );
}

#[test]
fn keyboard_resize_and_set_split_ratio_clamp_target_nearest_ancestor_and_persist() {
    use harbor_ipc::protocol::{PaneActionDto, PaneDirectionDto, SplitBranchDto};

    let (wake_tx, _wake_rx) = std::sync::mpsc::channel();

    // Root: Horizontal(0.5) -> Left: P1, Right: Horizontal(0.5) -> P2, P3.
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.5,
        first: Box::new(leaf(1)),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(2)),
            second: Box::new(leaf(3)),
        }),
    };
    let mut ws = workspace_with_tree(tree, PaneIdDto(2));

    // Vertical resize has no matching vertical ancestor -> no-op.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Up,
                viewport_size: None,
            },
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );

    // ResizeRight on P2 steps the nearest horizontal ancestor (second child's split) by +0.05,
    // leaving the outer root ratio untouched at 0.5.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Right,
                viewport_size: None,
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    match &ws.topology.tabs[0].tree {
        PaneTree::Split { ratio, second, .. } => {
            assert!((*ratio - 0.5).abs() < 1e-5);
            let PaneTree::Split { ratio: inner, .. } = &**second else {
                panic!("expected inner split");
            };
            assert!((*inner - 0.55).abs() < 1e-5);
        }
        _ => panic!("expected root split"),
    }

    // Clamp at 0.05 and 0.95.
    for _ in 0..20 {
        let _ = ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Left,
                viewport_size: None,
            },
            &wake_tx,
        );
    }
    let PaneTree::Split { second, .. } = &ws.topology.tabs[0].tree else {
        unreachable!();
    };
    let PaneTree::Split { ratio: inner, .. } = &**second else {
        unreachable!();
    };
    assert!((*inner - 0.05).abs() < 1e-5);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Left,
                viewport_size: None,
            },
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );

    // SetSplitRatio updates the root split from mouse drag sync and rejects NaN / bad paths.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SetSplitRatio {
                path: vec![],
                ratio: f32::NAN,
            },
            &wake_tx,
        )
        .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SetSplitRatio {
                path: vec![SplitBranchDto::First],
                ratio: 0.7,
            },
            &wake_tx,
        )
        .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SetSplitRatio {
                path: vec![],
                ratio: 0.72,
            },
            &wake_tx,
        )
        .unwrap(),
        (true, false)
    );

    // Closing P3 collapses the inner split while preserving the authoritative 0.72 root ratio.
    assert_eq!(ws.remove_session_pane(SessionIdDto(3)), (true, false));
    match &ws.topology.tabs[0].tree {
        PaneTree::Split { ratio, .. } => assert!((*ratio - 0.72).abs() < 1e-5),
        _ => panic!("expected surviving root split"),
    }
}

#[test]
fn adaptive_keyboard_resize_scales_with_viewport_nested_containers_and_fallbacks() {
    use harbor_ipc::protocol::{PaneActionDto, PaneDirectionDto};

    let (wake_tx, _) = std::sync::mpsc::channel();
    let leaf = |id: u64| PaneTree::Leaf {
        pane_id: PaneIdDto(id),
        session_id: SessionIdDto(id),
    };

    // Single top-level horizontal split: step = clamp(40 / width, 0.01, 0.05).
    for (width, expected_step) in [
        (600.0_f32, 0.05_f32),
        (800.0, 0.05),
        (1280.0, 40.0 / 1280.0),
        (1920.0, 40.0 / 1920.0),
        (2560.0, 40.0 / 2560.0),
        (5120.0, 0.01),
    ] {
        let tree = PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        };
        let mut ws = workspace_with_tree(tree, PaneIdDto(1));
        assert_eq!(
            ws.execute_pane_action(
                PaneActionDto::ResizeDirection {
                    direction: PaneDirectionDto::Right,
                    viewport_size: Some(harbor_ipc::protocol::LogicalSizeDto {
                        width,
                        height: 1080.0,
                    }),
                },
                &wake_tx,
            )
            .unwrap(),
            (true, false)
        );
        let PaneTree::Split { ratio, .. } = &ws.topology.tabs[0].tree else {
            unreachable!();
        };
        assert!(
            (*ratio - (0.5 + expected_step)).abs() < 1e-5,
            "width={width}: expected {}, got {ratio}",
            0.5 + expected_step
        );
    }

    // Nested horizontal split scales by its own container extent:
    // viewport width 2000, outer ratio 0.5 -> inner horizontal container is 1000 dp wide -> step = 0.04.
    let nested_h = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.5,
        first: Box::new(leaf(1)),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(2)),
            second: Box::new(leaf(3)),
        }),
    };
    let mut ws = workspace_with_tree(nested_h, PaneIdDto(2));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Right,
                viewport_size: Some(harbor_ipc::protocol::LogicalSizeDto {
                    width: 2000.0,
                    height: 1200.0,
                }),
            },
            &wake_tx,
        )
        .unwrap(),
        (true, false)
    );
    match &ws.topology.tabs[0].tree {
        PaneTree::Split { ratio, second, .. } => {
            assert!((*ratio - 0.5).abs() < 1e-5);
            let PaneTree::Split { ratio: inner, .. } = &**second else {
                panic!("expected inner horizontal split");
            };
            assert!((*inner - 0.54).abs() < 1e-5, "got inner={inner}");
        }
        _ => panic!("expected root split"),
    }

    // Nested vertical split scales by viewport height and vertical ancestor ratios only.
    let nested_v = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.25,
        first: Box::new(leaf(1)),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.5,
            first: Box::new(leaf(2)),
            second: Box::new(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(leaf(3)),
                second: Box::new(leaf(4)),
            }),
        }),
    };
    // Root horizontal split does not shrink vertical extent (2000 dp).
    // Outer vertical split (0.5, second branch) shrinks vertical extent to 1000 dp -> step = 0.04.
    let mut ws_v = workspace_with_tree(nested_v, PaneIdDto(3));
    assert_eq!(
        ws_v.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Up,
                viewport_size: Some(harbor_ipc::protocol::LogicalSizeDto {
                    width: 800.0,
                    height: 2000.0,
                }),
            },
            &wake_tx,
        )
        .unwrap(),
        (true, false)
    );
    match &ws_v.topology.tabs[0].tree {
        PaneTree::Split { ratio, second, .. } => {
            assert!((*ratio - 0.25).abs() < 1e-5);
            let PaneTree::Split {
                ratio: outer_v,
                second: inner_v,
                ..
            } = &**second
            else {
                panic!("expected outer vertical split");
            };
            assert!((*outer_v - 0.5).abs() < 1e-5);
            let PaneTree::Split { ratio: inner_v, .. } = &**inner_v else {
                panic!("expected inner vertical split");
            };
            assert!((*inner_v - 0.46).abs() < 1e-5, "got inner_v={inner_v}");
        }
        _ => panic!("expected root split"),
    }

    // None and invalid viewport sizes fall back deterministically to 0.05.
    for viewport_size in [
        None,
        Some(harbor_ipc::protocol::LogicalSizeDto {
            width: 0.0,
            height: 1080.0,
        }),
        Some(harbor_ipc::protocol::LogicalSizeDto {
            width: -100.0,
            height: 1080.0,
        }),
        Some(harbor_ipc::protocol::LogicalSizeDto {
            width: f32::NAN,
            height: 1080.0,
        }),
        Some(harbor_ipc::protocol::LogicalSizeDto {
            width: f32::INFINITY,
            height: 1080.0,
        }),
    ] {
        let tree = PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        };
        let mut ws_fb = workspace_with_tree(tree, PaneIdDto(1));
        assert_eq!(
            ws_fb
                .execute_pane_action(
                    PaneActionDto::ResizeDirection {
                        direction: PaneDirectionDto::Right,
                        viewport_size,
                    },
                    &wake_tx,
                )
                .unwrap(),
            (true, false)
        );
        let PaneTree::Split { ratio, .. } = &ws_fb.topology.tabs[0].tree else {
            unreachable!();
        };
        assert!((*ratio - 0.55).abs() < 1e-5, "viewport={viewport_size:?}");
    }

    // Split ratio clamping enforces [0.05, 0.95] under fine adaptive stepping.
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.945,
        first: Box::new(leaf(1)),
        second: Box::new(leaf(2)),
    };
    let mut ws_clamp = workspace_with_tree(tree, PaneIdDto(1));
    assert_eq!(
        ws_clamp
            .execute_pane_action(
                PaneActionDto::ResizeDirection {
                    direction: PaneDirectionDto::Right,
                    viewport_size: Some(harbor_ipc::protocol::LogicalSizeDto {
                        width: 2560.0,
                        height: 1440.0,
                    }),
                },
                &wake_tx,
            )
            .unwrap(),
        (true, false)
    );
    let PaneTree::Split { ratio, .. } = &ws_clamp.topology.tabs[0].tree else {
        unreachable!();
    };
    assert!((*ratio - 0.95).abs() < 1e-5);
    assert_eq!(
        ws_clamp
            .execute_pane_action(
                PaneActionDto::ResizeDirection {
                    direction: PaneDirectionDto::Right,
                    viewport_size: Some(harbor_ipc::protocol::LogicalSizeDto {
                        width: 2560.0,
                        height: 1440.0,
                    }),
                },
                &wake_tx,
            )
            .unwrap(),
        (false, false)
    );
}

#[derive(Clone, Default)]
struct SharedWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl SharedWriter {
    fn take_string(&self) -> String {
        let mut bytes = self.0.lock().unwrap();
        let out = String::from_utf8_lossy(&bytes).into_owned();
        bytes.clear();
        out
    }
}

fn insert_io_session(ws: &mut ServerWorkspace, sid: SessionIdDto, writer: SharedWriter) {
    let terminal = Terminal::new_headless_with_io(8, 20, std::io::empty(), writer, || true);
    ws.sessions.insert(
        sid,
        ServerSession {
            id: sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal,
            title: format!("s-{}", sid.0),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
}

#[test]
fn broadcast_input_routes_keyboard_ime_paste_isolates_other_events_and_auto_shuts_off() {
    use harbor_ipc::protocol::PaneActionDto;
    use harbor_terminal::input::{
        Preedit, TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyboardEvent,
        TerminalModifiers, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
    };

    let (wake_tx, _wake_rx) = std::sync::mpsc::channel();
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let w1 = SharedWriter::default();
    let w2 = SharedWriter::default();
    let w3 = SharedWriter::default();
    insert_io_session(&mut ws, SessionIdDto(1), w1.clone());
    insert_io_session(&mut ws, SessionIdDto(2), w2.clone());
    insert_io_session(&mut ws, SessionIdDto(3), w3.clone());

    // Tab 1 has two panes; Tab 2 has one pane.
    ws.topology.tabs.push(ServerTab {
        id: TabIdDto(1),
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: PaneIdDto(1),
        maximized_pane: None,
        broadcast_input: false,
        tree: PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        },
        panes: vec![
            ServerPane {
                id: PaneIdDto(1),
                session_id: SessionIdDto(1),
            },
            ServerPane {
                id: PaneIdDto(2),
                session_id: SessionIdDto(2),
            },
        ],
    });
    ws.topology.tabs.push(ServerTab {
        id: TabIdDto(2),
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: PaneIdDto(3),
        maximized_pane: None,
        broadcast_input: false,
        tree: leaf(3),
        panes: vec![ServerPane {
            id: PaneIdDto(3),
            session_id: SessionIdDto(3),
        }],
    });
    ws.topology.rail_order.push(RailItemDto::Tab(TabIdDto(1)));
    ws.topology.rail_order.push(RailItemDto::Tab(TabIdDto(2)));

    // Single-pane Tab 2 cannot enable broadcast.
    ws.topology.active_tab = Some(TabIdDto(2));
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert!(!ws.topology.tabs[1].broadcast_input);

    // Multi-pane Tab 1 cannot enable broadcast while maximized.
    ws.topology.active_tab = Some(TabIdDto(1));
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(1));
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert!(!ws.topology.tabs[0].broadcast_input);
    ws.topology.tabs[0].maximized_pane = None;

    // Enable broadcast on Tab 1 and verify topology projection.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert!(ws.topology().tabs[0].broadcast_input);
    assert!(!ws.topology().tabs[1].broadcast_input);

    let now = Instant::now();
    // 1. Keyboard event fans out to S1 and S2, never S3.
    let (updates, _effects) = ws
        .handle_terminal_input(
            SessionIdDto(1),
            TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Character('x'),
                TerminalModifiers::default(),
            )),
            now,
        )
        .unwrap();
    let _ = updates;
    for sid in [SessionIdDto(1), SessionIdDto(2), SessionIdDto(3)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(std::time::Duration::from_secs(2))
        );
    }
    assert_eq!(w1.take_string(), "x");
    assert_eq!(w2.take_string(), "x");
    assert_eq!(w3.take_string(), "");

    // 2. IME commit fans out to S1 and S2, never S3.
    ws.handle_terminal_input(
        SessionIdDto(1),
        TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime("你好".to_owned())),
        now,
    )
    .unwrap();
    for sid in [SessionIdDto(1), SessionIdDto(2), SessionIdDto(3)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(std::time::Duration::from_secs(2))
        );
    }
    assert_eq!(w1.take_string(), "你好");
    assert_eq!(w2.take_string(), "你好");
    assert_eq!(w3.take_string(), "");

    // 3. Paste fans out to S1 and S2 using each session's own bracketed paste mode.
    ws.sessions
        .get_mut(&SessionIdDto(2))
        .unwrap()
        .terminal
        .put_bytes(b"\x1b[?2004h");
    ws.handle_paste(SessionIdDto(1), "echo 1").unwrap();
    for sid in [SessionIdDto(1), SessionIdDto(2), SessionIdDto(3)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(std::time::Duration::from_secs(2))
        );
    }
    assert_eq!(w1.take_string(), "echo 1");
    assert_eq!(w2.take_string(), "\x1b[200~echo 1\x1b[201~");
    assert_eq!(w3.take_string(), "");

    // 4. Preedit, Pointer, Focus, and Search stay strictly isolated to target session.
    let (preedit_updates, _) = ws
        .handle_terminal_input(
            SessionIdDto(1),
            TerminalEvent::Preedit(Preedit {
                text: "ni".to_owned(),
                cursor_range: Some((0, 2)),
            }),
            now,
        )
        .unwrap();
    assert_eq!(preedit_updates.len(), 1);
    assert!(matches!(
        &preedit_updates[0],
        ServerMessage::TerminalUpdate { session_id, .. } if *session_id == SessionIdDto(1)
    ));
    ws.handle_terminal_input(
        SessionIdDto(1),
        TerminalEvent::Pointer(TerminalPointerEvent::new(
            (1.0, 1.0),
            TerminalPointerPhase::Down,
            TerminalPointerButton::Left,
            1,
        )),
        now,
    )
    .unwrap();
    ws.handle_terminal_input(
        SessionIdDto(1),
        TerminalEvent::Focus(TerminalFocusEvent::Lost),
        now,
    )
    .unwrap();
    for sid in [SessionIdDto(1), SessionIdDto(2)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(std::time::Duration::from_secs(2))
        );
    }
    assert_eq!(w1.take_string(), "");
    assert_eq!(w2.take_string(), "");

    // 5. Maximize automatically turns off broadcast_input.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Maximize, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert!(!ws.topology.tabs[0].broadcast_input);
    assert!(!ws.topology().tabs[0].broadcast_input);

    // Unmaximize, re-enable broadcast, then close a pane to drop to 1 pane -> auto-shutoff.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Maximize, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert!(ws.topology.tabs[0].broadcast_input);
    assert_eq!(ws.remove_session_pane(SessionIdDto(2)), (true, false));
    assert!(!ws.topology.tabs[0].broadcast_input);
    assert!(!ws.topology().tabs[0].broadcast_input);
}

#[test]
fn explicit_pane_focus_targets_splits_and_closes_and_rejects_invalid_or_hidden() {
    use harbor_ipc::protocol::PaneActionDto;
    use std::sync::mpsc;

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let (wake_tx, _wake_rx) = mpsc::channel();
    let pane_1 = PaneIdDto(1);
    let pane_2 = PaneIdDto(2);
    let pane_3 = PaneIdDto(3);
    for sid in [SessionIdDto(1), SessionIdDto(2), SessionIdDto(3)] {
        ws.sessions.insert(
            sid,
            ServerSession {
                id: sid,
                profile_id: None,
                is_resumed_session: false,
                launch_command: harbor_pty::ShellCommand::default(),
                exit_state: None,
                terminal: Terminal::new_headless(8, 20),
                title: "pwsh".to_owned(),
                shell_fallback: "pwsh".to_owned(),
                working_directory: None,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                pending_command_status: None,
                pending_program_status: None,
                needs_attention: false,
                unread: false,
                size: TerminalSize { rows: 8, cols: 20 },
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
                project_recognition: Default::default(),
                pending_resize_retry: None,
                resize_retry_attempts: 0,
            },
        );
    }
    let leaf = |id: u64| PaneTree::Leaf {
        pane_id: PaneIdDto(id),
        session_id: SessionIdDto(id),
    };
    ws.topology.tabs.push(ServerTab {
        id: TabIdDto(1),
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: pane_2,
        maximized_pane: None,
        broadcast_input: false,
        tree: PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        },
        panes: vec![
            ServerPane {
                id: pane_1,
                session_id: SessionIdDto(1),
            },
            ServerPane {
                id: pane_2,
                session_id: SessionIdDto(2),
            },
        ],
    });
    ws.topology.active_tab = Some(TabIdDto(1));

    // Invalid and redundant focus requests are no-ops.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Focus(PaneIdDto(99)), &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Focus(pane_2), &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, pane_2);

    // Hidden pane cannot steal focus while another pane is maximized.
    ws.topology.tabs[0].maximized_pane = Some(pane_2);
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Focus(pane_1), &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, pane_2);
    ws.topology.tabs[0].maximized_pane = None;

    // Focusing pane 1 updates focused_pane so splitting branches from pane 1, not pane 2.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Focus(pane_1), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, pane_1);
    assert!(ws.topology.tabs[0].split_focused(pane_3, SessionIdDto(3), SplitAxisDto::Vertical));
    assert_eq!(ws.topology.tabs[0].focused_pane, pane_3);
    assert_eq!(
        ws.topology.tabs[0].tree,
        PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(leaf(1)),
                second: Box::new(leaf(3)),
            }),
            second: Box::new(leaf(2)),
        }
    );

    // Focusing pane 1 and closing closes pane 1, leaving panes 2 and 3 alive.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Focus(pane_1), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Close, &wake_tx)
            .unwrap(),
        (true, false)
    );
    let remaining: Vec<PaneIdDto> = ws.topology.tabs[0].panes.iter().map(|p| p.id).collect();
    assert!(remaining.contains(&pane_2));
    assert!(remaining.contains(&pane_3));
    assert!(!remaining.contains(&pane_1));
}

#[test]
fn maximize_auto_restores_on_pane_commands_and_supports_targeted_maximize_and_close() {
    use harbor_ipc::protocol::{PaneActionDto, PaneDirectionDto};
    use std::sync::mpsc;

    let (wake_tx, _wake_rx) = mpsc::channel();
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.5,
        first: Box::new(leaf(1)),
        second: Box::new(leaf(2)),
    };
    let mut ws = workspace_with_tree(tree, PaneIdDto(1));

    // ToggleBroadcastInput clears when entering maximize and stays rejected while maximized.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert!(ws.topology.tabs[0].broadcast_input);
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::MaximizePane(PaneIdDto(2)), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));
    assert_eq!(ws.topology.tabs[0].maximized_pane, Some(PaneIdDto(2)));
    assert!(!ws.topology.tabs[0].broadcast_input);
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (false, false)
    );

    // Next/Previous auto-restore maximized state first.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Next, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));

    // Maximize pane 2 again, then Previous auto-restores and focuses pane 2.
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(2));
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Previous, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));

    // ResizeDirection auto-restores maximized state and resizes the split.
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(1));
    ws.topology.tabs[0].focused_pane = PaneIdDto(1);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ResizeDirection {
                direction: PaneDirectionDto::Right,
                viewport_size: None,
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    match &ws.topology.tabs[0].tree {
        PaneTree::Split { ratio, .. } => assert!((*ratio - 0.55).abs() < 1e-5),
        _ => panic!("expected split"),
    }

    // FocusDirection with no neighbor in that direction still exits maximized state.
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(1));
    ws.topology.tabs[0].focused_pane = PaneIdDto(1);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::FocusDirection(PaneDirectionDto::Left),
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);

    // Invalid targeted MaximizePane / ClosePane are no-ops.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::MaximizePane(PaneIdDto(99)), &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ClosePane(PaneIdDto(99)), &wake_tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(ws.topology.tabs[0].panes.len(), 2);

    // Targeted MaximizePane on the already-maximized pane restores it.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::MaximizePane(PaneIdDto(2)), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, Some(PaneIdDto(2)));
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::MaximizePane(PaneIdDto(2)), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);

    // Targeted ClosePane closes the unfocused pane without touching focused_pane.
    ws.topology.tabs[0].focused_pane = PaneIdDto(1);
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ClosePane(PaneIdDto(2)), &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].panes.len(), 1);
    assert_eq!(ws.topology.tabs[0].panes[0].id, PaneIdDto(1));
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));
}

#[test]
fn pane_drag_swap_dock_detach_and_merge_preserve_sessions_ratios_and_safety() {
    use harbor_ipc::protocol::{GroupActionDto, PaneActionDto, PaneDirectionDto};
    use std::sync::mpsc;

    let (wake_tx, _wake_rx) = mpsc::channel();
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.30,
        first: Box::new(leaf(1)),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.65,
            first: Box::new(leaf(2)),
            second: Box::new(leaf(3)),
        }),
    };
    let tmp_dir = tempfile::tempdir().unwrap();
    let mut ws = workspace_with_tree(tree, PaneIdDto(1));
    ws.settings.workspace.restore_session = true;
    ws.persistence
        .set_workspace_state_path(Some(tmp_dir.path().join("workspace.json")));

    // Self-swap / invalid / maximized are no-ops.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SwapPanes {
                source: PaneIdDto(1),
                target: PaneIdDto(1),
            },
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SwapPanes {
                source: PaneIdDto(1),
                target: PaneIdDto(99),
            },
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(1));
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SwapPanes {
                source: PaneIdDto(1),
                target: PaneIdDto(2),
            },
            &wake_tx
        )
        .unwrap(),
        (false, false)
    );
    ws.topology.tabs[0].maximized_pane = None;

    // Swap P1 and P3 preserves tree structure and non-default ratios (0.30 / 0.65).
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::SwapPanes {
                source: PaneIdDto(1),
                target: PaneIdDto(3),
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(
        ws.topology.tabs[0].tree,
        PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.30,
            first: Box::new(leaf(3)),
            second: Box::new(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.65,
                first: Box::new(leaf(2)),
                second: Box::new(leaf(1)),
            }),
        }
    );

    // Dock P3 onto top edge of P1 -> removes P3 from root, splits P1 vertically with P3 first.
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::DockPane {
                source: PaneIdDto(3),
                target: PaneIdDto(1),
                side: PaneDirectionDto::Up,
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(
        ws.topology.tabs[0].tree,
        PaneTree::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.65,
            first: Box::new(leaf(2)),
            second: Box::new(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(leaf(3)),
                second: Box::new(leaf(1)),
            }),
        }
    );

    // Create a collapsed tab group and detach P3 into it -> expands group, preserves live session.
    assert!(
        ws.execute_group_action(GroupActionDto::Create {
            name: "Detached".into(),
            default_directory: None,
            persistent: false,
        })
        .unwrap()
    );
    let gid = ws.topology.groups[0].id;
    assert!(
        ws.execute_group_action(GroupActionDto::SetCollapsed {
            group_id: gid,
            collapsed: true,
        })
        .unwrap()
    );
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::DetachPaneToNewTab {
                pane: PaneIdDto(3),
                group_id: Some(gid),
                index: Some(0),
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert!(!ws.topology.groups[0].collapsed);
    assert!(ws.persistence.deadline().is_some());
    assert!(ws.sessions.contains_key(&SessionIdDto(3)));
    let new_tab_id = ws.topology.active_tab.unwrap();
    let new_tab = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == new_tab_id)
        .unwrap();
    assert_eq!(new_tab.group_id, Some(gid));
    assert_eq!(new_tab.panes[0].session_id, SessionIdDto(3));

    // Switch back to source tab (now 2 panes: P2 and P1), enable broadcast, detach P2 ungrouped at index 0.
    ws.topology.active_tab = Some(TabIdDto(1));
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (true, false)
    );
    assert!(
        ws.topology
            .tabs
            .iter()
            .find(|t| t.id == TabIdDto(1))
            .unwrap()
            .broadcast_input
    );
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::DetachPaneToNewTab {
                pane: PaneIdDto(2),
                group_id: None,
                index: Some(0),
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert!(ws.persistence.deadline().is_some());
    let source_after = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(1))
        .unwrap();
    assert_eq!(source_after.panes.len(), 1);
    assert!(!source_after.broadcast_input);
    let detached_p2_tab = ws.topology.active_tab.unwrap();
    assert_eq!(ws.topology.rail_order[0], RailItemDto::Tab(detached_p2_tab));

    // Merge into a maximized target tab: auto-restores target, splits horizontally beside focused pane,
    // preserves live session, clears source broadcast, and marks workspace state dirty.
    let target_tab_id = TabIdDto(1);
    let extra_pane = PaneIdDto(10);
    let extra_sid = SessionIdDto(10);
    ws.sessions.insert(
        extra_sid,
        ServerSession {
            id: extra_sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "pwsh".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    let target_tab = ws
        .topology
        .tabs
        .iter_mut()
        .find(|t| t.id == target_tab_id)
        .unwrap();
    assert!(target_tab.split_focused(extra_pane, extra_sid, SplitAxisDto::Vertical));
    target_tab.focused_pane = PaneIdDto(1);
    target_tab.maximized_pane = Some(PaneIdDto(1));
    target_tab.broadcast_input = false;
    // Also add a second pane to detached_p2_tab so we can drag one out with broadcast enabled.
    let extra_pane_2 = PaneIdDto(11);
    let extra_sid_2 = SessionIdDto(11);
    ws.sessions.insert(
        extra_sid_2,
        ServerSession {
            id: extra_sid_2,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "pwsh".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    let drag_tab = ws
        .topology
        .tabs
        .iter_mut()
        .find(|t| t.id == detached_p2_tab)
        .unwrap();
    assert!(drag_tab.split_focused(extra_pane_2, extra_sid_2, SplitAxisDto::Horizontal));
    drag_tab.broadcast_input = true;
    ws.topology.active_tab = Some(detached_p2_tab);
    ws.persistence.set_deadline(None);

    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::MergePaneIntoTab {
                pane: extra_pane_2,
                target_tab: target_tab_id,
            },
            &wake_tx
        )
        .unwrap(),
        (true, false)
    );
    assert!(ws.persistence.deadline().is_some());
    assert!(ws.sessions.contains_key(&extra_sid_2));
    let drag_tab_after = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == detached_p2_tab)
        .unwrap();
    assert_eq!(drag_tab_after.panes.len(), 1);
    assert!(!drag_tab_after.broadcast_input);
    assert_eq!(ws.topology.active_tab, Some(target_tab_id));
    let target_after = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == target_tab_id)
        .unwrap();
    assert_eq!(target_after.maximized_pane, None);
    assert_eq!(target_after.focused_pane, extra_pane_2);
    assert!(matches!(
        &target_after.tree,
        PaneTree::Split {
            first,
            ..
        } if matches!(
            &**first,
            PaneTree::Split {
                axis: SplitAxisDto::Horizontal,
                first: left,
                second: right,
                ..
            } if matches!(&**left, PaneTree::Leaf { pane_id: PaneIdDto(1), .. })
                && matches!(&**right, PaneTree::Leaf { pane_id: PaneIdDto(11), .. })
        )
    ));
}

#[test]
fn notification_routing_and_attention_flags_follow_focus_and_foreground() {
    use harbor_terminal::events::{ProgramStatusKind, ProgressState};

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let (tab1, s1) = add_headless_tab(&mut ws, None);
    let (tab2, s2) = add_headless_tab(&mut ws, None);
    ws.topology.active_tab = Some(tab1);
    let now = Instant::now();

    // Foreground + focused pane: notification goes to HostEffect, no tray toast, no attention mark.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]777;notify;Agent;Foreground notice\x07");
    let out = ws.drain_session_output(s1, true, true, now);
    assert!(out.tray_notifications.is_empty());
    assert_eq!(
        out.host_effects,
        vec![HostEffectDto::TerminalNotification {
            title: Some("Agent".to_owned()),
            body: "Foreground notice".to_owned(),
        }]
    );
    assert!(!ws.sessions[&s1].needs_attention);

    // Backgrounded window on focused pane: tray toast emitted and attention marked.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]9;Background notice\x07");
    let out = ws.drain_session_output(s1, true, false, now);
    assert!(out.host_effects.is_empty());
    assert_eq!(out.tray_notifications.len(), 1);
    assert_eq!(out.tray_notifications[0].session_id, s1);
    assert_eq!(out.tray_notifications[0].body, "Background notice");
    assert!(ws.sessions[&s1].needs_attention);

    // Refocusing foreground window clears active pane attention.
    assert!(ws.clear_active_pane_attention());
    assert!(!ws.sessions[&s1].needs_attention);

    // Unfocused tab: OSC 7501 waiting_input and OSC 9;4 error mark attention and emit tray toast.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]7501;waiting_input;Need ok\x07\x1b]9;4;2;80\x07");
    let out2 = ws.drain_session_output(s2, true, true, now);
    assert_eq!(out2.tray_notifications.len(), 1);
    assert_eq!(out2.tray_notifications[0].session_id, s2);
    assert!(ws.sessions[&s2].needs_attention);
    assert_eq!(
        ws.sessions[&s2].program_status,
        Some(ProgramStatusKind::WaitingInput)
    );
    assert_eq!(ws.sessions[&s2].progress, ProgressState::Error(Some(80)));

    // Activating tab2 clears its attention flag.
    assert!(ws.activate_tab(tab2));
    assert!(!ws.sessions[&s2].needs_attention);

    // Burst notifications are capped per session.
    for i in 0..6 {
        ws.sessions
            .get_mut(&s1)
            .unwrap()
            .terminal
            .put_bytes(format!("\x1b]9;burst {i}\x07").as_bytes());
    }
    let burst = ws.drain_session_output(s1, false, false, now);
    assert!(burst.tray_notifications.len() <= 3);
}

#[test]
fn multi_pane_severity_rollup_and_next_attention_pane_expands_collapsed_groups() {
    use harbor_terminal::events::ProgramStatusKind;

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let (tab1, s1) = add_headless_tab(&mut ws, None);
    let gid = ws.topology.alloc_group_id();
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: true,
        persistent: false,
    });
    ws.topology.rail_order.push(RailItemDto::Group(gid));
    let (tab2, s2) = add_headless_tab(&mut ws, Some(gid));
    let s3 = ws.alloc_session_id();
    let p3 = ws.topology.alloc_pane_id();
    ws.sessions.insert(
        s3,
        ServerSession {
            id: s3,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "s3".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: Some(ProgramStatusKind::Error),
            pending_command_status: None,
            pending_program_status: Some(ProgramStatusKind::Error),
            needs_attention: true,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == tab2)
        .unwrap()
        .split_focused(p3, s3, SplitAxisDto::Vertical);
    ws.sessions.get_mut(&s2).unwrap().program_status = Some(ProgramStatusKind::WaitingInput);
    ws.sessions.get_mut(&s2).unwrap().needs_attention = true;
    ws.sessions.get_mut(&s1).unwrap().program_status = Some(ProgramStatusKind::Running);
    ws.topology.active_tab = Some(tab1);

    // Tab 2 rolls up waiting_input > error.
    let topo = ws.topology();
    let tab2_summary = topo.tabs.iter().find(|t| t.id == tab2).unwrap();
    assert_eq!(
        tab2_summary.program_status,
        Some(ProgramStatusKind::WaitingInput)
    );
    assert!(tab2_summary.needs_attention);

    // Empty attention set is a no-op when only tab2 panes need attention and we cycle through them.
    assert!(ws.next_attention_pane());
    assert_eq!(ws.topology.active_tab, Some(tab2));
    assert!(
        !ws.topology
            .groups
            .iter()
            .find(|g| g.id == gid)
            .unwrap()
            .collapsed
    );
    assert_eq!(ws.topology.active_session_id(), Some(s2));
    assert!(!ws.sessions[&s2].needs_attention);

    // Next cycle moves to sibling pane s3 in pre-order and clears its attention.
    assert!(ws.next_attention_pane());
    assert_eq!(ws.topology.active_tab, Some(tab2));
    assert_eq!(ws.topology.active_session_id(), Some(s3));
    assert!(!ws.sessions[&s3].needs_attention);

    // No remaining attention panes -> no-op.
    assert!(!ws.next_attention_pane());
}

fn test_workspace() -> ServerWorkspace {
    ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    )
}

fn drain_search(ws: &mut ServerWorkspace) -> ServerMessage {
    let mut last = None;
    for _ in 0..5000 {
        if !ws.has_pending_search() {
            break;
        }
        if let Some(msg) = ws.advance_search().into_iter().last() {
            last = Some(msg);
        }
    }
    assert!(
        !ws.has_pending_search(),
        "cooperative search did not finish"
    );
    last.expect("expected search completion message")
}

#[test]
fn cooperative_multi_pane_search_orders_wraps_scrolls_and_expands_collapsed_groups() {
    use harbor_ipc::protocol::{SearchOptionsDto, SearchScopeDto, SearchStatusDto, SearchStepDto};
    let now = Instant::now();
    let mut ws = test_workspace();
    let (tab1, s1) = add_headless_tab(&mut ws, None);
    let s1b = ws.alloc_session_id();
    let p1b = ws.topology.alloc_pane_id();
    ws.sessions.insert(
        s1b,
        ServerSession {
            id: s1b,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(4, 24),
            title: "s1b".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 4, cols: 24 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == tab1)
        .unwrap()
        .split_focused(p1b, s1b, SplitAxisDto::Vertical);

    let gid = ws.topology.alloc_group_id();
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Collapsed".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: true,
        persistent: false,
    });
    ws.topology.rail_order.push(RailItemDto::Group(gid));
    let (tab2, s2) = add_headless_tab(&mut ws, Some(gid));
    ws.topology.normalize_tab_order();
    ws.topology.active_tab = Some(tab1);
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == tab1)
        .unwrap()
        .focused_pane = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == tab1)
        .unwrap()
        .panes[0]
        .id;

    // Seed matches in all three panes; s2 has scrollback so navigation must scroll up.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_str("alpha one\r\n");
    ws.sessions
        .get_mut(&s1b)
        .unwrap()
        .terminal
        .put_str("ALPHA two\r\n");
    {
        let term = &mut ws.sessions.get_mut(&s2).unwrap().terminal;
        term.put_str("Alpha three\r\n");
        for i in 0..12 {
            term.put_str(&format!("filler {i}\r\n"));
        }
    }

    let ci = SearchOptionsDto {
        case_sensitive: false,
        regex: false,
    };

    // CurrentPane sees only s1 (1 match).
    let start = ws.search_query(
        s1,
        Some("alpha"),
        ci,
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    assert!(matches!(
        start.messages.as_slice(),
        [ServerMessage::SearchMatches {
            status: SearchStatusDto::Searching,
            ..
        }]
    ));
    let done = drain_search(&mut ws);
    assert!(matches!(
        done,
        ServerMessage::SearchMatches {
            status: SearchStatusDto::Complete,
            total: 1,
            active_session_id: Some(sid),
            active_index: Some(0),
            ..
        } if sid == s1
    ));

    // CurrentTab sees s1 then s1b (2 matches).
    let _ = ws.search_query(s1, Some("alpha"), ci, SearchScopeDto::CurrentTab, None, now);
    let done = drain_search(&mut ws);
    assert!(matches!(
        done,
        ServerMessage::SearchMatches {
            status: SearchStatusDto::Complete,
            total: 2,
            ..
        }
    ));

    // AllTabs sees s1 -> s1b -> s2 (3 matches), wraps, switches focus, scrolls, and expands gid.
    let _ = ws.search_query(s1, Some("alpha"), ci, SearchScopeDto::AllTabs, None, now);
    let done = drain_search(&mut ws);
    let ServerMessage::SearchMatches {
        status,
        total,
        session_spans,
        ..
    } = done
    else {
        panic!("expected SearchMatches");
    };
    assert_eq!(status, SearchStatusDto::Complete);
    assert_eq!(total, 3);
    // s1 and s1b are visible in the viewport; s2's match is off-screen in scrollback until stepped.
    assert_eq!(session_spans.len(), 2);

    let step1 = ws.search_query(
        s1,
        Some("alpha"),
        ci,
        SearchScopeDto::AllTabs,
        Some(SearchStepDto::Next),
        now,
    );
    assert!(step1.topology_changed);
    assert_eq!(ws.topology.active_session_id(), Some(s1b));

    let step2 = ws.search_query(
        s1b,
        Some("alpha"),
        ci,
        SearchScopeDto::AllTabs,
        Some(SearchStepDto::Next),
        now,
    );
    assert!(step2.topology_changed);
    assert_eq!(ws.topology.active_tab, Some(tab2));
    assert_eq!(ws.topology.active_session_id(), Some(s2));
    assert!(
        !ws.topology
            .groups
            .iter()
            .find(|g| g.id == gid)
            .unwrap()
            .collapsed
    );
    assert!(ws.sessions[&s2].terminal.screen().scroll_count() > 0);

    // Wrap forward back to s1.
    let step3 = ws.search_query(
        s2,
        Some("alpha"),
        ci,
        SearchScopeDto::AllTabs,
        Some(SearchStepDto::Next),
        now,
    );
    assert!(step3.topology_changed);
    assert_eq!(ws.topology.active_session_id(), Some(s1));

    // Wrap backward to s2.
    let prev = ws.search_query(
        s1,
        Some("alpha"),
        ci,
        SearchScopeDto::AllTabs,
        Some(SearchStepDto::Previous),
        now,
    );
    assert!(prev.topology_changed);
    assert_eq!(ws.topology.active_session_id(), Some(s2));
}

#[test]
fn search_global_cap_errors_stale_text_and_session_close_pruning() {
    use harbor_ipc::protocol::{SearchOptionsDto, SearchScopeDto, SearchStatusDto, SearchStepDto};
    let now = Instant::now();
    let mut ws = test_workspace();
    let (_tab1, s1) = add_headless_tab(&mut ws, None);
    let (_tab2, s2) = add_headless_tab(&mut ws, None);
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_str(&"a".repeat(700));
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_str(&"a".repeat(700));

    let literal = SearchOptionsDto::default();
    let _ = ws.search_query(s1, Some("a"), literal, SearchScopeDto::AllTabs, None, now);
    let done = drain_search(&mut ws);
    assert!(matches!(
        done,
        ServerMessage::SearchMatches {
            status: SearchStatusDto::Partial,
            total: 1024,
            ..
        }
    ));

    // Invalid and oversized regex return structured errors and clear highlights.
    let regex_opts = SearchOptionsDto {
        case_sensitive: true,
        regex: true,
    };
    let invalid = ws.search_query(
        s1,
        Some("[unclosed"),
        regex_opts,
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    assert!(matches!(
        invalid.messages.as_slice(),
        [ServerMessage::SearchMatches {
            status: SearchStatusDto::InvalidRegex,
            total: 0,
            session_spans,
            ..
        }] if session_spans.is_empty()
    ));
    let too_large = ws.search_query(
        s1,
        Some("a{1000}{1000}"),
        regex_opts,
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    assert!(matches!(
        too_large.messages.as_slice(),
        [ServerMessage::SearchMatches {
            status: SearchStatusDto::RegexTooLarge,
            total: 0,
            session_spans,
            ..
        }] if session_spans.is_empty()
    ));

    // Mutating the sole matched text prevents stale navigation.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_str("\x1b[2J\x1b[Hneedle");
    let _ = ws.search_query(
        s1,
        Some("needle"),
        literal,
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    let _ = drain_search(&mut ws);
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_str("\x1b[2J\x1b[Hgone");
    let stale_step = ws.search_query(
        s1,
        Some("needle"),
        literal,
        SearchScopeDto::CurrentPane,
        Some(SearchStepDto::Next),
        now,
    );
    assert!(matches!(
        stale_step.messages.as_slice(),
        [ServerMessage::SearchMatches {
            total: 0,
            active_index: None,
            ..
        }]
    ));

    // Closing a session prunes its matches and marks search update dirty.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_str("\x1b[2J\x1b[Hkeep");
    let _ = ws.search_query(
        s2,
        Some("keep"),
        literal,
        SearchScopeDto::AllTabs,
        None,
        now,
    );
    let _ = drain_search(&mut ws);
    assert!(ws.prune_search_session(s2));
    let dirty = ws.take_dirty_search_update().expect("dirty update");
    assert!(matches!(
        dirty,
        ServerMessage::SearchMatches { total: 0, .. }
    ));
}

#[test]
fn close_tab_and_retire_all_clear_notification_limiter_and_cycle_respects_maximize() {
    let s1 = SessionIdDto(1);
    let s2 = SessionIdDto(2);
    let p1 = PaneIdDto(1);
    let p2 = PaneIdDto(2);
    let tree = PaneTree::Split {
        axis: SplitAxisDto::Vertical,
        ratio: 0.5,
        first: Box::new(PaneTree::Leaf {
            pane_id: p1,
            session_id: s1,
        }),
        second: Box::new(PaneTree::Leaf {
            pane_id: p2,
            session_id: s2,
        }),
    };
    let mut ws = workspace_with_tree(tree, p1);
    let now = Instant::now();
    for _ in 0..crate::notification_rate_limit::DEFAULT_PER_SESSION_LIMIT {
        assert!(ws.notification_limiter.allow(s1, now));
        assert!(ws.notification_limiter.allow(s2, now));
    }
    assert!(!ws.notification_limiter.allow(s1, now));
    assert!(!ws.notification_limiter.allow(s2, now));

    // Next/Previous cycling auto-restores a maximized pane and moves focus.
    ws.topology.tabs[0].maximized_pane = Some(p1);
    assert_eq!(
        ws.execute_pane_action(
            harbor_ipc::protocol::PaneActionDto::Next,
            &(std::sync::mpsc::channel().0),
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert_eq!(ws.topology.tabs[0].focused_pane, p2);
    ws.topology.tabs[0].maximized_pane = Some(p2);
    assert_eq!(
        ws.execute_pane_action(
            harbor_ipc::protocol::PaneActionDto::Previous,
            &(std::sync::mpsc::channel().0),
        )
        .unwrap(),
        (true, false)
    );
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert_eq!(ws.topology.tabs[0].focused_pane, p1);

    // Closing a tab clears per-session notification limiter state for every retired session.
    assert!(ws.close_tab(TabIdDto(1)));
    assert!(ws.notification_limiter.allow(s1, now));
    assert!(ws.notification_limiter.allow(s2, now));

    // retire_all clears pending_quick_save too.
    ws.pending_quick_save = Some(
        crate::profile_save::SaveTransaction::begin(
            std::env::temp_dir().join("harbor-dummy-retire-all.toml"),
        )
        .unwrap(),
    );
    ws.retire_all();
    assert!(ws.pending_quick_save.is_none());
}

fn test_workspace_for_persistence(
    restore_session: bool,
) -> (tempfile::TempDir, ServerWorkspace, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let state_path = harbor_config::workspace_state_path_in_dir(dir.path(), None);
    let mut settings = harbor_config::Settings::default();
    settings.workspace.restore_session = restore_session;
    settings.shell.environment.insert(
        "HARBOR_SECRET_ENV".to_owned(),
        "super-secret-value".to_owned(),
    );
    let ws = ServerWorkspace::new_with_instance_key(
        Some(config_path),
        harbor_config::SettingsLoad {
            settings,
            diagnostics: Vec::new(),
        },
        None,
    );
    (dir, ws, state_path)
}

#[test]
fn workspace_persistence_opt_out_never_writes_state_file() {
    let (_dir, mut ws, state_path) = test_workspace_for_persistence(false);
    let (_tab1, _s1) = add_headless_tab(&mut ws, None);
    ws.mark_workspace_state_dirty(Instant::now());
    assert!(ws.persistence.deadline().is_none());
    assert!(ws.persistence.deadline().is_none());

    ws.poll_workspace_state_save(Instant::now() + WORKSPACE_SAVE_DEBOUNCE * 2);
    ws.flush_workspace_state_if_enabled();
    assert!(!state_path.exists());
}

#[test]
fn workspace_capture_records_profile_id_and_validated_local_cwd_only() {
    let (dir, mut ws, state_path) = test_workspace_for_persistence(true);
    let local_dir = dir.path().join("proj");
    std::fs::create_dir_all(&local_dir).unwrap();
    let (tab1, s1) = add_headless_tab(&mut ws, None);
    let (tab2, s2) = add_headless_tab(&mut ws, None);
    ws.topology.active_tab = Some(tab2);
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == tab1)
        .unwrap()
        .broadcast_input = true;
    ws.sessions.get_mut(&s1).unwrap().profile_id = harbor_config::ProfileId::new("dev-pwsh");
    let osc99_local = format!("\x1b]9;9;{}\x07", local_dir.display());
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(osc99_local.as_bytes());
    let _ = ws.drain_session_output(s1, false, false, Instant::now());
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]7;file://remote-host.example/srv/secret-path\x07");
    let _ = ws.drain_session_output(s2, false, false, Instant::now());

    ws.flush_workspace_state_if_enabled();
    let raw = std::fs::read_to_string(&state_path).unwrap();
    assert!(!raw.contains("HARBOR_SECRET_ENV"));
    assert!(!raw.contains("super-secret-value"));
    assert!(!raw.contains("broadcast_input"));
    assert!(!raw.contains("remote-host.example"));
    assert!(!raw.contains("/srv/secret-path"));

    let loaded = crate::workspace_state::load_persisted_workspace(&state_path).unwrap();
    assert_eq!(loaded.tabs.len(), 2);
    assert_eq!(loaded.active_tab, Some(tab2));
    assert_eq!(
        loaded.tabs[0].panes[0].profile_id.as_deref(),
        Some("dev-pwsh")
    );
    assert!(loaded.tabs[0].panes[0].cwd.is_some());
    assert_eq!(loaded.tabs[1].panes[0].profile_id, None);
    assert_eq!(loaded.tabs[1].panes[0].cwd, None);
}

#[test]
fn workspace_persistence_coalesces_debounce_and_ignores_plain_pty_output() {
    let (dir, mut ws, state_path) = test_workspace_for_persistence(true);
    let (_tab1, s1) = add_headless_tab(&mut ws, None);
    let (tab2, _s2) = add_headless_tab(&mut ws, None);
    let t0 = Instant::now();

    assert!(ws.activate_tab(tab2));
    ws.persistence
        .set_deadline(Some(t0 + WORKSPACE_SAVE_DEBOUNCE));
    assert!(ws.persistence.deadline().is_some());
    assert!(!state_path.exists());

    // Deadline is exposed to the event loop and does not write early.
    assert_eq!(ws.earliest_deadline(), Some(t0 + WORKSPACE_SAVE_DEBOUNCE));
    ws.poll_workspace_state_save(t0 + WORKSPACE_SAVE_DEBOUNCE - Duration::from_millis(1));
    assert!(!state_path.exists());

    // Firing at the deadline persists once and clears dirty state.
    ws.poll_workspace_state_save(t0 + WORKSPACE_SAVE_DEBOUNCE);
    assert!(state_path.exists());
    assert!(ws.persistence.deadline().is_none());
    assert!(ws.persistence.deadline().is_none());

    // Plain PTY output without a CWD change does not mark dirty.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"hello world\r\n");
    let _ = ws.drain_session_output(s1, false, false, t0 + Duration::from_secs(2));
    assert!(ws.persistence.deadline().is_none());

    // Validated local CWD change via OSC 9;9 marks dirty.
    let local_dir = dir.path().join("cwd-hit");
    std::fs::create_dir_all(&local_dir).unwrap();
    let osc99 = format!("\x1b]9;9;{}\x07", local_dir.display());
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(osc99.as_bytes());
    let _ = ws.drain_session_output(s1, false, false, t0 + Duration::from_secs(3));
    assert!(ws.persistence.deadline().is_some());
}

#[test]
fn workspace_persistence_flushes_empty_snapshot_on_last_tab_close_and_survives_bad_path() {
    let (_dir, mut ws, state_path) = test_workspace_for_persistence(true);
    let (tab1, _s1) = add_headless_tab(&mut ws, None);
    ws.topology.active_tab = Some(tab1);
    ws.flush_workspace_state_if_enabled();
    assert_eq!(
        crate::workspace_state::load_persisted_workspace(&state_path)
            .unwrap()
            .tabs
            .len(),
        1
    );

    // Closing the last tab immediately persists an empty snapshot.
    assert!(ws.close_tab(tab1));
    let empty = crate::workspace_state::load_persisted_workspace(&state_path).unwrap();
    assert!(empty.tabs.is_empty());
    assert!(empty.active_tab.is_none());

    // Pointing workspace_state_path at an existing directory logs a warning without panicking.
    let bad_dir = tempfile::tempdir().unwrap();
    ws.persistence
        .set_workspace_state_path(Some(bad_dir.path().to_path_buf()));
    ws.flush_workspace_state_if_enabled();
}

#[test]
fn workspace_restore_cwd_fallback_chain_and_profile_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let saved_dir = dir.path().join("saved");
    let group_dir = dir.path().join("group");
    let shell_dir = dir.path().join("shell");
    let profile_dir = dir.path().join("profile");
    for p in [&saved_dir, &group_dir, &shell_dir, &profile_dir] {
        std::fs::create_dir_all(p).unwrap();
    }
    let missing_dir = dir.path().join("deleted");

    let mut settings = harbor_config::Settings::default();
    settings.workspace.restore_session = true;
    settings.shell.directory = Some(shell_dir.clone());
    let profile = harbor_config::SessionProfile {
        name: "Dev".to_owned(),
        launch: harbor_config::ShellSettings {
            program: Some("cmd.exe".to_owned()),
            directory: Some(profile_dir.clone()),
            ..harbor_config::ShellSettings::default()
        },
        project: None,
        integration: None,
        exit_behavior: None,
    };
    settings
        .profiles
        .insert(harbor_config::ProfileId::new("dev").unwrap(), profile);

    let mut ws = ServerWorkspace::new_with_instance_key(
        Some(dir.path().join("config.toml")),
        harbor_config::SettingsLoad {
            settings,
            diagnostics: Vec::new(),
        },
        None,
    );

    // 1. Valid saved local CWD wins over group/shell/profile dirs.
    let (cmd, pid) =
        ws.resolve_restored_pane_command(Some("dev"), saved_dir.to_str(), group_dir.to_str());
    assert_eq!(pid.as_ref().map(|p| p.as_str()), Some("dev"));
    assert_eq!(cmd.program.as_deref(), Some("cmd.exe"));
    assert_eq!(
        cmd.directory.as_deref(),
        Some(
            harbor_pty::inspect_local_directory(saved_dir.clone())
                .unwrap()
                .path()
        )
    );

    // 2. Missing saved CWD falls back to group.default_directory.
    let (cmd, pid) =
        ws.resolve_restored_pane_command(None, missing_dir.to_str(), group_dir.to_str());
    assert!(pid.is_none());
    assert_eq!(cmd.directory.as_deref(), Some(group_dir.as_path()));

    // 3. Missing saved CWD and missing group dir fall back to [shell].directory.
    let (cmd, _) =
        ws.resolve_restored_pane_command(None, missing_dir.to_str(), missing_dir.to_str());
    assert_eq!(cmd.directory.as_deref(), Some(shell_dir.as_path()));

    // 4. Missing saved CWD, missing group dir, and missing shell dir fall back to default (~).
    ws.settings.shell.directory = Some(missing_dir.clone());
    let (cmd, _) =
        ws.resolve_restored_pane_command(None, missing_dir.to_str(), missing_dir.to_str());
    assert_eq!(
        cmd.directory,
        harbor_config::default_launch_directory().ok()
    );

    // 5. Missing profile_id falls back to default shell and queues a non-blocking notice.
    let (cmd, pid) =
        ws.resolve_restored_pane_command(Some("removed-profile"), saved_dir.to_str(), None);
    assert!(pid.is_none());
    assert_eq!(cmd.program, ws.settings.shell.program);
    let notices = ws.take_pending_startup_notices();
    assert_eq!(notices.len(), 1);
    assert!(matches!(
        &notices[0],
        HostEffectDto::Notice {
            is_error: false,
            message,
        } if message.contains("removed-profile")
    ));
}

#[test]
fn workspace_restore_opt_out_and_malformed_state_leave_workspace_empty() {
    let (_dir, mut ws_off, state_path) = test_workspace_for_persistence(false);
    let snapshot = crate::workspace_state::PersistedWorkspace {
        groups: Vec::new(),
        rail_order: vec![RailItemDto::Tab(TabIdDto(3))],
        tabs: vec![crate::workspace_state::PersistedTab {
            id: TabIdDto(3),
            group_id: None,
            custom_title: None,
            color_tag: None,
            pinned: false,
            focused_pane: PaneIdDto(7),
            maximized_pane: None,
            tree: crate::workspace_state::PersistedPaneNode::Leaf {
                pane_id: PaneIdDto(7),
            },
            panes: vec![crate::workspace_state::PersistedPane {
                id: PaneIdDto(7),
                profile_id: None,
                cwd: None,
                resume: None,
            }],
        }],
        active_tab: Some(TabIdDto(3)),
    };
    crate::workspace_state::save_persisted_workspace(&state_path, &snapshot).unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    ws_off.restore_workspace_if_enabled(&tx);
    assert!(ws_off.is_empty());

    let (_dir2, mut ws_on, bad_path) = test_workspace_for_persistence(true);
    std::fs::write(&bad_path, "{corrupt json").unwrap();
    ws_on.restore_workspace_if_enabled(&tx);
    assert!(ws_on.is_empty());
    assert!(ws_on.persistence.cold_restore_attempted());
}

#[test]
fn workspace_restore_reconciles_groups_resets_broadcast_advances_ids_and_ignores_resume() {
    use crate::workspace_state::{
        PersistedPane, PersistedPaneNode, PersistedTab, PersistedWorkspace,
        PersistedWorkspaceGroup, ReservedJson,
    };
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let group_state_path = harbor_config::tab_groups_path_in_dir(dir.path(), None);
    let state_path = harbor_config::workspace_state_path_in_dir(dir.path(), None);

    // Seed tab-groups.json with persistent group 5.
    crate::group_state::save_persisted_groups(
        &group_state_path,
        &[crate::group_state::PersistedTabGroup {
            id: GroupIdDto(5),
            name: "Authoritative".to_owned(),
            default_directory: None,
            color_tag: Some(harbor_ipc::protocol::TabColorTagDto::Cyan),
            collapsed: true,
        }],
    )
    .unwrap();

    // Seed workspace-state.json with duplicate persistent group 5, temp group 8 (with tab 12),
    // ungrouped tab 9 with split ratio 0.3, focused pane 22, maximized pane 21, reserved resume,
    // and missing profile.
    let snapshot = PersistedWorkspace {
        groups: vec![
            PersistedWorkspaceGroup {
                id: GroupIdDto(5),
                name: "StaleCopy".to_owned(),
                default_directory: None,
                color_tag: None,
                collapsed: false,
                persistent: true,
            },
            PersistedWorkspaceGroup {
                id: GroupIdDto(8),
                name: "TempWithTab".to_owned(),
                default_directory: None,
                color_tag: Some(harbor_ipc::protocol::TabColorTagDto::Purple),
                collapsed: false,
                persistent: false,
            },
        ],
        rail_order: vec![
            RailItemDto::Tab(TabIdDto(9)),
            RailItemDto::Group(GroupIdDto(8)),
            RailItemDto::Group(GroupIdDto(5)),
        ],
        tabs: vec![
            PersistedTab {
                id: TabIdDto(9),
                group_id: None,
                custom_title: Some("Restored Tab".to_owned()),
                color_tag: Some(harbor_ipc::protocol::TabColorTagDto::Orange),
                pinned: true,
                focused_pane: PaneIdDto(22),
                maximized_pane: Some(PaneIdDto(21)),
                tree: PersistedPaneNode::Split {
                    axis: SplitAxisDto::Horizontal,
                    ratio: 0.3,
                    first: Box::new(PersistedPaneNode::Leaf {
                        pane_id: PaneIdDto(21),
                    }),
                    second: Box::new(PersistedPaneNode::Leaf {
                        pane_id: PaneIdDto(22),
                    }),
                },
                panes: vec![
                    PersistedPane {
                        id: PaneIdDto(21),
                        profile_id: Some("gone".to_owned()),
                        cwd: None,
                        resume: Some(ReservedJson::Object(vec![(
                            "protocol".to_owned(),
                            ReservedJson::Number("7577".to_owned()),
                        )])),
                    },
                    PersistedPane {
                        id: PaneIdDto(22),
                        profile_id: None,
                        cwd: None,
                        resume: None,
                    },
                ],
            },
            PersistedTab {
                id: TabIdDto(12),
                group_id: Some(GroupIdDto(8)),
                custom_title: None,
                color_tag: None,
                pinned: false,
                focused_pane: PaneIdDto(30),
                maximized_pane: None,
                tree: PersistedPaneNode::Leaf {
                    pane_id: PaneIdDto(30),
                },
                panes: vec![PersistedPane {
                    id: PaneIdDto(30),
                    profile_id: None,
                    cwd: None,
                    resume: None,
                }],
            },
        ],
        active_tab: Some(TabIdDto(9)),
    };
    crate::workspace_state::save_persisted_workspace(&state_path, &snapshot).unwrap();

    let mut settings = harbor_config::Settings::default();
    settings.workspace.restore_session = true;
    let mut ws = ServerWorkspace::new_with_instance_key(
        Some(config_path),
        harbor_config::SettingsLoad {
            settings,
            diagnostics: Vec::new(),
        },
        None,
    );
    let (tx, _rx) = std::sync::mpsc::channel();
    ws.restore_workspace_if_enabled(&tx);

    // Group 5 appears exactly once with authoritative tab-groups.json metadata; group 8 restored.
    assert_eq!(ws.topology.groups.len(), 2);
    let g5 = ws
        .topology
        .groups
        .iter()
        .find(|g| g.id == GroupIdDto(5))
        .unwrap();
    assert_eq!(g5.name, "Authoritative");
    assert!(g5.persistent);
    assert!(g5.collapsed);
    let g8 = ws
        .topology
        .groups
        .iter()
        .find(|g| g.id == GroupIdDto(8))
        .unwrap();
    assert_eq!(g8.name, "TempWithTab");
    assert!(!g8.persistent);

    assert_eq!(
        ws.topology.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(9)),
            RailItemDto::Group(GroupIdDto(8)),
            RailItemDto::Group(GroupIdDto(5)),
        ]
    );
    assert_eq!(ws.topology.active_tab, Some(TabIdDto(9)));
    let tab9 = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(9))
        .unwrap();
    assert_eq!(tab9.focused_pane, PaneIdDto(22));
    assert_eq!(tab9.maximized_pane, Some(PaneIdDto(21)));
    assert!(!tab9.broadcast_input);
    assert!(matches!(
        &tab9.tree,
        PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio,
            ..
        } if (*ratio - 0.3).abs() < 1e-4
    ));

    // ID counters advance strictly past restored IDs.
    assert!(ws.topology.next_group_id > 8);
    assert!(ws.topology.next_tab_id > 12);
    assert!(ws.topology.next_pane_id > 30);

    // Missing profile emitted a non-blocking notice.
    let notices = ws.take_pending_startup_notices();
    assert_eq!(notices.len(), 1);
    assert!(matches!(
        &notices[0],
        HostEffectDto::Notice { is_error: false, message } if message.contains("gone")
    ));

    // Cleanly retire spawned PTY sessions.
    ws.retire_all();
}

#[test]
fn server_resolves_reusable_shell_commands_env_dirs_and_policies() {
    let dir = tempfile::tempdir().unwrap();
    let default_dir = dir.path().join("default_dir");
    let profile_dir = dir.path().join("profile_dir");
    let group_dir = dir.path().join("group_dir");
    let saved_dir = dir.path().join("saved_dir");
    for p in [&default_dir, &profile_dir, &group_dir, &saved_dir] {
        std::fs::create_dir_all(p).unwrap();
    }
    let config_path = dir.path().join("config.toml");
    let toml = format!(
        r#"
[shells.pwsh_base]
program = "pwsh.exe"
args = ["-NoLogo"]
[shells.pwsh_base.environment]
BASE = "from-shell"
OVERRIDE = "shell"

[shell]
shell = "pwsh_base"
extra_args = ["-NoProfile"]
directory = {default_dir:?}
[shell.environment]
OVERRIDE = "default-shell"

[profiles.inherit]
name = "Inherit"
shell = "pwsh_base"

[profiles.append]
name = "Append"
shell = "pwsh_base"
extra_args = ["-NoProfile"]
directory = {profile_dir:?}
[profiles.append.environment]
OVERRIDE = "profile"
EXTRA = "1"

[profiles.replace]
name = "Replace"
shell = "pwsh_base"
args = ["-Command", "echo hi"]

[profiles.clear]
name = "Clear"
shell = "pwsh_base"
args = []
"#,
        default_dir = default_dir,
        profile_dir = profile_dir,
    );
    std::fs::write(&config_path, toml).unwrap();

    let loaded = harbor_config::load_candidate_from_path(&config_path).unwrap();
    assert!(loaded.diagnostics.is_empty(), "{loaded:?}");
    let mut ws = ServerWorkspace::new(Some(config_path), loaded);
    ws.topology.groups.push(ServerTabGroup {
        id: GroupIdDto(1),
        name: "Work".to_owned(),
        default_directory: Some(group_dir.to_string_lossy().into_owned()),
        color_tag: None,
        collapsed: false,
        persistent: false,
    });

    // 1. Default [shell] resolves with LegacyFallback.
    let default_cmd = ws.default_shell_command();
    assert_eq!(
        default_cmd.executable_policy,
        harbor_pty::ExecutablePolicy::LegacyFallback
    );
    assert_eq!(default_cmd.program.as_deref(), Some("pwsh.exe"));
    assert_eq!(default_cmd.args, ["-NoLogo", "-NoProfile"]);
    assert_eq!(
        default_cmd.directory.as_deref(),
        Some(default_dir.as_path())
    );
    assert_eq!(default_cmd.environment["BASE"], "from-shell");
    assert_eq!(default_cmd.environment["OVERRIDE"], "default-shell");

    // 2. Named profiles resolve with Strict policy, args semantics, env merging, and dir precedence.
    let (inherit_cmd, _) = ws
        .resolve_profile_launch("inherit", None, Some(GroupIdDto(1)), None)
        .unwrap();
    assert_eq!(
        inherit_cmd.executable_policy,
        harbor_pty::ExecutablePolicy::Strict
    );
    assert_eq!(inherit_cmd.program.as_deref(), Some("pwsh.exe"));
    assert_eq!(inherit_cmd.args, ["-NoLogo"]);
    assert_eq!(inherit_cmd.directory.as_deref(), Some(group_dir.as_path()));
    assert_eq!(inherit_cmd.environment["BASE"], "from-shell");
    assert_eq!(inherit_cmd.environment["OVERRIDE"], "shell");

    let (append_cmd, _) = ws
        .resolve_profile_launch("append", None, Some(GroupIdDto(1)), None)
        .unwrap();
    assert_eq!(
        append_cmd.executable_policy,
        harbor_pty::ExecutablePolicy::Strict
    );
    assert_eq!(append_cmd.args, ["-NoLogo", "-NoProfile"]);
    assert_eq!(append_cmd.directory.as_deref(), Some(profile_dir.as_path()));
    assert_eq!(append_cmd.environment["BASE"], "from-shell");
    assert_eq!(append_cmd.environment["OVERRIDE"], "profile");
    assert_eq!(append_cmd.environment["EXTRA"], "1");

    let (replace_cmd, _) = ws
        .resolve_profile_launch("replace", None, None, None)
        .unwrap();
    assert_eq!(replace_cmd.args, ["-Command", "echo hi"]);

    let (clear_cmd, _) = ws
        .resolve_profile_launch("clear", None, None, None)
        .unwrap();
    assert!(clear_cmd.args.is_empty());

    // 3. Cold-start restore resolves shell-backed profile with Strict policy and saved cwd.
    let (restored_cmd, restored_pid) =
        ws.resolve_restored_pane_command(Some("append"), saved_dir.to_str(), group_dir.to_str());
    assert_eq!(restored_pid.as_ref().map(|p| p.as_str()), Some("append"));
    assert_eq!(
        restored_cmd.executable_policy,
        harbor_pty::ExecutablePolicy::Strict
    );
    assert_eq!(restored_cmd.program.as_deref(), Some("pwsh.exe"));
    assert_eq!(restored_cmd.args, ["-NoLogo", "-NoProfile"]);
    assert_eq!(restored_cmd.environment["BASE"], "from-shell");
    assert_eq!(restored_cmd.environment["OVERRIDE"], "profile");
    assert_eq!(
        restored_cmd.directory.as_deref(),
        Some(
            harbor_pty::inspect_local_directory(saved_dir.clone())
                .unwrap()
                .path()
        )
    );

    // 4. ConfigUpdateDto.profiles exposes resolved profiles only (not [shells.<id>] directly).
    let dto = ws.config_dto();
    assert_eq!(dto.profiles.len(), 4);
    assert!(!dto.profiles.contains_key("pwsh_base"));
    assert_eq!(
        dto.profiles["append"].launch.args,
        ["-NoLogo", "-NoProfile"]
    );
}

#[test]
fn split_focused_selects_new_pane_and_clears_maximized_in_topology() {
    let mut ws = workspace_with_tree(leaf(1), PaneIdDto(1));
    ws.topology.tabs[0].maximized_pane = Some(PaneIdDto(1));

    assert!(ws.topology.tabs[0].split_focused(
        PaneIdDto(2),
        SessionIdDto(2),
        SplitAxisDto::Horizontal
    ));
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);

    let topo = ws.topology();
    assert_eq!(topo.tabs.len(), 1);
    assert_eq!(topo.tabs[0].focused_pane, PaneIdDto(2));
    assert_eq!(topo.tabs[0].maximized_pane, None);

    assert!(ws.topology.tabs[0].split_focused(
        PaneIdDto(3),
        SessionIdDto(3),
        SplitAxisDto::Vertical
    ));
    let topo = ws.topology();
    assert_eq!(topo.tabs[0].focused_pane, PaneIdDto(3));
    assert_eq!(topo.tabs[0].maximized_pane, None);
}

#[test]
fn scratchpad_cwd_inheritance_prefers_active_pane_then_shell_dir_then_home() {
    fn osc7_wd(uri: &str) -> harbor_terminal::events::WorkingDirectoryMetadata {
        let mut terminal = harbor_terminal::Terminal::new_headless(4, 80);
        terminal.put_str(&format!("\x1b]7;{uri}\x1b\\"));
        terminal
            .drain_output_events()
            .into_iter()
            .find_map(|event| match event {
                TerminalOutputEvent::WorkingDirectoryChanged(meta) => Some(meta),
                _ => None,
            })
            .expect("expected WorkingDirectoryChanged from OSC 7")
    }

    let temp = tempfile::tempdir().unwrap();
    let shell_dir_raw = temp.path().join("shell-dir");
    let pane_dir_raw = temp.path().join("pane-dir");
    std::fs::create_dir_all(&shell_dir_raw).unwrap();
    std::fs::create_dir_all(&pane_dir_raw).unwrap();
    let shell_dir = canonical_dos_path(&shell_dir_raw);
    let pane_dir = canonical_dos_path(&pane_dir_raw);

    let (mut ws, active_sid) = test_workspace_with_headless_session();
    ws.settings.shell.directory = Some(shell_dir.clone());

    // Without active-pane CWD, falls back to [shell].directory.
    let (cmd, pinned) = ws.resolve_scratchpad_command();
    assert!(pinned.is_none());
    assert_eq!(cmd.directory.as_deref(), Some(shell_dir.as_path()));

    // With validated local CWD on active pane, inherits active pane's CWD.
    let local_uri = format!(
        "file:///{}",
        pane_dir
            .to_string_lossy()
            .replace('\\', "/")
            .replace('%', "%25")
            .replace(' ', "%20")
    );
    ws.sessions.get_mut(&active_sid).unwrap().working_directory = Some(osc7_wd(&local_uri));
    let (cmd, pinned) = ws.resolve_scratchpad_command();
    assert!(pinned.is_some());
    assert_eq!(cmd.directory.as_deref(), Some(pane_dir.as_path()));

    // Non-local active pane CWD falls back to [shell].directory -> ~.
    ws.sessions.get_mut(&active_sid).unwrap().working_directory =
        Some(osc7_wd("file://remote-host/srv/work"));
    let (cmd, _) = ws.resolve_scratchpad_command();
    assert_eq!(cmd.directory.as_deref(), Some(shell_dir.as_path()));

    ws.settings.shell.directory = None;
    let (cmd, _) = ws.resolve_scratchpad_command();
    assert_eq!(
        cmd.directory,
        harbor_config::default_launch_directory().ok()
    );
}

#[test]
fn scratchpad_lifecycle_isolation_promote_and_persistence_exclusion() {
    use harbor_ipc::protocol::ScratchpadActionDto;

    let temp = tempfile::tempdir().unwrap();
    let mut loaded = harbor_config::SettingsLoad {
        settings: harbor_config::Settings::default(),
        diagnostics: Vec::new(),
    };
    loaded.settings.workspace.restore_session = true;
    let mut ws = ServerWorkspace::new(Some(temp.path().join("config.toml")), loaded);
    let (wake_tx, _wake_rx) = std::sync::mpsc::channel();

    // Seed one regular tab with headless session and a second tab.
    let (tab1_id, _) = ws.create_tab(None, &wake_tx).unwrap();
    let (tab2_id, _) = ws.create_tab(None, &wake_tx).unwrap();
    ws.activate_tab(tab1_id);
    ws.persistence.set_deadline(None);

    // EnsureOpen spawns a single server-owned scratchpad outside tabs/rail_order.
    let (changed, spawned) = ws
        .execute_scratchpad_action(ScratchpadActionDto::EnsureOpen, &wake_tx)
        .unwrap();
    assert!(changed);
    let sp_sid = spawned.expect("scratchpad session spawned");
    assert_eq!(ws.scratchpad_session_id(), Some(sp_sid));
    assert_eq!(ws.topology.tabs.len(), 2);
    assert_eq!(ws.topology.rail_order.len(), 2);
    assert!(
        ws.persistence.deadline().is_none(),
        "opening scratchpad must not mark workspace state dirty"
    );

    let topo = ws.topology();
    assert_eq!(topo.tabs.len(), 2);
    assert_eq!(topo.scratchpad.as_ref().map(|s| s.session_id), Some(sp_sid));

    // Persisted workspace snapshot omits scratchpad.
    let persisted = ws.capture_persisted_workspace();
    assert_eq!(persisted.tabs.len(), 2);

    // Tab switching leaves scratchpad alive and untouched.
    assert!(ws.activate_tab(tab2_id));
    assert_eq!(ws.scratchpad_session_id(), Some(sp_sid));

    // Output on scratchpad sets unread without SetWindowTitle or workspace_state_deadline.
    ws.persistence.set_deadline(None);
    ws.sessions
        .get_mut(&sp_sid)
        .unwrap()
        .terminal
        .put_str("scratchpad output");
    let drain = ws.drain_session_output(sp_sid, true, true, Instant::now());
    assert!(
        !drain
            .host_effects
            .iter()
            .any(|e| matches!(e, harbor_ipc::protocol::HostEffectDto::SetWindowTitle(_)))
    );
    assert!(ws.persistence.deadline().is_none());

    // EnsureOpen on existing scratchpad does not spawn a second session and clears unread/attention.
    if let Some(s) = ws.sessions.get_mut(&sp_sid) {
        s.unread = true;
        s.needs_attention = true;
    }
    let (changed, second_spawn) = ws
        .execute_scratchpad_action(ScratchpadActionDto::EnsureOpen, &wake_tx)
        .unwrap();
    assert!(changed);
    assert!(second_spawn.is_none());
    assert_eq!(ws.scratchpad_session_id(), Some(sp_sid));
    let s = ws.sessions.get(&sp_sid).unwrap();
    assert!(!s.unread && !s.needs_attention);

    // PromoteToTab moves exact live SessionIdDto into a new active tab and marks dirty.
    ws.persistence.set_deadline(None);
    let (changed, _) = ws
        .execute_scratchpad_action(ScratchpadActionDto::PromoteToTab, &wake_tx)
        .unwrap();
    assert!(changed);
    assert!(ws.scratchpad_session_id().is_none());
    assert_eq!(ws.topology.tabs.len(), 3);
    assert!(ws.persistence.deadline().is_some());
    let promoted_tab = ws.topology.tabs.last().unwrap();
    assert_eq!(ws.topology.active_tab, Some(promoted_tab.id));
    assert_eq!(promoted_tab.focused_session_id(), Some(sp_sid));
    assert_eq!(ws.capture_persisted_workspace().tabs.len(), 3);

    // Open another scratchpad and verify shell exit (remove_session_pane) and Close cleanup.
    let (_, sp_sid2) = ws
        .execute_scratchpad_action(ScratchpadActionDto::EnsureOpen, &wake_tx)
        .unwrap();
    let sp_sid2 = sp_sid2.unwrap();
    let (removed, last_closed) = ws.remove_session_pane(sp_sid2);
    assert!(removed);
    assert!(!last_closed);
    assert!(ws.scratchpad_session_id().is_none());
    assert!(!ws.sessions.contains_key(&sp_sid2));

    let (_, sp_sid3) = ws
        .execute_scratchpad_action(ScratchpadActionDto::EnsureOpen, &wake_tx)
        .unwrap();
    let sp_sid3 = sp_sid3.unwrap();
    let (changed, _) = ws
        .execute_scratchpad_action(ScratchpadActionDto::Close, &wake_tx)
        .unwrap();
    assert!(changed);
    assert!(ws.scratchpad_session_id().is_none());
    assert!(!ws.sessions.contains_key(&sp_sid3));
}

#[test]
fn scratchpad_search_is_isolated_from_main_workspace_and_cleans_up_on_close_or_promote() {
    use harbor_ipc::protocol::{
        ScratchpadActionDto, SearchOptionsDto, SearchScopeDto, SearchStatusDto, SearchStepDto,
    };

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let (wake_tx, _wake_rx) = mpsc::channel();
    let main_sid = SessionIdDto(1);
    let sp_sid = SessionIdDto(900);
    let tab1 = TabIdDto(1);

    insert_io_session(&mut ws, main_sid, SharedWriter::default());
    ws.topology
        .tabs
        .push(ServerTab::single(tab1, None, PaneIdDto(1), main_sid));
    ws.topology.rail_order.push(RailItemDto::Tab(tab1));
    ws.topology.active_tab = Some(tab1);

    // Populate main workspace session with "needle" and scrollback.
    let main_lines = (0..30)
        .map(|i| {
            if i == 2 {
                "main needle alpha".to_owned()
            } else {
                format!("main filler {i}")
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    ws.sessions
        .get_mut(&main_sid)
        .unwrap()
        .terminal
        .put_str(&main_lines);

    // Populate scratchpad session with mixed-case and regex-matchable lines.
    insert_io_session(&mut ws, sp_sid, SharedWriter::default());
    let sp_lines = (0..30)
        .map(|i| match i {
            1 => "pad Alpha one".to_owned(),
            4 => "pad alpha two".to_owned(),
            7 => "pad regex 42!".to_owned(),
            _ => format!("pad filler {i}"),
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    ws.sessions
        .get_mut(&sp_sid)
        .unwrap()
        .terminal
        .put_str(&sp_lines);
    ws.topology.scratchpad_session = Some(sp_sid);

    let now = Instant::now();
    let run_to_done = |ws: &mut ServerWorkspace, expected_sid: SessionIdDto| {
        let mut last = None;
        for _ in 0..64 {
            if !ws.has_pending_search() {
                break;
            }
            for msg in ws.advance_search() {
                if let ServerMessage::SearchMatches { session_id, .. } = &msg
                    && *session_id == expected_sid
                {
                    last = Some(msg);
                }
            }
        }
        last.expect("expected SearchMatches for target slot")
    };

    // Start main workspace search first.
    let main_start = ws.search_query(
        main_sid,
        Some("needle"),
        SearchOptionsDto {
            case_sensitive: true,
            regex: false,
        },
        SearchScopeDto::CurrentTab,
        None,
        now,
    );
    assert!(!main_start.topology_changed);
    let ServerMessage::SearchMatches {
        session_id: main_msg_sid,
        total: main_total,
        status: main_status,
        ..
    } = run_to_done(&mut ws, main_sid)
    else {
        panic!("expected SearchMatches");
    };
    assert_eq!(main_msg_sid, main_sid);
    assert_eq!(main_status, SearchStatusDto::Complete);
    assert_eq!(main_total, 1);

    // Scratchpad literal case-sensitive search (even if client passes AllTabs, scope is forced CurrentPane).
    let sp_lit = ws.search_query(
        sp_sid,
        Some("Alpha"),
        SearchOptionsDto {
            case_sensitive: true,
            regex: false,
        },
        SearchScopeDto::AllTabs,
        None,
        now,
    );
    assert!(!sp_lit.topology_changed);
    let ServerMessage::SearchMatches {
        session_id,
        total,
        status,
        ..
    } = run_to_done(&mut ws, sp_sid)
    else {
        panic!("expected SearchMatches");
    };
    assert_eq!(session_id, sp_sid);
    assert_eq!(status, SearchStatusDto::Complete);
    assert_eq!(total, 1);

    // Case-insensitive search finds both "Alpha" and "alpha".
    ws.search_query(
        sp_sid,
        Some("alpha"),
        SearchOptionsDto {
            case_sensitive: false,
            regex: false,
        },
        SearchScopeDto::AllTabs,
        None,
        now,
    );
    let ServerMessage::SearchMatches { total, status, .. } = run_to_done(&mut ws, sp_sid) else {
        panic!("expected SearchMatches");
    };
    assert_eq!(status, SearchStatusDto::Complete);
    assert_eq!(total, 2);

    // Step Next & Previous inside scratchpad without changing active tab/pane.
    let next_outcome = ws.search_query(
        sp_sid,
        Some("alpha"),
        SearchOptionsDto {
            case_sensitive: false,
            regex: false,
        },
        SearchScopeDto::CurrentPane,
        Some(SearchStepDto::Next),
        now,
    );
    assert!(!next_outcome.topology_changed);
    assert_eq!(ws.topology.active_tab, Some(tab1));
    assert_eq!(ws.topology.active_session_id(), Some(main_sid));
    let Some(ServerMessage::SearchMatches {
        active_index,
        active_session_id,
        total,
        ..
    }) = next_outcome.messages.last()
    else {
        panic!("expected SearchMatches on step next");
    };
    assert_eq!(*active_session_id, Some(sp_sid));
    assert_eq!(*active_index, Some(1));
    assert_eq!(*total, 2);

    let prev_outcome = ws.search_query(
        sp_sid,
        Some("alpha"),
        SearchOptionsDto {
            case_sensitive: false,
            regex: false,
        },
        SearchScopeDto::CurrentPane,
        Some(SearchStepDto::Previous),
        now,
    );
    assert!(!prev_outcome.topology_changed);
    assert_eq!(ws.topology.active_tab, Some(tab1));
    assert_eq!(ws.topology.active_session_id(), Some(main_sid));
    let Some(ServerMessage::SearchMatches { active_index, .. }) = prev_outcome.messages.last()
    else {
        panic!("expected SearchMatches on step prev");
    };
    assert_eq!(*active_index, Some(0));

    // Regex search matches digits.
    ws.search_query(
        sp_sid,
        Some(r"regex \d+!"),
        SearchOptionsDto {
            case_sensitive: true,
            regex: true,
        },
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    let ServerMessage::SearchMatches { total, status, .. } = run_to_done(&mut ws, sp_sid) else {
        panic!("expected SearchMatches");
    };
    assert_eq!(status, SearchStatusDto::Complete);
    assert_eq!(total, 1);

    // Main workspace search remained completely intact after scratchpad searches and navigation.
    let main_step = ws.search_query(
        main_sid,
        Some("needle"),
        SearchOptionsDto {
            case_sensitive: true,
            regex: false,
        },
        SearchScopeDto::CurrentTab,
        Some(SearchStepDto::Next),
        now,
    );
    let Some(ServerMessage::SearchMatches {
        session_id,
        total,
        active_session_id,
        ..
    }) = main_step.messages.last()
    else {
        panic!("expected main SearchMatches");
    };
    assert_eq!(*session_id, main_sid);
    assert_eq!(*active_session_id, Some(main_sid));
    assert_eq!(*total, 1);

    // Promote clears scratchpad search slot without disturbing main workspace search.
    let (promoted, _) = ws
        .execute_scratchpad_action(ScratchpadActionDto::PromoteToTab, &wake_tx)
        .unwrap();
    assert!(promoted);
    assert!(
        !ws.search
            .slot_has_pending(super::search::SearchSlot::Scratchpad)
    );
    assert!(ws.take_dirty_search_update().is_none());

    // Closing a scratchpad with an active search emits a dirty clear for the scratchpad only.
    let sp_sid2 = SessionIdDto(901);
    insert_io_session(&mut ws, sp_sid2, SharedWriter::default());
    ws.sessions
        .get_mut(&sp_sid2)
        .unwrap()
        .terminal
        .put_str("bye needle");
    ws.topology.scratchpad_session = Some(sp_sid2);
    ws.search_query(
        sp_sid2,
        Some("bye"),
        SearchOptionsDto::default(),
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    let _ = run_to_done(&mut ws, sp_sid2);
    let (closed, _) = ws
        .execute_scratchpad_action(ScratchpadActionDto::Close, &wake_tx)
        .unwrap();
    assert!(closed);
    let dirty = ws.take_dirty_search_update().expect("dirty clear update");
    assert!(matches!(
        dirty,
        ServerMessage::SearchMatches {
            session_id,
            total: 0,
            status: SearchStatusDto::Idle,
            ..
        } if session_id == sp_sid2
    ));
    assert!(ws.take_dirty_search_update().is_none());

    // Main workspace search is still intact after scratchpad close.
    let main_step_after = ws.search_query(
        main_sid,
        Some("needle"),
        SearchOptionsDto {
            case_sensitive: true,
            regex: false,
        },
        SearchScopeDto::CurrentTab,
        Some(SearchStepDto::Next),
        now,
    );
    let Some(ServerMessage::SearchMatches {
        session_id,
        total,
        active_session_id,
        ..
    }) = main_step_after.messages.last()
    else {
        panic!("expected main SearchMatches after close");
    };
    assert_eq!(*session_id, main_sid);
    assert_eq!(*active_session_id, Some(main_sid));
    assert_eq!(*total, 1);
}

#[test]
fn drop_paths_focuses_target_and_isolates_broadcast_while_paste_image_broadcasts() {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    assert!(ws.config_dto().paste_image_path);
    let w1 = SharedWriter::default();
    let w2 = SharedWriter::default();
    insert_io_session(&mut ws, SessionIdDto(1), w1.clone());
    insert_io_session(&mut ws, SessionIdDto(2), w2.clone());
    ws.sessions.get_mut(&SessionIdDto(2)).unwrap().unread = true;
    ws.sessions
        .get_mut(&SessionIdDto(2))
        .unwrap()
        .needs_attention = true;

    ws.topology.tabs.push(ServerTab {
        id: TabIdDto(1),
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: PaneIdDto(1),
        maximized_pane: None,
        broadcast_input: true,
        tree: PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        },
        panes: vec![
            ServerPane {
                id: PaneIdDto(1),
                session_id: SessionIdDto(1),
            },
            ServerPane {
                id: PaneIdDto(2),
                session_id: SessionIdDto(2),
            },
        ],
    });
    ws.topology.rail_order.push(RailItemDto::Tab(TabIdDto(1)));
    ws.topology.active_tab = Some(TabIdDto(1));

    // Reject control-character paths without mutating focus or PTYs.
    assert!(
        ws.handle_drop_paths(PaneIdDto(2), &["bad\npath.txt".to_owned()])
            .is_err()
    );
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(1));
    for sid in [SessionIdDto(1), SessionIdDto(2)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(Duration::from_secs(2))
        );
    }
    assert!(w1.take_string().is_empty());
    assert!(w2.take_string().is_empty());

    // Valid drop onto unfocused P2 moves focus, clears unread/attention, and isolates from P1.
    let changed = ws
        .handle_drop_paths(
            PaneIdDto(2),
            &[r"C:\tmp\a b.txt".to_owned(), r"C:\tmp\it's.txt".to_owned()],
        )
        .unwrap();
    assert!(changed);
    assert_eq!(ws.topology.tabs[0].focused_pane, PaneIdDto(2));
    assert!(!ws.sessions.get(&SessionIdDto(2)).unwrap().unread);
    assert!(!ws.sessions.get(&SessionIdDto(2)).unwrap().needs_attention);
    for sid in [SessionIdDto(1), SessionIdDto(2)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(Duration::from_secs(2))
        );
    }
    assert!(w1.take_string().is_empty());
    assert_eq!(w2.take_string(), r"'C:\tmp\a b.txt' 'C:\tmp\it''s.txt'");

    // PasteImagePath respects broadcast_input across local panes.
    ws.handle_paste_image_path(SessionIdDto(2), r"C:\tmp\harbor clip.png")
        .unwrap();
    for sid in [SessionIdDto(1), SessionIdDto(2)] {
        assert!(
            ws.sessions[&sid]
                .terminal
                .wait_for_pty_writer_idle(Duration::from_secs(2))
        );
    }
    assert_eq!(w1.take_string(), r"'C:\tmp\harbor clip.png'");
    assert_eq!(w2.take_string(), r"'C:\tmp\harbor clip.png'");
}

#[test]
fn control_ls_excludes_scratchpad_and_reports_preorder_panes_and_focus_expands_group() {
    use harbor_ipc::protocol::{ControlCaptureMode, ControlFocusTarget, ControlSendPayload};

    let (mut ws, sid1) = test_workspace_with_headless_session();
    let tab1 = ws.topology.tabs[0].id;
    let pane1 = ws.topology.tabs[0].panes[0].id;
    let sid2 = SessionIdDto(43);
    let pane2 = PaneIdDto(2);
    ws.sessions.insert(
        sid2,
        ServerSession {
            id: sid2,
            profile_id: Some(harbor_config::ProfileId::new("pwsh").unwrap()),
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "pane-2".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: true,
            unread: true,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology.tabs[0].split_pane(pane1, pane2, sid2, SplitAxisDto::Horizontal);
    ws.topology.tabs[0].maximized_pane = Some(pane1);
    ws.topology.tabs[0].broadcast_input = true;

    // Insert a collapsed group owning tab1.
    let gid = GroupIdDto(7);
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Collapsed".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: true,
        persistent: false,
    });
    ws.topology.tabs[0].group_id = Some(gid);
    ws.topology.rail_order = vec![RailItemDto::Group(gid)];

    // Add a live scratchpad session; control ops must ignore it.
    let sp_sid = SessionIdDto(999);
    ws.sessions.insert(
        sp_sid,
        ServerSession {
            id: sp_sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "scratchpad".to_owned(),
            shell_fallback: "scratchpad".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    ws.topology.scratchpad_session = Some(sp_sid);

    let ls = ws.control_ls();
    assert_eq!(ls.groups.len(), 1);
    assert_eq!(ls.active_tab, Some(tab1));
    assert_eq!(ls.tabs.len(), 1);
    assert_eq!(ls.tabs[0].panes.len(), 2);
    assert_eq!(ls.tabs[0].panes[0].pane_id, pane1);
    assert_eq!(ls.tabs[0].panes[1].pane_id, pane2);
    assert!(ls.tabs[0].panes.iter().all(|p| p.session_id != sp_sid));
    assert!(ls.tabs[0].broadcast_input);

    // Capture last-command fails cleanly when no OSC 133 output exists.
    assert!(
        ws.control_capture(Some(pane1), ControlCaptureMode::LastCommand)
            .is_err()
    );

    // Populate OSC 133 output in pane1 and capture without mutating selection/offset.
    {
        let s1 = ws.sessions.get_mut(&sid1).unwrap();
        s1.terminal.process_output(
            b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07hello-ctl\r\n\x1b]133;D;0\x07",
        );
    }
    let captured = ws
        .control_capture(Some(pane1), ControlCaptureMode::LastCommand)
        .unwrap();
    assert_eq!(captured.pane_id, pane1);
    assert_eq!(captured.text, "hello-ctl");

    // Non-existent pane and scratchpad-only session fail cleanly.
    assert!(
        ws.control_capture(Some(PaneIdDto(999)), ControlCaptureMode::Visible)
            .is_err()
    );
    assert!(
        ws.control_focus(ControlFocusTarget::Pane(PaneIdDto(999)))
            .is_err()
    );

    // Focus pane2 expands collapsed group, unmaximizes pane1, and clears unread/attention.
    let (focused, changed) = ws.control_focus(ControlFocusTarget::Pane(pane2)).unwrap();
    assert!(changed);
    assert_eq!(focused.pane_id, pane2);
    assert_eq!(ws.topology.tabs[0].focused_pane, pane2);
    assert_eq!(ws.topology.tabs[0].maximized_pane, None);
    assert!(!ws.topology.groups[0].collapsed);
    assert!(!ws.sessions.get(&sid2).unwrap().needs_attention);
    assert!(!ws.sessions.get(&sid2).unwrap().unread);

    // Control send ignores broadcast_input (headless session fails on write_pty only for missing PTY;
    // verify non-targeted sibling pane is never touched via key error path / state).
    let send_err = ws.control_send(
        Some(pane1),
        ControlSendPayload::Text {
            text: "only-pane1".to_owned(),
            enter: false,
            no_paste: true,
        },
        Instant::now(),
    );
    assert!(send_err.is_err() || send_err.unwrap().0 == pane1);
}

#[test]
fn project_metadata_tracks_osc777_extensions_per_session_and_respects_reset_semantics() {
    fn emit_and_drain(ws: &mut ServerWorkspace, sid: SessionIdDto, action: &str, fields: &[&str]) {
        let fields = fields
            .iter()
            .map(|field| {
                field
                    .as_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(";");
        let wire = format!("\x1b]777;harbor;1;{action};{fields}\x1b\\");
        {
            let session = ws.sessions.get_mut(&sid).unwrap();
            for byte in wire.as_bytes() {
                session.terminal.process_output(&[*byte]);
            }
        }
        let _ = ws.drain_session_output(sid, false, false, Instant::now());
    }

    let (mut ws, sid1) = test_workspace_with_headless_session();
    let sid2 = SessionIdDto(43);
    ws.sessions.insert(
        sid2,
        ServerSession {
            id: sid2,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: Terminal::new_headless(8, 20),
            title: "pwsh-2".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );

    emit_and_drain(
        &mut ws,
        sid1,
        "agent",
        &[
            "ssh", "a", "/old", "pi", "", "a b", "q'\"\\", "名", "--resume",
        ],
    );
    let running = ws.sessions[&sid1].project_recognition.snapshot().unwrap();

    // Non-harbor vendor extension must not clear or alter Harbor project recognition.
    ws.sessions
        .get_mut(&sid1)
        .unwrap()
        .terminal
        .process_output(b"\x1b]777;vendor;ignored\x07");
    let _ = ws.drain_session_output(sid1, false, false, Instant::now());
    assert_eq!(
        ws.sessions[&sid1].project_recognition.snapshot(),
        Some(running.clone())
    );

    ws.sessions
        .get_mut(&sid1)
        .unwrap()
        .terminal
        .process_output(b"\x1b]777;harbor;1;busy\x07");
    let _ = ws.drain_session_output(sid1, false, false, Instant::now());
    assert!(ws.sessions[&sid1].project_recognition.snapshot().is_none());

    emit_and_drain(&mut ws, sid1, "context", &["ssh", "a", "/new"]);
    let exited = ws.sessions[&sid1].project_recognition.snapshot().unwrap();
    assert_eq!(exited.agent, running.agent);
    assert_eq!(exited.directory, "/new");
    assert_eq!(running.directory, "/old", "prior snapshot is stable");

    // Separate session has isolated recognition state.
    emit_and_drain(&mut ws, sid2, "context", &["ssh", "a", "/other-tab"]);
    assert!(
        ws.sessions[&sid2]
            .project_recognition
            .snapshot()
            .unwrap()
            .agent
            .is_none()
    );

    // Terminal::hard_reset() keeps server-owned project recognition intact.
    ws.sessions.get_mut(&sid1).unwrap().terminal.hard_reset();
    let _ = ws.drain_session_output(sid1, false, false, Instant::now());
    assert_eq!(
        ws.sessions[&sid1].project_recognition.snapshot(),
        Some(exited.clone())
    );

    // RIS (\x1bc) emits ShellIntegrationReset and clears project recognition.
    ws.sessions
        .get_mut(&sid1)
        .unwrap()
        .terminal
        .process_output(b"\x1bc");
    let _ = ws.drain_session_output(sid1, false, false, Instant::now());
    assert!(ws.sessions[&sid1].project_recognition.snapshot().is_none());
    emit_and_drain(&mut ws, sid1, "context", &["ssh", "a", "/reset"]);
    assert!(
        ws.sessions[&sid1]
            .project_recognition
            .snapshot()
            .unwrap()
            .agent
            .is_none()
    );
}

fn insert_host_driven_headless_session(
    ws: &mut ServerWorkspace,
    sid: SessionIdDto,
    rows: usize,
    cols: usize,
) {
    let mut term = Terminal::new_headless(rows, cols);
    term.use_host_resize_scheduling();
    ws.sessions.insert(
        sid,
        ServerSession {
            id: sid,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: term,
            title: "pwsh".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows, cols },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
}

fn update_session_ids(msgs: Vec<ServerMessage>) -> Vec<SessionIdDto> {
    msgs.into_iter()
        .filter_map(|msg| match msg {
            ServerMessage::TerminalUpdate { session_id, .. } => Some(session_id),
            _ => None,
        })
        .collect()
}

#[test]
fn resize_panes_queues_intent_and_poll_commits_at_most_one_in_priority_order() {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let focused_sid = SessionIdDto(1);
    let secondary_sid = SessionIdDto(2);
    let scratchpad_sid = SessionIdDto(3);
    let bg1_sid = SessionIdDto(4);
    let bg2_sid = SessionIdDto(5);

    for sid in [focused_sid, secondary_sid, scratchpad_sid, bg1_sid, bg2_sid] {
        insert_host_driven_headless_session(&mut ws, sid, 24, 80);
    }

    let mut active_tab = ServerTab::single(TabIdDto(1), None, PaneIdDto(1), focused_sid);
    active_tab.split_focused(PaneIdDto(2), secondary_sid, SplitAxisDto::Vertical);
    active_tab.focused_pane = PaneIdDto(1);
    let bg1_tab = ServerTab::single(TabIdDto(2), None, PaneIdDto(3), bg1_sid);
    let bg2_tab = ServerTab::single(TabIdDto(3), None, PaneIdDto(4), bg2_sid);

    ws.topology.tabs = vec![active_tab, bg1_tab, bg2_tab];
    ws.topology.active_tab = Some(TabIdDto(1));
    ws.topology.scratchpad_session = Some(scratchpad_sid);

    let now = Instant::now();
    // Request in reverse priority order to prove scheduling does not follow request or HashMap order.
    ws.resize_panes(vec![
        PaneResizeDto {
            session_id: bg2_sid,
            rows: 30,
            cols: 100,
        },
        PaneResizeDto {
            session_id: bg1_sid,
            rows: 30,
            cols: 100,
        },
        PaneResizeDto {
            session_id: secondary_sid,
            rows: 30,
            cols: 100,
        },
        PaneResizeDto {
            session_id: focused_sid,
            rows: 30,
            cols: 100,
        },
        PaneResizeDto {
            session_id: scratchpad_sid,
            rows: 30,
            cols: 100,
        },
    ]);
    assert!(ws.has_ready_resize());
    let deadline = ws
        .earliest_deadline()
        .expect("ready resizes must schedule prompt wake deadline");
    assert!(deadline.saturating_duration_since(now) <= Duration::from_millis(10));

    for sid in [focused_sid, secondary_sid, scratchpad_sid, bg1_sid, bg2_sid] {
        assert_eq!(ws.sessions[&sid].committed_size().cols, 80);
    }

    let expected_order = [scratchpad_sid, focused_sid, secondary_sid, bg1_sid, bg2_sid];
    for expected in expected_order {
        let emitted = update_session_ids(ws.poll_pending_resizes(true, now));
        assert_eq!(emitted, vec![expected]);
        assert_eq!(ws.sessions[&expected].committed_size().cols, 100);
        assert_eq!(ws.sessions[&expected].committed_size().rows, 30);
    }

    assert!(!ws.has_ready_resize());
    assert!(ws.earliest_deadline().is_none());
    assert!(ws.poll_pending_resizes(true, now).is_empty());
}

#[test]
fn background_resize_scheduling_rotates_fairly_round_robin() {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let active_sid = SessionIdDto(10);
    let bg1_sid = SessionIdDto(11);
    let bg2_sid = SessionIdDto(12);
    let bg3_sid = SessionIdDto(13);

    for sid in [active_sid, bg1_sid, bg2_sid, bg3_sid] {
        insert_host_driven_headless_session(&mut ws, sid, 24, 80);
    }

    ws.topology.tabs = vec![
        ServerTab::single(TabIdDto(1), None, PaneIdDto(1), active_sid),
        ServerTab::single(TabIdDto(2), None, PaneIdDto(2), bg1_sid),
        ServerTab::single(TabIdDto(3), None, PaneIdDto(3), bg2_sid),
        ServerTab::single(TabIdDto(4), None, PaneIdDto(4), bg3_sid),
    ];
    ws.topology.active_tab = Some(TabIdDto(1));

    let now = Instant::now();
    // Repeated bursts on all background tabs must not starve bg2 or bg3.
    ws.resize_panes(vec![
        PaneResizeDto {
            session_id: bg1_sid,
            rows: 24,
            cols: 90,
        },
        PaneResizeDto {
            session_id: bg2_sid,
            rows: 24,
            cols: 90,
        },
        PaneResizeDto {
            session_id: bg3_sid,
            rows: 24,
            cols: 90,
        },
    ]);
    assert_eq!(
        update_session_ids(ws.poll_pending_resizes(true, now)),
        vec![bg1_sid]
    );

    // Re-request bg1 before next poll; cursor should still move to bg2.
    ws.resize_panes(vec![PaneResizeDto {
        session_id: bg1_sid,
        rows: 24,
        cols: 95,
    }]);
    assert_eq!(
        update_session_ids(ws.poll_pending_resizes(true, now)),
        vec![bg2_sid]
    );
    assert_eq!(
        update_session_ids(ws.poll_pending_resizes(true, now)),
        vec![bg3_sid]
    );
    assert_eq!(
        update_session_ids(ws.poll_pending_resizes(true, now)),
        vec![bg1_sid]
    );
    assert_eq!(ws.sessions[&bg1_sid].committed_size().cols, 95);
    assert_eq!(ws.sessions[&bg2_sid].committed_size().cols, 90);
    assert_eq!(ws.sessions[&bg3_sid].committed_size().cols, 90);
    assert!(!ws.has_ready_resize());
}

#[test]
fn resize_intent_separation_cancel_and_configuration_barrier_precedence() {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let sid_a = SessionIdDto(21);
    let sid_b = SessionIdDto(22);
    insert_host_driven_headless_session(&mut ws, sid_a, 24, 80);
    insert_host_driven_headless_session(&mut ws, sid_b, 24, 80);

    let mut tab = ServerTab::single(TabIdDto(1), None, PaneIdDto(1), sid_a);
    tab.split_focused(PaneIdDto(2), sid_b, SplitAxisDto::Vertical);
    tab.focused_pane = PaneIdDto(1);
    ws.topology.tabs = vec![tab];
    ws.topology.active_tab = Some(TabIdDto(1));

    let now = Instant::now();
    // Overlapping shrink -> grow -> return to original cancels pending resize cleanly.
    for cols in [50, 110, 80] {
        ws.resize_panes(vec![PaneResizeDto {
            session_id: sid_a,
            rows: 24,
            cols,
        }]);
    }
    assert!(!ws.has_ready_resize());
    assert!(ws.poll_pending_resizes(true, now).is_empty());
    assert_eq!(ws.sessions[&sid_a].committed_size().cols, 80);

    // Configuration-owned barrier on a live server session must not be disturbed or block sid_b,
    // and spawned sessions must enable host-driven resize scheduling.
    let (wake_tx, _wake_rx) = std::sync::mpsc::channel();
    let (_live_tab_id, live_sid) = ws
        .create_tab(None, &wake_tx)
        .expect("spawn live server session");
    let live_initial_size = ws.sessions[&live_sid].committed_size();
    let live_target = TerminalSize {
        rows: live_initial_size.rows + 4,
        cols: live_initial_size.cols + 12,
    };
    ws.resize_panes(vec![PaneResizeDto {
        session_id: live_sid,
        rows: live_target.rows,
        cols: live_target.cols,
    }]);
    assert_eq!(ws.sessions[&live_sid].committed_size(), live_initial_size);
    assert!(ws.sessions[&live_sid].terminal.resize_pending());
    ws.sessions
        .get_mut(&live_sid)
        .unwrap()
        .terminal
        .cancel_resize();

    let barrier = ws
        .sessions
        .get_mut(&live_sid)
        .unwrap()
        .terminal
        .begin_configuration_resize()
        .expect("begin configuration barrier");
    ws.resize_panes(vec![
        PaneResizeDto {
            session_id: live_sid,
            rows: live_target.rows,
            cols: live_target.cols,
        },
        PaneResizeDto {
            session_id: sid_b,
            rows: 30,
            cols: 120,
        },
    ]);
    assert_eq!(
        ws.sessions[&live_sid].terminal.resize_status(),
        harbor_terminal::host::ResizeStatus::ConfigurationOwned
    );
    assert_eq!(
        update_session_ids(ws.poll_pending_resizes(true, now)),
        vec![sid_b]
    );
    assert_eq!(ws.sessions[&live_sid].committed_size(), live_initial_size);
    assert_eq!(ws.sessions[&sid_b].committed_size().cols, 120);
    drop(barrier);
    ws.retire_all();
}

fn test_leaf(pane: u64, session: u64) -> PaneTree {
    PaneTree::Leaf {
        pane_id: PaneIdDto(pane),
        session_id: SessionIdDto(session),
    }
}

type NormRect = (f32, f32, f32, f32);

fn collect_norm_rects(node: &PaneTree) -> Vec<(PaneIdDto, NormRect)> {
    fn visit(node: &PaneTree, rect: NormRect, out: &mut Vec<(PaneIdDto, NormRect)>) {
        match node {
            PaneTree::Leaf { pane_id, .. } => out.push((*pane_id, rect)),
            PaneTree::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (x0, y0, x1, y1) = rect;
                match axis {
                    SplitAxisDto::Horizontal => {
                        let sx = x0 + (x1 - x0) * ratio;
                        visit(first, (x0, y0, sx, y1), out);
                        visit(second, (sx, y0, x1, y1), out);
                    }
                    SplitAxisDto::Vertical => {
                        let sy = y0 + (y1 - y0) * ratio;
                        visit(first, (x0, y0, x1, sy), out);
                        visit(second, (x0, sy, x1, y1), out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    visit(node, (0.0, 0.0, 1.0, 1.0), &mut out);
    out
}

fn build_skewed_chain(count: usize, axis: SplitAxisDto) -> PaneTree {
    let mut node = test_leaf(count as u64, count as u64);
    for idx in (1..count).rev() {
        node = PaneTree::Split {
            axis,
            ratio: 0.5,
            first: Box::new(test_leaf(idx as u64, idx as u64)),
            second: Box::new(node),
        };
    }
    node
}

fn assert_approx(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 1e-3,
        "{label}: expected {expected:.4}, got {actual:.4}"
    );
}

#[test]
fn quick_layout_presets_cover_2_to_6_panes_and_preserve_order_and_identity() {
    use super::pane_tree::apply_layout_preset;
    use harbor_ipc::protocol::PaneLayoutPresetDto;

    // Equalize turns chained 0.5/0.25/0.25 splits into equal 1/3 shares without changing structure.
    let chain3 = build_skewed_chain(3, SplitAxisDto::Horizontal);
    let eq3 =
        apply_layout_preset(&chain3, PaneLayoutPresetDto::Equalize, PaneIdDto(1), None).unwrap();
    let eq3_rects = collect_norm_rects(&eq3);
    assert_eq!(
        eq3_rects.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![PaneIdDto(1), PaneIdDto(2), PaneIdDto(3)]
    );
    for (_, (x0, y0, x1, y1)) in &eq3_rects {
        assert_approx(x1 - x0, 1.0 / 3.0, "equalize 3-col width");
        assert_approx(y1 - y0, 1.0, "equalize 3-col height");
    }

    // Equalize on nested mixed-axis tree preserves structure and weights by same-axis span.
    let nested = PaneTree::Split {
        axis: SplitAxisDto::Horizontal,
        ratio: 0.2,
        first: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.8,
            first: Box::new(test_leaf(1, 1)),
            second: Box::new(test_leaf(2, 2)),
        }),
        second: Box::new(PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.75,
            first: Box::new(test_leaf(3, 3)),
            second: Box::new(test_leaf(4, 4)),
        }),
    };
    let eq_nested =
        apply_layout_preset(&nested, PaneLayoutPresetDto::Equalize, PaneIdDto(1), None).unwrap();
    let r = collect_norm_rects(&eq_nested);
    assert_eq!(r[0].0, PaneIdDto(1));
    assert_approx(r[0].1.2 - r[0].1.0, 1.0 / 3.0, "nested left col width");
    assert_approx(r[0].1.3 - r[0].1.1, 0.5, "nested left top height");
    assert_approx(r[1].1.3 - r[1].1.1, 0.5, "nested left bottom height");
    assert_approx(r[2].1.2 - r[2].1.0, 1.0 / 3.0, "nested mid col width");
    assert_approx(r[3].1.2 - r[3].1.0, 1.0 / 3.0, "nested right col width");

    // Columns & Rows across 2..=6 panes.
    for count in 2..=6 {
        let base = build_skewed_chain(count, SplitAxisDto::Vertical);
        let cols =
            apply_layout_preset(&base, PaneLayoutPresetDto::Columns, PaneIdDto(1), None).unwrap();
        let col_rects = collect_norm_rects(&cols);
        assert_eq!(col_rects.len(), count);
        for (i, (id, (x0, y0, x1, y1))) in col_rects.iter().enumerate() {
            assert_eq!(*id, PaneIdDto((i + 1) as u64));
            assert_approx(x1 - x0, 1.0 / count as f32, "column width");
            assert_approx(y1 - y0, 1.0, "column height");
        }

        let rows =
            apply_layout_preset(&base, PaneLayoutPresetDto::Rows, PaneIdDto(1), None).unwrap();
        let row_rects = collect_norm_rects(&rows);
        assert_eq!(row_rects.len(), count);
        for (i, (id, (x0, y0, x1, y1))) in row_rects.iter().enumerate() {
            assert_eq!(*id, PaneIdDto((i + 1) as u64));
            assert_approx(x1 - x0, 1.0, "row width");
            assert_approx(y1 - y0, 1.0 / count as f32, "row height");
        }
    }

    // Grid: 4 => 2x2, 5 => 3+2, 6 => 3x2.
    for (count, top, bot) in [(4, 2, 2), (5, 3, 2), (6, 3, 3)] {
        let base = build_skewed_chain(count, SplitAxisDto::Horizontal);
        let grid =
            apply_layout_preset(&base, PaneLayoutPresetDto::Grid, PaneIdDto(1), None).unwrap();
        let rects = collect_norm_rects(&grid);
        assert_eq!(rects.len(), count);
        for (i, (id, (x0, y0, x1, y1))) in rects.iter().enumerate() {
            assert_eq!(*id, PaneIdDto((i + 1) as u64));
            if i < top {
                assert_approx(x1 - x0, 1.0 / top as f32, "grid top width");
                assert_approx(y0.to_owned(), 0.0, "grid top y0");
                assert_approx(y1.to_owned(), 0.5, "grid top y1");
            } else {
                assert_approx(x1 - x0, 1.0 / bot as f32, "grid bot width");
                assert_approx(y0.to_owned(), 0.5, "grid bot y0");
                assert_approx(y1.to_owned(), 1.0, "grid bot y1");
            }
        }
    }

    // Main + Stack across 3..=6: explicit anchor beats focused_pane; None uses focused_pane.
    for count in 3..=6 {
        let base = build_skewed_chain(count, SplitAxisDto::Horizontal);
        let focused = PaneIdDto(2);
        let anchor = PaneIdDto(3);
        let with_anchor =
            apply_layout_preset(&base, PaneLayoutPresetDto::MainStack, focused, Some(anchor))
                .unwrap();
        let r_anchor = collect_norm_rects(&with_anchor);
        assert_eq!(r_anchor[0].0, anchor);
        assert_approx(r_anchor[0].1.2 - r_anchor[0].1.0, 0.60, "main width");
        let expected_stack: Vec<PaneIdDto> = (1..=count as u64)
            .map(PaneIdDto)
            .filter(|id| *id != anchor)
            .collect();
        assert_eq!(
            r_anchor[1..].iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            expected_stack
        );
        for (_, (x0, y0, x1, y1)) in &r_anchor[1..] {
            assert_approx(x1 - x0, 0.40, "stack width");
            assert_approx(y1 - y0, 1.0 / (count - 1) as f32, "stack height");
        }

        let with_focus =
            apply_layout_preset(&base, PaneLayoutPresetDto::MainStack, focused, None).unwrap();
        let r_focus = collect_norm_rects(&with_focus);
        assert_eq!(r_focus[0].0, focused);
    }

    // Projecting reconstructed leaves preserves session identity and stamps is_remote_ssh.
    let remote_check = apply_layout_preset(
        &build_skewed_chain(4, SplitAxisDto::Horizontal),
        PaneLayoutPresetDto::Grid,
        PaneIdDto(1),
        None,
    )
    .unwrap()
    .to_dto(&|sid| sid == SessionIdDto(2), &|_| None);
    let mut leaves = Vec::new();
    fn gather(n: &harbor_ipc::protocol::PaneNodeDto, out: &mut Vec<(PaneIdDto, bool)>) {
        match n {
            harbor_ipc::protocol::PaneNodeDto::Leaf {
                pane_id,
                is_remote_ssh,
                ..
            } => out.push((*pane_id, *is_remote_ssh)),
            harbor_ipc::protocol::PaneNodeDto::Split { first, second, .. } => {
                gather(first, out);
                gather(second, out);
            }
        }
    }
    gather(&remote_check, &mut leaves);
    assert!(
        leaves
            .iter()
            .any(|(id, remote)| *id == PaneIdDto(2) && *remote)
    );

    // Gating: 1 and 7 panes rejected; Grid rejected for 2..=3; MainStack rejected for 2.
    let one = test_leaf(1, 1);
    let two = build_skewed_chain(2, SplitAxisDto::Horizontal);
    let three = build_skewed_chain(3, SplitAxisDto::Horizontal);
    let seven = build_skewed_chain(7, SplitAxisDto::Horizontal);
    for preset in [
        PaneLayoutPresetDto::Equalize,
        PaneLayoutPresetDto::Columns,
        PaneLayoutPresetDto::Rows,
        PaneLayoutPresetDto::Grid,
        PaneLayoutPresetDto::MainStack,
    ] {
        assert!(apply_layout_preset(&one, preset, PaneIdDto(1), None).is_none());
        assert!(apply_layout_preset(&seven, preset, PaneIdDto(1), None).is_none());
    }
    assert!(apply_layout_preset(&two, PaneLayoutPresetDto::Grid, PaneIdDto(1), None).is_none());
    assert!(apply_layout_preset(&three, PaneLayoutPresetDto::Grid, PaneIdDto(1), None).is_none());
    assert!(
        apply_layout_preset(&two, PaneLayoutPresetDto::MainStack, PaneIdDto(1), None).is_none()
    );
}

#[test]
fn apply_layout_preset_topology_invariants_and_gating() {
    use harbor_ipc::protocol::{PaneActionDto, PaneLayoutPresetDto};
    use std::sync::mpsc;

    let tmp_dir = tempfile::tempdir().unwrap();
    let mut ws = workspace_with_tree(leaf(1), PaneIdDto(1));
    ws.settings.workspace.restore_session = true;
    ws.persistence
        .set_workspace_state_path(Some(tmp_dir.path().join("workspace.json")));
    let (wake_tx, _wake_rx) = mpsc::channel();
    let add_pane = |ws: &mut ServerWorkspace, tab_id: TabIdDto, pane: u64, sid: u64| {
        let pane_id = PaneIdDto(pane);
        let session_id = SessionIdDto(sid);
        ws.sessions.insert(
            session_id,
            ServerSession {
                id: session_id,
                profile_id: None,
                is_resumed_session: false,
                launch_command: harbor_pty::ShellCommand::default(),
                exit_state: None,
                terminal: Terminal::new_headless(8, 20),
                title: "pwsh".to_owned(),
                shell_fallback: "pwsh".to_owned(),
                working_directory: None,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                pending_command_status: None,
                pending_program_status: None,
                needs_attention: false,
                unread: false,
                size: TerminalSize { rows: 8, cols: 20 },
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
                project_recognition: Default::default(),
                pending_resize_retry: None,
                resize_retry_attempts: 0,
            },
        );
        let tab = ws
            .topology
            .tabs
            .iter_mut()
            .find(|t| t.id == tab_id)
            .unwrap();
        assert!(tab.split_focused(pane_id, session_id, SplitAxisDto::Horizontal));
    };

    // Single-pane tab: preset is a pure no-op and does not mark dirty.
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ApplyLayoutPreset {
                preset: PaneLayoutPresetDto::Columns,
                anchor_pane: None,
            },
            &wake_tx,
        )
        .unwrap(),
        (false, false)
    );
    assert!(ws.persistence.deadline().is_none());

    // Build a 4-pane tab; set focus to P2 and maximize P1.
    add_pane(&mut ws, TabIdDto(1), 2, 2);
    add_pane(&mut ws, TabIdDto(1), 3, 3);
    add_pane(&mut ws, TabIdDto(1), 4, 4);
    {
        let tab = ws
            .topology
            .tabs
            .iter_mut()
            .find(|t| t.id == TabIdDto(1))
            .unwrap();
        tab.focused_pane = PaneIdDto(2);
        tab.maximized_pane = Some(PaneIdDto(1));
    }

    // Applying MainStack anchored on P3 auto-restores maximize, preserves focus P2 and all sessions, marks dirty.
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ApplyLayoutPreset {
                preset: PaneLayoutPresetDto::MainStack,
                anchor_pane: Some(PaneIdDto(3)),
            },
            &wake_tx,
        )
        .unwrap(),
        (true, false)
    );
    assert!(ws.persistence.deadline().is_some());
    let tab = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(1))
        .unwrap();
    assert_eq!(tab.maximized_pane, None);
    assert_eq!(tab.focused_pane, PaneIdDto(2));
    assert_eq!(tab.panes.len(), 4);
    for sid in [1, 2, 3, 4] {
        assert!(ws.sessions.contains_key(&SessionIdDto(sid)));
    }
    let rects = collect_norm_rects(&tab.tree);
    assert_eq!(rects[0].0, PaneIdDto(3));

    // Broadcast input is preserved across valid preset rearrangement.
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == TabIdDto(1))
        .unwrap()
        .broadcast_input = true;
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ApplyLayoutPreset {
                preset: PaneLayoutPresetDto::Grid,
                anchor_pane: None,
            },
            &wake_tx,
        )
        .unwrap(),
        (true, false)
    );
    let tab = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(1))
        .unwrap();
    assert!(tab.broadcast_input);
    assert_eq!(tab.focused_pane, PaneIdDto(2));

    // Grow to 7 panes and maximize P1: invalid preset must be a pure no-op and leave maximize intact.
    add_pane(&mut ws, TabIdDto(1), 5, 5);
    add_pane(&mut ws, TabIdDto(1), 6, 6);
    add_pane(&mut ws, TabIdDto(1), 7, 7);
    {
        let tab = ws
            .topology
            .tabs
            .iter_mut()
            .find(|t| t.id == TabIdDto(1))
            .unwrap();
        tab.maximized_pane = Some(PaneIdDto(1));
    }
    ws.persistence.set_deadline(None);
    assert_eq!(
        ws.execute_pane_action(
            PaneActionDto::ApplyLayoutPreset {
                preset: PaneLayoutPresetDto::Columns,
                anchor_pane: None,
            },
            &wake_tx,
        )
        .unwrap(),
        (false, false)
    );
    assert!(ws.persistence.deadline().is_none());
    let tab = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(1))
        .unwrap();
    assert_eq!(tab.maximized_pane, Some(PaneIdDto(1)));
    ws.retire_all();
}

#[test]
fn apply_settings_propagates_cursor_baseline_while_preserving_decscusr_override() {
    let (mut ws, sid_baseline) = test_workspace_with_headless_session();
    let sid_override = SessionIdDto(43);
    let mut override_term = Terminal::new_headless(8, 20);
    override_term.put_bytes(b"\x1b[2 q"); // explicit steady block override
    ws.sessions.insert(
        sid_override,
        ServerSession {
            id: sid_override,
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: override_term,
            title: "vim".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );

    let next_settings = harbor_config::Settings {
        cursor: harbor_config::CursorSettings {
            shape: harbor_config::CursorShape::Bar,
            blink: false,
            unfocused: harbor_config::UnfocusedCursorStyle::Hollow,
        },
        ..Default::default()
    };
    let (dto, _updates) = ws.apply_settings(
        harbor_config::SettingsLoad {
            settings: next_settings,
            diagnostics: Vec::new(),
        },
        Instant::now(),
    );
    assert_eq!(
        dto.cursor,
        harbor_config::CursorSettings {
            shape: harbor_config::CursorShape::Bar,
            blink: false,
            unfocused: harbor_config::UnfocusedCursorStyle::Hollow,
        }
    );

    // Non-overridden session adopts steady bar immediately.
    let base_snap = ws.sessions.get(&sid_baseline).unwrap().terminal.snapshot();
    assert_eq!(base_snap.cursor_shape, harbor_config::CursorShape::Bar);
    assert!(!base_snap.cursor_blink);

    // Overridden session keeps steady block until DECSCUSR 0.
    let ov_snap = ws.sessions.get(&sid_override).unwrap().terminal.snapshot();
    assert_eq!(ov_snap.cursor_shape, harbor_config::CursorShape::Block);
    assert!(!ov_snap.cursor_blink);
    ws.sessions
        .get_mut(&sid_override)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b[0 q");
    let reset_snap = ws.sessions.get(&sid_override).unwrap().terminal.snapshot();
    assert_eq!(reset_snap.cursor_shape, harbor_config::CursorShape::Bar);
    assert!(!reset_snap.cursor_blink);
    ws.retire_all();
}

#[test]
fn reset_terminal_cancels_only_matching_search_slot() {
    use harbor_ipc::protocol::{SearchOptionsDto, SearchScopeDto};

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let main_sid = SessionIdDto(1);
    let sp_sid = SessionIdDto(2);
    let tab1 = TabIdDto(1);

    insert_io_session(&mut ws, main_sid, SharedWriter::default());
    insert_io_session(&mut ws, sp_sid, SharedWriter::default());
    ws.topology
        .tabs
        .push(ServerTab::single(tab1, None, PaneIdDto(1), main_sid));
    ws.topology.rail_order.push(RailItemDto::Tab(tab1));
    ws.topology.active_tab = Some(tab1);
    ws.topology.scratchpad_session = Some(sp_sid);

    ws.sessions
        .get_mut(&main_sid)
        .unwrap()
        .terminal
        .put_str("main needle");
    ws.sessions
        .get_mut(&sp_sid)
        .unwrap()
        .terminal
        .put_str("pad needle");

    let now = Instant::now();
    let _ = ws.search_query(
        main_sid,
        Some("needle"),
        SearchOptionsDto::default(),
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    let _ = ws.search_query(
        sp_sid,
        Some("needle"),
        SearchOptionsDto::default(),
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    assert!(ws.has_pending_search());

    // Resetting the scratchpad cancels only scratchpad search; main search stays pending.
    use harbor_ipc::protocol::SessionActionDto;
    let _ = ws.execute_session_action(sp_sid, SessionActionDto::ResetTerminal, now);
    assert!(
        !ws.search
            .slot_has_pending(super::search::SearchSlot::Scratchpad)
    );
    assert!(ws.search.slot_has_pending(super::search::SearchSlot::Main));

    // Re-arm scratchpad search, then reset main: only main search is cancelled.
    let _ = ws.search_query(
        sp_sid,
        Some("needle"),
        SearchOptionsDto::default(),
        SearchScopeDto::CurrentPane,
        None,
        now,
    );
    let _ = ws.execute_session_action(main_sid, SessionActionDto::ResetTerminal, now);
    assert!(!ws.search.slot_has_pending(super::search::SearchSlot::Main));
    assert!(
        ws.search
            .slot_has_pending(super::search::SearchSlot::Scratchpad)
    );

    // retire_all cancels both slots.
    ws.retire_all();
    assert!(!ws.has_pending_search());
}

#[test]
fn server_tab_split_and_rearrange_keep_panes_in_tree_preorder() {
    let mut tab = ServerTab::single(TabIdDto(1), None, PaneIdDto(1), SessionIdDto(10));
    // Split pane 1 into (1, 2), then split pane 1 again into ((1, 3), 2).
    // Insertion order would be [1, 2, 3], whereas tree pre-order is [1, 3, 2].
    assert!(tab.split_pane(
        PaneIdDto(1),
        PaneIdDto(2),
        SessionIdDto(20),
        SplitAxisDto::Horizontal
    ));
    assert!(tab.split_pane(
        PaneIdDto(1),
        PaneIdDto(3),
        SessionIdDto(30),
        SplitAxisDto::Vertical
    ));
    assert_eq!(
        tab.panes().iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![PaneIdDto(1), PaneIdDto(3), PaneIdDto(2)]
    );

    assert!(tab.swap_panes(PaneIdDto(3), PaneIdDto(2)));
    assert_eq!(
        tab.panes().iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![PaneIdDto(1), PaneIdDto(2), PaneIdDto(3)]
    );

    // Removing the focused pane keeps panes synced and clamps focus inside bounds.
    tab.focused_pane = PaneIdDto(3);
    assert!(tab.remove_pane(PaneIdDto(3)).is_some());
    assert_eq!(
        tab.panes().iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![PaneIdDto(1), PaneIdDto(2)]
    );
    assert_eq!(tab.focused_pane, PaneIdDto(2));
}

#[test]
fn broadcast_input_isolates_backpressured_pane_and_keeps_session_alive() {
    use harbor_ipc::protocol::PaneActionDto;
    use harbor_terminal::input::{
        TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
    };
    use std::sync::{Mutex, mpsc};

    struct LiveReader(mpsc::Receiver<()>);
    impl std::io::Read for LiveReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    struct BlockingWriter {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl std::io::Write for BlockingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(tx) = self.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let _ = self.release.lock().unwrap().recv();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let (wake_tx, _wake_rx) = mpsc::channel();
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );

    let (reader_close_tx, reader_close_rx) = mpsc::channel();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocked_terminal = Terminal::new_headless_with_io(
        8,
        20,
        LiveReader(reader_close_rx),
        BlockingWriter {
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
        },
        || true,
    );
    ws.sessions.insert(
        SessionIdDto(1),
        ServerSession {
            id: SessionIdDto(1),
            profile_id: None,
            is_resumed_session: false,
            launch_command: harbor_pty::ShellCommand::default(),
            exit_state: None,
            terminal: blocked_terminal,
            title: "s-1".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
            project_recognition: Default::default(),
            pending_resize_retry: None,
            resize_retry_attempts: 0,
        },
    );
    let w2 = SharedWriter::default();
    insert_io_session(&mut ws, SessionIdDto(2), w2.clone());

    ws.topology.tabs.push(ServerTab {
        id: TabIdDto(1),
        group_id: None,
        custom_title: None,
        color_tag: None,
        pinned: false,
        focused_pane: PaneIdDto(1),
        maximized_pane: None,
        broadcast_input: false,
        tree: PaneTree::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(1)),
            second: Box::new(leaf(2)),
        },
        panes: vec![
            ServerPane {
                id: PaneIdDto(1),
                session_id: SessionIdDto(1),
            },
            ServerPane {
                id: PaneIdDto(2),
                session_id: SessionIdDto(2),
            },
        ],
    });
    ws.topology.rail_order.push(RailItemDto::Tab(TabIdDto(1)));
    ws.topology.active_tab = Some(TabIdDto(1));

    // Enable broadcast input.
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::ToggleBroadcastInput, &wake_tx)
            .unwrap(),
        (true, false)
    );

    // Block session 1's writer thread and fill its 1 MiB write queue.
    let s1 = ws.sessions.get_mut(&SessionIdDto(1)).unwrap();
    s1.terminal.write_pty(b"head").unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let one_mib = vec![b'q'; 1024 * 1024];
    s1.terminal.write_pty(&one_mib).unwrap();

    // Keyboard broadcast must still deliver to healthy pane 2 even though pane 1 hits Backpressure.
    let now = Instant::now();
    ws.handle_terminal_input(
        SessionIdDto(1),
        TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
            TerminalKey::Character('z'),
            TerminalModifiers::default(),
        )),
        now,
    )
    .unwrap();
    assert!(
        ws.sessions[&SessionIdDto(2)]
            .terminal
            .wait_for_pty_writer_idle(Duration::from_secs(2))
    );
    assert_eq!(w2.take_string(), "z");

    // Paste broadcast reports the failure from pane 1 but still delivers to healthy pane 2.
    let paste_err = ws.handle_paste(SessionIdDto(1), "hello").unwrap_err();
    assert!(
        paste_err
            .downcast_ref::<harbor_terminal::PtyWriteError>()
            .is_some_and(|e| matches!(e, harbor_terminal::PtyWriteError::Backpressure { .. }))
    );
    assert!(
        ws.sessions[&SessionIdDto(2)]
            .terminal
            .wait_for_pty_writer_idle(Duration::from_secs(2))
    );
    assert_eq!(w2.take_string(), "hello");

    // Backpressured session remains alive and is not retired/closed.
    assert!(ws.sessions.contains_key(&SessionIdDto(1)));
    assert!(!ws.sessions[&SessionIdDto(1)].terminal.is_session_closed());

    drop(release_tx);
    drop(reader_close_tx);
}

#[test]
fn failed_resize_emits_committed_full_sync_and_bounded_backoff_retries() {
    use harbor_ipc::protocol::ProjectionCellsDto;

    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let sid = SessionIdDto(77);
    insert_host_driven_headless_session(&mut ws, sid, 24, 80);
    ws.topology.tabs = vec![ServerTab::single(TabIdDto(1), None, PaneIdDto(1), sid)];
    ws.topology.active_tab = Some(TabIdDto(1));

    let t0 = Instant::now();
    // Oversized target triggers PreparationError inside advance_resize().
    ws.resize_panes(vec![PaneResizeDto {
        session_id: sid,
        rows: usize::MAX,
        cols: usize::MAX,
    }]);

    let msgs = ws.poll_pending_resizes(true, t0);
    assert_eq!(msgs.len(), 1);
    let ServerMessage::TerminalUpdate {
        session_id,
        projection,
        ..
    } = &msgs[0]
    else {
        panic!("expected TerminalUpdate resync on resize failure");
    };
    assert_eq!(*session_id, sid);
    assert_eq!(projection.rows, 24);
    assert_eq!(projection.cols, 80);
    assert!(matches!(projection.cells, ProjectionCellsDto::Full(_)));
    assert_eq!(ws.sessions[&sid].committed_size().cols, 80);
    assert_eq!(ws.sessions[&sid].resize_retry_attempts, 1);

    // Not due before the 100ms backoff expires.
    assert!(
        ws.poll_pending_resizes(true, t0 + Duration::from_millis(50))
            .is_empty()
    );

    // Subsequent bounded retries follow [100ms, 250ms, 500ms, 1000ms] and then stop.
    let mut current = t0;
    for (idx, backoff) in RESIZE_RETRY_BACKOFFS.iter().enumerate() {
        let deadline = ws
            .earliest_deadline()
            .expect("expected scheduled resize retry deadline");
        assert!(deadline >= current + *backoff);
        current += *backoff;
        let retry_msgs = ws.poll_pending_resizes(true, current);
        assert_eq!(retry_msgs.len(), 1);
        assert!(matches!(
            &retry_msgs[0],
            ServerMessage::TerminalUpdate { projection, .. }
                if projection.rows == 24
                    && projection.cols == 80
                    && matches!(projection.cells, ProjectionCellsDto::Full(_))
        ));
        let expected_attempts = (idx + 2).min(RESIZE_RETRY_MAX_ATTEMPTS as usize) as u8;
        assert_eq!(ws.sessions[&sid].resize_retry_attempts, expected_attempts);
    }

    assert!(ws.earliest_deadline().is_none());
    assert!(ws.sessions[&sid].pending_resize_retry.is_none());
    assert!(
        ws.poll_pending_resizes(true, current + Duration::from_secs(5))
            .is_empty()
    );

    // A new valid ResizePanes request resets retry state and commits cleanly.
    ws.resize_panes(vec![PaneResizeDto {
        session_id: sid,
        rows: 30,
        cols: 110,
    }]);
    assert_eq!(ws.sessions[&sid].resize_retry_attempts, 0);
    let ok_msgs = ws.poll_pending_resizes(true, current + Duration::from_secs(5));
    assert_eq!(ok_msgs.len(), 1);
    assert_eq!(
        ws.sessions[&sid].committed_size(),
        TerminalSize {
            rows: 30,
            cols: 110
        }
    );
}

#[test]
fn newer_resize_panes_supersedes_pending_retry_and_resets_backoff() {
    let mut ws = ServerWorkspace::new(
        None,
        harbor_config::SettingsLoad {
            settings: harbor_config::Settings::default(),
            diagnostics: Vec::new(),
        },
    );
    let sid = SessionIdDto(78);
    insert_host_driven_headless_session(&mut ws, sid, 24, 80);
    ws.topology.tabs = vec![ServerTab::single(TabIdDto(1), None, PaneIdDto(1), sid)];
    ws.topology.active_tab = Some(TabIdDto(1));

    let t0 = Instant::now();
    ws.resize_panes(vec![PaneResizeDto {
        session_id: sid,
        rows: usize::MAX,
        cols: usize::MAX,
    }]);
    let msgs = ws.poll_pending_resizes(true, t0);
    assert_eq!(msgs.len(), 1);
    assert_eq!(ws.sessions[&sid].resize_retry_attempts, 1);
    assert!(ws.sessions[&sid].pending_resize_retry.is_some());

    // Newer valid target clears the pending retry and commits immediately.
    ws.resize_panes(vec![PaneResizeDto {
        session_id: sid,
        rows: 28,
        cols: 96,
    }]);
    assert_eq!(ws.sessions[&sid].resize_retry_attempts, 0);
    assert!(ws.sessions[&sid].pending_resize_retry.is_none());
    let committed = ws.poll_pending_resizes(true, t0 + Duration::from_millis(10));
    assert_eq!(committed.len(), 1);
    assert_eq!(
        ws.sessions[&sid].committed_size(),
        TerminalSize { rows: 28, cols: 96 }
    );
    assert!(ws.earliest_deadline().is_none());
}

#[test]
fn osc133_command_duration_syncs_across_snapshot_delta_scratchpad_and_ris() {
    let (mut ws, sid) = test_workspace_with_headless_session();
    let t0 = Instant::now();

    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session
            .terminal
            .put_str_at("\x1b]133;A\x07$ \x1b]133;B\x07build\x1b]133;C\x07\r\n", t0);
        for i in 0..28 {
            session.terminal.put_str(&format!("out-{i:02}\r\n"));
        }
        session
            .terminal
            .put_str_at("\x1b]133;D;0\x07", t0 + Duration::from_millis(1_400));
        session.command_status = session.terminal.latest_command_status();
        session.command_duration_ms = session.terminal.latest_command_duration_ms();
        session.terminal.command_scroll_up(6);
    }

    let ServerMessage::WorkspaceSnapshot {
        topology, sessions, ..
    } = ws.build_workspace_snapshot(t0 + Duration::from_millis(1_400))
    else {
        panic!("expected WorkspaceSnapshot");
    };
    assert_eq!(topology.tabs[0].command_duration_ms, Some(1_400));
    let sticky = sessions[0]
        .projection
        .sticky_prompt
        .as_ref()
        .expect("sticky prompt");
    assert_eq!(sticky.duration_ms, Some(1_400));

    // Scroll back to bottom so inline prompt duration is synced.
    {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.terminal.command_scroll_to_bottom();
        let update = session
            .terminal
            .read_update(t0 + Duration::from_millis(1_500));
        assert!(
            update
                .command_durations
                .iter()
                .all(|d| d.duration_ms == 1_400)
        );
    }

    // Scratchpad shares identical command_duration_ms propagation and RIS clears it.
    let sp_sid = SessionIdDto(901);
    insert_host_driven_headless_session(&mut ws, sp_sid, 12, 40);
    ws.topology.scratchpad_session = Some(sp_sid);
    {
        let sp = ws.sessions.get_mut(&sp_sid).unwrap();
        sp.terminal
            .put_str_at("\x1b]133;A\x07$ \x1b]133;B\x07ping\x1b]133;C\x07\r\n", t0);
        sp.terminal
            .put_str_at("\x1b]133;D;2\x07", t0 + Duration::from_millis(85));
        sp.command_status = sp.terminal.latest_command_status();
        sp.command_duration_ms = sp.terminal.latest_command_duration_ms();
    }
    let topo = ws.topology();
    assert_eq!(
        topo.scratchpad.as_ref().and_then(|s| s.command_duration_ms),
        Some(85)
    );

    let sp = ws.sessions.get_mut(&sp_sid).unwrap();
    sp.terminal.put_str("\x1bc");
    assert!(sp.reset_metadata());
    assert_eq!(ws.topology().scratchpad.unwrap().command_duration_ms, None);
}

#[test]
fn hold_on_exit_policies_profile_override_non_retroactive_reload_and_scratchpad_exclusion() {
    let mut ws = test_workspace();
    let (tx, _rx) = mpsc::channel();
    let cmd = harbor_pty::ShellCommand {
        program: Some("cmd.exe".to_owned()),
        args: vec!["/C".to_owned(), "exit 0".to_owned()],
        ..Default::default()
    };

    // 1. Default Close removes pane immediately.
    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::Close;
    let (t1, s1) = ws.create_tab(Some(&cmd), &tx).unwrap();
    assert_eq!(
        ws.handle_session_exit(s1),
        SessionExitDisposition::Removed { last_closed: true }
    );
    assert!(ws.topology.tabs.is_empty());
    let _ = t1;

    // 2. Hold keeps exited pane alive and clears progress / program_status.
    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::Hold;
    let (t2, s2) = ws.create_tab(Some(&cmd), &tx).unwrap();
    {
        let sess = ws.sessions.get_mut(&s2).unwrap();
        sess.progress = ProgressState::Indeterminate;
        sess.program_status = Some(ProgramStatusKind::Running);
    }
    assert_eq!(ws.handle_session_exit(s2), SessionExitDisposition::Held);
    assert!(ws.is_session_exited(s2));
    assert_eq!(ws.sessions[&s2].progress, ProgressState::Hidden);
    assert_eq!(ws.sessions[&s2].program_status, None);
    // Repeated exit notification is an idempotent no-op.
    assert_eq!(
        ws.handle_session_exit(s2),
        SessionExitDisposition::AlreadyHandled
    );
    // Topology snapshot carries exit_state across detach/reattach.
    let topo = ws.topology();
    let tab_dto = topo.tabs.iter().find(|t| t.id == t2).unwrap();
    assert!(tab_dto.tree.pane_exit_state(tab_dto.focused_pane).is_some());

    // 3. Profile override beats [shell].exit_behavior and reload is non-retroactive.
    ws.settings.profiles.insert(
        harbor_config::ProfileId::new("err_only").unwrap(),
        harbor_config::SessionProfile {
            name: "ErrOnly".into(),
            launch: harbor_config::ShellSettings::default(),
            project: None,
            integration: None,
            exit_behavior: Some(harbor_config::ExitBehavior::HoldOnError),
        },
    );
    let fail_cmd = harbor_pty::ShellCommand {
        program: Some("cmd.exe".to_owned()),
        args: vec!["/C".to_owned(), "exit 7".to_owned()],
        ..Default::default()
    };
    let (_, _, s_fail) = ws
        .create_tab_in_group_with_profile_ids(
            None,
            Some(&fail_cmd),
            harbor_config::ProfileId::new("err_only"),
            &tx,
        )
        .unwrap();
    // Wait briefly until cmd exits with 7 so shell_exit_code() reports Some(7).
    let deadline = Instant::now() + Duration::from_secs(5);
    while ws.sessions[&s_fail].terminal.shell_exit_code().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ws.sessions[&s_fail].terminal.shell_exit_code(), Some(7));
    assert_eq!(ws.handle_session_exit(s_fail), SessionExitDisposition::Held);
    assert_eq!(
        ws.sessions[&s_fail].exit_state,
        Some(harbor_ipc::protocol::PaneExitStateDto { exit_code: Some(7) })
    );

    // Reloading both [shell] and profile to Close does not retroactively close held panes.
    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::Close;
    ws.settings
        .profiles
        .get_mut("err_only")
        .unwrap()
        .exit_behavior = Some(harbor_config::ExitBehavior::Close);
    assert!(ws.is_session_exited(s2));
    assert!(ws.is_session_exited(s_fail));
    assert_eq!(
        ws.handle_session_exit(s_fail),
        SessionExitDisposition::AlreadyHandled
    );

    // 4. HoldOnError closes on Some(0) and holds on unknown None exit code.
    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::HoldOnError;
    let (_, s_ok) = ws.create_tab(Some(&cmd), &tx).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ws.sessions[&s_ok].terminal.shell_exit_code().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ws.sessions[&s_ok].terminal.shell_exit_code(), Some(0));
    assert!(matches!(
        ws.handle_session_exit(s_ok),
        SessionExitDisposition::Removed { .. }
    ));

    let s_unknown = SessionIdDto(950);
    insert_host_driven_headless_session(&mut ws, s_unknown, 12, 40);
    ws.topology.tabs.push(ServerTab::single(
        TabIdDto(950),
        None,
        PaneIdDto(950),
        s_unknown,
    ));
    assert_eq!(ws.sessions[&s_unknown].terminal.shell_exit_code(), None);
    assert_eq!(
        ws.handle_session_exit(s_unknown),
        SessionExitDisposition::Held
    );
    assert_eq!(
        ws.sessions[&s_unknown].exit_state,
        Some(harbor_ipc::protocol::PaneExitStateDto { exit_code: None })
    );

    // 5. Scratchpad always closes on exit even when [shell].exit_behavior = Hold.
    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::Hold;
    let sp_sid = SessionIdDto(951);
    insert_host_driven_headless_session(&mut ws, sp_sid, 12, 40);
    ws.topology.scratchpad_session = Some(sp_sid);
    assert_eq!(
        ws.handle_session_exit(sp_sid),
        SessionExitDisposition::Removed { last_closed: false }
    );
    assert_eq!(ws.topology.scratchpad_session, None);
}

#[test]
fn held_exited_pane_restart_cwd_precedence_failure_preservation_and_isolation() {
    use harbor_terminal::input::{
        TerminalEvent, TerminalKey, TerminalKeyMetadata, TerminalKeyboardEvent, TerminalModifiers,
    };

    let mut ws = test_workspace();
    let (tx, _rx) = mpsc::channel();
    let dir_a = std::env::temp_dir().join(format!("harbor-hold-a-{}", std::process::id()));
    let dir_b = std::env::temp_dir().join(format!("harbor-hold-b-{}", std::process::id()));
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    ws.settings.shell.exit_behavior = harbor_config::ExitBehavior::Hold;
    let launch_a = harbor_pty::ShellCommand {
        program: Some("cmd.exe".to_owned()),
        args: vec!["/K".to_owned()],
        directory: Some(dir_a.clone()),
        ..Default::default()
    };
    let (tab_id, pane1, s1) = ws
        .create_tab_in_group_with_profile_ids(None, Some(&launch_a), None, &tx)
        .unwrap();
    let (pane2, s2) = ws
        .split_pane_with_profile(
            panes::SplitSpec {
                tab_id,
                target_pane: pane1,
                axis: SplitAxisDto::Vertical,
                cmd: &launch_a,
                profile_id: None,
                size: TerminalSize { rows: 24, cols: 80 },
            },
            &tx,
        )
        .unwrap();
    ws.topology.tabs[0].set_split_ratio(&[], 0.37);
    ws.topology.tabs[0].broadcast_input = true;

    // Report validated local CWD B on pane1, keep none on pane2.
    let dir_b_str = dir_b.to_string_lossy().into_owned();
    let wd_b = {
        let mut t = harbor_terminal::Terminal::new_headless(4, 80);
        t.put_str(&format!("\x1b]9;9;{dir_b_str}\x1b\\"));
        t.drain_output_events()
            .into_iter()
            .find_map(|event| match event {
                TerminalOutputEvent::WorkingDirectoryChanged(meta) => Some(meta),
                _ => None,
            })
            .expect("valid OSC 9;9 working directory")
    };
    ws.sessions.get_mut(&s1).unwrap().working_directory = Some(wd_b);
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_str("FINAL OUTPUT LINE");
    assert_eq!(ws.handle_session_exit(s1), SessionExitDisposition::Held);

    // 1. Plain Enter/NumpadEnter outside Copy Mode triggers restart; modified/repeat/other keys do not.
    let enter = TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
        TerminalKey::Enter,
        TerminalModifiers::default(),
    ));
    let numpad_enter = TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
        TerminalKey::NumpadEnter,
        TerminalModifiers::default(),
    ));
    let shift_enter = TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
        TerminalKey::Enter,
        TerminalModifiers {
            shift: true,
            ..Default::default()
        },
    ));
    let repeat_enter = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Enter,
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            repeat: true,
            ..Default::default()
        },
    });
    let char_a = TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
        TerminalKey::Character('a'),
        TerminalModifiers::default(),
    ));
    assert_eq!(ws.restart_pane_for_input(s1, &enter), Some(pane1));
    assert_eq!(ws.restart_pane_for_input(s1, &numpad_enter), Some(pane1));
    assert_eq!(ws.restart_pane_for_input(s1, &shift_enter), None);
    assert_eq!(ws.restart_pane_for_input(s1, &repeat_enter), None);
    assert_eq!(ws.restart_pane_for_input(s1, &char_a), None);
    assert_eq!(ws.restart_pane_for_input(s2, &enter), None);

    // Vi Copy Mode blocks Enter restart.
    ws.sessions.get_mut(&s1).unwrap().terminal.enter_copy_mode();
    assert_eq!(ws.restart_pane_for_input(s1, &enter), None);
    ws.sessions.get_mut(&s1).unwrap().terminal.exit_copy_mode();

    // 2. Typing on held pane is ignored; Broadcast Input from live sibling excludes held pane.
    let (updates, effects) = ws
        .handle_terminal_input(s1, char_a.clone(), Instant::now())
        .unwrap();
    assert!(updates.is_empty());
    assert!(effects.is_empty());
    let (b_updates, _) = ws
        .handle_terminal_input(s2, char_a, Instant::now())
        .unwrap();
    assert!(b_updates.iter().all(|m| match m {
        ServerMessage::TerminalUpdate { session_id, .. } => *session_id != s1,
        _ => true,
    }));

    // 3. harbor ctl capture succeeds on held pane; send returns explicit exited error.
    let cap = ws
        .control_capture(
            Some(pane1),
            harbor_ipc::protocol::ControlCaptureMode::Visible,
        )
        .unwrap();
    assert!(cap.text.contains("FINAL OUTPUT LINE"));
    let send_err = ws
        .control_send(
            Some(pane1),
            harbor_ipc::protocol::ControlSendPayload::Text {
                text: "echo hi".into(),
                enter: true,
                no_paste: true,
            },
            Instant::now(),
        )
        .unwrap_err();
    assert!(send_err.to_string().contains("exited"));

    // 4. Failed restart keeps held pane and previous output intact.
    {
        let sess = ws.sessions.get_mut(&s1).unwrap();
        sess.launch_command.executable_policy = harbor_pty::ExecutablePolicy::Strict;
        sess.launch_command.program = Some("harbor-nonexistent-binary-321.exe".to_owned());
    }
    assert!(ws.restart_pane(pane1, &tx).is_err());
    assert!(ws.is_session_exited(s1));
    assert!(
        ws.control_capture(
            Some(pane1),
            harbor_ipc::protocol::ControlCaptureMode::Visible
        )
        .unwrap()
        .text
        .contains("FINAL OUTPUT LINE")
    );

    // 5. Successful restart preserves pane_id/split ratio, swaps session_id, prefers local CWD B.
    ws.sessions.get_mut(&s1).unwrap().launch_command = launch_a.clone();
    let new_s1 = ws.restart_pane(pane1, &tx).unwrap().expect("restarted s1");
    assert_ne!(new_s1, s1);
    assert!(!ws.sessions.contains_key(&s1));
    assert!(!ws.is_session_exited(new_s1));
    assert_eq!(
        ws.sessions[&new_s1].launch_command.directory,
        Some(dir_b.clone())
    );
    let tab = &ws.topology.tabs[0];
    assert_eq!(tab.panes[0].id, pane1);
    assert_eq!(tab.panes[0].session_id, new_s1);
    assert_eq!(tab.panes[1].id, pane2);
    match &tab.tree {
        pane_tree::PaneTree::Split { ratio, .. } => assert!((*ratio - 0.37).abs() < 1e-5),
        _ => panic!("expected split tree preserved"),
    }

    // 6. Restart without local CWD falls back to initial launch directory A.
    assert_eq!(ws.handle_session_exit(s2), SessionExitDisposition::Held);
    let new_s2 = ws.restart_pane(pane2, &tx).unwrap().expect("restarted s2");
    assert_ne!(new_s2, s2);
    assert_eq!(
        ws.sessions[&new_s2].launch_command.directory,
        Some(dir_a.clone())
    );

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn tab_rename_normalization_and_dynamic_title_restoration() {
    assert_eq!(normalize_tab_title("  \t\r\n  "), None);
    assert_eq!(
        normalize_tab_title("  API\x07 Server\n  "),
        Some("API Server".to_owned())
    );
    let long = "x".repeat(140);
    assert_eq!(normalize_tab_title(&long).unwrap().chars().count(), 120);

    let (_dir, mut ws, _state) = test_workspace_for_persistence(false);
    let (tx, _rx) = std::sync::mpsc::channel();
    let s1 = SessionIdDto(1);
    let t1 = TabIdDto(1);
    let p1 = PaneIdDto(1);
    insert_host_driven_headless_session(&mut ws, s1, 12, 40);
    ws.sessions.get_mut(&s1).unwrap().title = "build-1".to_owned();
    ws.topology.tabs.push(ServerTab::single(t1, None, p1, s1));
    ws.topology.rail_order.push(RailItemDto::Tab(t1));
    ws.topology.active_tab = Some(t1);

    let (changed, _) = ws
        .execute_tab_action(
            TabActionDto::SetTitle {
                tab_id: t1,
                title: Some("  API\x1b Server  ".to_owned()),
            },
            &tx,
        )
        .unwrap();
    assert!(changed);
    ws.sessions.get_mut(&s1).unwrap().title = "build-2".to_owned();
    let tab = ws.topology().tabs.into_iter().next().unwrap();
    assert_eq!(tab.title, "API Server");
    assert_eq!(tab.custom_title.as_deref(), Some("API Server"));

    // Clearing via whitespace-only restores live dynamic title immediately.
    let (changed, _) = ws
        .execute_tab_action(
            TabActionDto::SetTitle {
                tab_id: t1,
                title: Some("   ".to_owned()),
            },
            &tx,
        )
        .unwrap();
    assert!(changed);
    let tab = ws.topology().tabs.into_iter().next().unwrap();
    assert_eq!(tab.title, "build-2");
    assert_eq!(tab.custom_title, None);
}

#[test]
fn tab_pin_ordering_is_container_scoped_and_guards_closes() {
    let (_dir, mut ws, _state) = test_workspace_for_persistence(false);
    let (tx, _rx) = std::sync::mpsc::channel();
    let gid = GroupIdDto(10);
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Repo".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: false,
        persistent: false,
    });
    for (tid, sid, group) in [
        (1u64, 101u64, None),
        (2, 102, None),
        (3, 103, None),
        (4, 104, Some(gid)),
        (5, 105, Some(gid)),
        (6, 106, Some(gid)),
    ] {
        let s = SessionIdDto(sid);
        insert_host_driven_headless_session(&mut ws, s, 12, 40);
        ws.topology
            .tabs
            .push(ServerTab::single(TabIdDto(tid), group, PaneIdDto(tid), s));
    }
    ws.topology.rail_order = vec![
        RailItemDto::Tab(TabIdDto(1)),
        RailItemDto::Tab(TabIdDto(2)),
        RailItemDto::Group(gid),
        RailItemDto::Tab(TabIdDto(3)),
    ];
    ws.topology.active_tab = Some(TabIdDto(3));
    ws.topology.normalize_tab_order();

    // Pin ungrouped tab 3 -> floats to top of ungrouped rail without entering group.
    assert!(
        ws.execute_tab_action(
            TabActionDto::SetPinned {
                tab_id: TabIdDto(3),
                pinned: true,
            },
            &tx,
        )
        .unwrap()
        .0
    );
    assert_eq!(
        ws.topology.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(3)),
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Tab(TabIdDto(2)),
            RailItemDto::Group(gid),
        ]
    );
    assert_eq!(
        ws.topology
            .tabs
            .iter()
            .find(|t| t.id == TabIdDto(3))
            .unwrap()
            .group_id,
        None
    );

    // Pin grouped tab 6 -> floats to top of group's pinned zone.
    assert!(
        ws.execute_tab_action(
            TabActionDto::SetPinned {
                tab_id: TabIdDto(6),
                pinned: true,
            },
            &tx,
        )
        .unwrap()
        .0
    );
    let group_tabs: Vec<u64> = ws
        .topology
        .tabs
        .iter()
        .filter(|t| t.group_id == Some(gid))
        .map(|t| t.id.0)
        .collect();
    assert_eq!(group_tabs, vec![6, 4, 5]);

    // Move pinned ungrouped tab 3 into group -> stays in pinned zone of target group.
    ws.execute_group_action(harbor_ipc::protocol::GroupActionDto::MoveTab {
        tab_id: TabIdDto(3),
        group_id: Some(gid),
        index: Some(2),
    })
    .unwrap();
    let group_tabs: Vec<u64> = ws
        .topology
        .tabs
        .iter()
        .filter(|t| t.group_id == Some(gid))
        .map(|t| t.id.0)
        .collect();
    assert_eq!(group_tabs, vec![6, 3, 4, 5]);

    // Unpin tab 6 -> moves to start of group's unpinned zone (after pinned tab 3).
    ws.execute_tab_action(
        TabActionDto::SetPinned {
            tab_id: TabIdDto(6),
            pinned: false,
        },
        &tx,
    )
    .unwrap();
    let group_tabs: Vec<u64> = ws
        .topology
        .tabs
        .iter()
        .filter(|t| t.group_id == Some(gid))
        .map(|t| t.id.0)
        .collect();
    assert_eq!(group_tabs, vec![3, 6, 4, 5]);

    // Unconfirmed Close / CloseActive / last-pane Close are refused on pinned tab 3.
    ws.topology.active_tab = Some(TabIdDto(3));
    assert_eq!(
        ws.execute_tab_action(TabActionDto::Close(TabIdDto(3)), &tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_tab_action(TabActionDto::CloseActive, &tx)
            .unwrap(),
        (false, false)
    );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Close, &tx).unwrap(),
        (false, false)
    );
    assert!(ws.topology.tabs.iter().any(|t| t.id == TabIdDto(3)));

    // Adding a second pane lets non-last PaneActionDto::Close proceed immediately.
    let extra_sid = SessionIdDto(203);
    insert_host_driven_headless_session(&mut ws, extra_sid, 12, 40);
    ws.topology
        .tabs
        .iter_mut()
        .find(|t| t.id == TabIdDto(3))
        .unwrap()
        .split_pane(
            PaneIdDto(3),
            PaneIdDto(203),
            extra_sid,
            SplitAxisDto::Horizontal,
        );
    assert_eq!(
        ws.execute_pane_action(PaneActionDto::Close, &tx).unwrap(),
        (true, false)
    );
    assert_eq!(
        ws.topology
            .tabs
            .iter()
            .find(|t| t.id == TabIdDto(3))
            .unwrap()
            .panes
            .len(),
        1
    );

    // ForceClose succeeds on pinned tab 3.
    assert_eq!(
        ws.execute_tab_action(TabActionDto::ForceClose(TabIdDto(3)), &tx)
            .unwrap(),
        (true, false)
    );
    assert!(!ws.topology.tabs.iter().any(|t| t.id == TabIdDto(3)));

    // Natural session exit (remove_session_pane) closes a pinned tab without guard.
    ws.execute_tab_action(
        TabActionDto::SetPinned {
            tab_id: TabIdDto(1),
            pinned: true,
        },
        &tx,
    )
    .unwrap();
    assert_eq!(ws.remove_session_pane(SessionIdDto(101)), (true, false));
    assert!(!ws.topology.tabs.iter().any(|t| t.id == TabIdDto(1)));
}

#[test]
fn group_color_tag_is_single_source_and_clears_tab_color_on_group_entry() {
    use harbor_ipc::protocol::TabColorTagDto;
    let (_dir, mut ws, _state) = test_workspace_for_persistence(false);
    let (tx, _rx) = std::sync::mpsc::channel();
    let gid = GroupIdDto(10);
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Repo".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: false,
        persistent: false,
    });
    for (tid, sid, group) in [(1u64, 101u64, None), (2, 102, None), (3, 103, Some(gid))] {
        let s = SessionIdDto(sid);
        insert_host_driven_headless_session(&mut ws, s, 12, 40);
        ws.topology
            .tabs
            .push(ServerTab::single(TabIdDto(tid), group, PaneIdDto(tid), s));
    }
    ws.topology.rail_order = vec![
        RailItemDto::Tab(TabIdDto(1)),
        RailItemDto::Tab(TabIdDto(2)),
        RailItemDto::Group(gid),
    ];
    ws.topology.normalize_tab_order();

    // Ungrouped tab accepts color_tag.
    assert!(
        ws.execute_tab_action(
            TabActionDto::SetColorTag {
                tab_id: TabIdDto(1),
                color_tag: Some(TabColorTagDto::Blue),
            },
            &tx,
        )
        .unwrap()
        .0
    );
    assert!(
        ws.execute_tab_action(
            TabActionDto::SetColorTag {
                tab_id: TabIdDto(2),
                color_tag: Some(TabColorTagDto::Red),
            },
            &tx,
        )
        .unwrap()
        .0
    );

    // Grouped tab rejects/ignores direct SetColorTag.
    assert!(
        !ws.execute_tab_action(
            TabActionDto::SetColorTag {
                tab_id: TabIdDto(3),
                color_tag: Some(TabColorTagDto::Yellow),
            },
            &tx,
        )
        .unwrap()
        .0
    );
    assert_eq!(
        ws.topology
            .tabs
            .iter()
            .find(|t| t.id == TabIdDto(3))
            .unwrap()
            .color_tag,
        None
    );

    // Group SetColorTag updates group color.
    assert!(
        ws.execute_group_action(GroupActionDto::SetColorTag {
            group_id: gid,
            color_tag: Some(TabColorTagDto::Green),
        })
        .unwrap()
    );
    assert_eq!(
        ws.topology().groups.into_iter().next().unwrap().color_tag,
        Some(TabColorTagDto::Green)
    );

    // MoveTab into group clears independent tab color_tag.
    ws.execute_group_action(GroupActionDto::MoveTab {
        tab_id: TabIdDto(1),
        group_id: Some(gid),
        index: None,
    })
    .unwrap();
    assert_eq!(
        ws.topology
            .tabs
            .iter()
            .find(|t| t.id == TabIdDto(1))
            .unwrap()
            .color_tag,
        None
    );

    // CreateFromTabs clears both tabs' independent color_tag.
    let s4 = SessionIdDto(104);
    insert_host_driven_headless_session(&mut ws, s4, 12, 40);
    ws.topology
        .tabs
        .push(ServerTab::single(TabIdDto(4), None, PaneIdDto(4), s4));
    ws.topology.rail_order.push(RailItemDto::Tab(TabIdDto(4)));
    ws.execute_tab_action(
        TabActionDto::SetColorTag {
            tab_id: TabIdDto(4),
            color_tag: Some(TabColorTagDto::Purple),
        },
        &tx,
    )
    .unwrap();
    ws.execute_group_action(GroupActionDto::CreateFromTabs {
        dragged_tab: TabIdDto(2),
        target_tab: TabIdDto(4),
    })
    .unwrap();
    for tid in [TabIdDto(2), TabIdDto(4)] {
        assert_eq!(
            ws.topology
                .tabs
                .iter()
                .find(|t| t.id == tid)
                .unwrap()
                .color_tag,
            None
        );
    }
}

#[test]
fn control_ls_and_control_tab_metadata_targeting_normalization_and_group_guard() {
    use harbor_ipc::protocol::{
        ControlFocusTarget, ControlTabColorUpdate, ControlTabTitleUpdate, TabColorTagDto,
    };

    let (_dir, mut ws, _state) = test_workspace_for_persistence(true);
    let gid = GroupIdDto(20);
    ws.topology.groups.push(ServerTabGroup {
        id: gid,
        name: "Grouped".to_owned(),
        default_directory: None,
        color_tag: Some(TabColorTagDto::Blue),
        collapsed: false,
        persistent: false,
    });
    for (tid, sid, group, dyn_title) in [
        (1u64, 201u64, None, "shell-1"),
        (2, 202, None, "shell-2"),
        (3, 203, Some(gid), "shell-3"),
    ] {
        let s = SessionIdDto(sid);
        insert_host_driven_headless_session(&mut ws, s, 12, 40);
        ws.sessions.get_mut(&s).unwrap().title = dyn_title.to_owned();
        ws.topology
            .tabs
            .push(ServerTab::single(TabIdDto(tid), group, PaneIdDto(tid), s));
    }
    ws.topology.rail_order = vec![
        RailItemDto::Tab(TabIdDto(1)),
        RailItemDto::Tab(TabIdDto(2)),
        RailItemDto::Group(gid),
    ];
    ws.topology.active_tab = Some(TabIdDto(1));
    ws.topology.normalize_tab_order();
    ws.flush_workspace_state_if_enabled();

    // Missing mutation flags and unknown targets fail.
    assert!(ws.control_tab(None, None, None, None).is_err());
    assert!(
        ws.control_tab(
            Some(ControlFocusTarget::Tab(TabIdDto(99))),
            None,
            None,
            Some(true),
        )
        .is_err()
    );
    assert!(
        ws.control_tab(
            Some(ControlFocusTarget::Pane(PaneIdDto(99))),
            None,
            None,
            Some(true),
        )
        .is_err()
    );

    // Active-tab fallback (target = None) sets normalized custom title, color tag, and pins.
    let (res, changed) = ws
        .control_tab(
            None,
            Some(ControlTabTitleUpdate::Set("  API\x07 Server  ".to_owned())),
            Some(ControlTabColorUpdate::Set(TabColorTagDto::Green)),
            Some(true),
        )
        .unwrap();
    assert!(changed);
    assert_eq!(res.tab_id, TabIdDto(1));
    assert_eq!(res.title, "API Server");
    assert_eq!(res.custom_title.as_deref(), Some("API Server"));
    assert_eq!(res.color_tag, Some(TabColorTagDto::Green));
    assert!(res.pinned);
    assert!(ws.persistence.deadline().is_some());

    // Pinning tab 2 floats it into ungrouped pinned zone; pane target addresses tab 2.
    ws.flush_workspace_state_if_enabled();
    let (res2, changed2) = ws
        .control_tab(
            Some(ControlFocusTarget::Pane(PaneIdDto(2))),
            Some(ControlTabTitleUpdate::Set("Build".to_owned())),
            None,
            Some(true),
        )
        .unwrap();
    assert!(changed2);
    assert_eq!(res2.tab_id, TabIdDto(2));
    assert!(res2.pinned);
    assert!(ws.persistence.deadline().is_some());

    // Clearing title after dynamic title change restores live dynamic title.
    ws.sessions.get_mut(&SessionIdDto(201)).unwrap().title = "shell-1-live".to_owned();
    let (cleared, changed3) = ws
        .control_tab(
            Some(ControlFocusTarget::Tab(TabIdDto(1))),
            Some(ControlTabTitleUpdate::Clear),
            Some(ControlTabColorUpdate::Clear),
            Some(false),
        )
        .unwrap();
    assert!(changed3);
    assert_eq!(cleared.title, "shell-1-live");
    assert_eq!(cleared.custom_title, None);
    assert_eq!(cleared.color_tag, None);
    assert!(!cleared.pinned);

    // Unpinning tab 1 keeps pinned tab 2 ahead of tab 1 in the ungrouped rail.
    let ls = ws.control_ls();
    let ungrouped_order: Vec<u64> = ls
        .tabs
        .iter()
        .filter(|t| t.group_id.is_none())
        .map(|t| t.id.0)
        .collect();
    assert_eq!(ungrouped_order, vec![2, 1]);
    let tab2 = ls.tabs.iter().find(|t| t.id == TabIdDto(2)).unwrap();
    assert_eq!(tab2.custom_title.as_deref(), Some("Build"));
    assert_eq!(tab2.color_tag, None);
    assert!(tab2.pinned);
    let tab1 = ls.tabs.iter().find(|t| t.id == TabIdDto(1)).unwrap();
    assert_eq!(tab1.custom_title, None);
    assert_eq!(tab1.title, "shell-1-live");
    assert!(!tab1.pinned);

    // Repeating an identical mutation reports changed = false.
    ws.flush_workspace_state_if_enabled();
    let (_, changed_noop) = ws
        .control_tab(
            Some(ControlFocusTarget::Tab(TabIdDto(2))),
            Some(ControlTabTitleUpdate::Set("Build".to_owned())),
            None,
            Some(true),
        )
        .unwrap();
    assert!(!changed_noop);
    assert!(ws.persistence.deadline().is_none());

    // Grouped tab rejects color_tag updates without mutating title or pin state.
    assert!(
        ws.control_tab(
            Some(ControlFocusTarget::Tab(TabIdDto(3))),
            Some(ControlTabTitleUpdate::Set("ShouldNotApply".to_owned())),
            Some(ControlTabColorUpdate::Set(TabColorTagDto::Red)),
            Some(true),
        )
        .is_err()
    );
    let tab3 = ws
        .topology
        .tabs
        .iter()
        .find(|t| t.id == TabIdDto(3))
        .unwrap();
    assert_eq!(tab3.custom_title, None);
    assert_eq!(tab3.color_tag, None);
    assert!(!tab3.pinned);
}

#[test]
fn move_group_reorders_groups_clamps_pinned_zone_and_persists() {
    let (dir, mut ws, _state) = test_workspace_for_persistence(true);
    let group_state_path = harbor_config::tab_groups_path_in_dir(dir.path(), None);

    let g1 = GroupIdDto(1);
    let g2 = GroupIdDto(2);
    let g3 = GroupIdDto(3);
    ws.topology.groups = vec![
        ServerTabGroup {
            id: g1,
            name: "Alpha".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: false,
            persistent: true,
        },
        ServerTabGroup {
            id: g2,
            name: "Temp".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: true,
            persistent: false,
        },
        ServerTabGroup {
            id: g3,
            name: "Beta".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: false,
            persistent: true,
        },
    ];
    for (tid, sid, group, pinned) in [
        (1u64, 301u64, None, true),
        (2, 302, None, false),
        (3, 303, Some(g1), false),
        (4, 304, Some(g1), false),
        (5, 305, Some(g2), false),
        (6, 306, Some(g3), false),
    ] {
        let s = SessionIdDto(sid);
        insert_host_driven_headless_session(&mut ws, s, 12, 40);
        let mut tab = ServerTab::single(TabIdDto(tid), group, PaneIdDto(tid), s);
        tab.pinned = pinned;
        ws.topology.tabs.push(tab);
    }
    ws.topology.rail_order = vec![
        RailItemDto::Tab(TabIdDto(1)),
        RailItemDto::Tab(TabIdDto(2)),
        RailItemDto::Group(g1),
        RailItemDto::Group(g2),
        RailItemDto::Group(g3),
    ];
    ws.topology.active_tab = Some(TabIdDto(1));
    ws.topology.normalize_tab_order();
    ws.flush_workspace_state_if_enabled();

    // Moving unknown group fails.
    assert!(
        ws.execute_group_action(GroupActionDto::MoveGroup {
            group_id: GroupIdDto(99),
            index: 0,
        })
        .is_err()
    );

    // Moving g1 to its current position (index 2) is a no-op and does not dirty workspace state.
    let changed = ws
        .execute_group_action(GroupActionDto::MoveGroup {
            group_id: g1,
            index: 2,
        })
        .unwrap();
    assert!(!changed);
    assert!(ws.persistence.deadline().is_none());

    // Moving g3 to index 0 clamps behind pinned ungrouped tab 1 and preserves g1's member order.
    let changed = ws
        .execute_group_action(GroupActionDto::MoveGroup {
            group_id: g3,
            index: 0,
        })
        .unwrap();
    assert!(changed);
    assert!(ws.persistence.deadline().is_some());
    assert_eq!(
        ws.topology.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Group(g3),
            RailItemDto::Tab(TabIdDto(2)),
            RailItemDto::Group(g1),
            RailItemDto::Group(g2),
        ]
    );
    let g1_members: Vec<u64> = ws
        .topology
        .tabs
        .iter()
        .filter(|t| t.group_id == Some(g1))
        .map(|t| t.id.0)
        .collect();
    assert_eq!(g1_members, vec![3, 4]);

    // Persistent group order in tab-groups.json updates to [g3, g1].
    let persisted = crate::group_state::load_persisted_groups(&group_state_path);
    assert_eq!(
        persisted.iter().map(|g| g.id).collect::<Vec<_>>(),
        vec![g3, g1]
    );

    // Moving transient group g2 past ungrouped tab 2 succeeds and preserves persisted order.
    ws.flush_workspace_state_if_enabled();
    let changed = ws
        .execute_group_action(GroupActionDto::MoveGroup {
            group_id: g2,
            index: 1,
        })
        .unwrap();
    assert!(changed);
    assert_eq!(
        ws.topology.rail_order,
        vec![
            RailItemDto::Tab(TabIdDto(1)),
            RailItemDto::Group(g2),
            RailItemDto::Group(g3),
            RailItemDto::Tab(TabIdDto(2)),
            RailItemDto::Group(g1),
        ]
    );
    let persisted_after = crate::group_state::load_persisted_groups(&group_state_path);
    assert_eq!(
        persisted_after.iter().map(|g| g.id).collect::<Vec<_>>(),
        vec![g3, g1]
    );
}

#[test]
fn pending_tab_status_badges_arm_in_background_or_unfocused_and_clear_on_view() {
    let mut ws = test_workspace();
    let (tab1, s1) = add_headless_tab(&mut ws, None);
    let (tab2, s2) = add_headless_tab(&mut ws, None);
    ws.topology.active_tab = Some(tab1);
    let now = Instant::now();

    // 1. Running states never arm pending badges, and CommandExecuted clears stale pending completion.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;C\x07\x1b]7501;running\x07");
    ws.drain_session_output(s2, true, true, now);
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);
    assert_eq!(
        ws.sessions[&s2].command_status,
        Some(CommandStatus::Running)
    );
    assert_eq!(
        ws.sessions[&s2].program_status,
        Some(ProgramStatusKind::Running)
    );

    // 2. Background tab completion (0, nonzero, None) and alerts (WaitingInput, Error) arm pending_*.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;0\x07\x1b]7501;waiting_input\x07");
    let out = ws.drain_session_output(s2, true, true, now);
    assert!(out.topology_changed);
    assert_eq!(
        ws.sessions[&s2].pending_command_status,
        Some(CommandStatus::Finished(Some(0)))
    );
    assert_eq!(
        ws.sessions[&s2].pending_program_status,
        Some(ProgramStatusKind::WaitingInput)
    );

    // New command execution clears pending_command_status; Running clears pending_program_status.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;C\x07\x1b]7501;running\x07");
    let out = ws.drain_session_output(s2, true, true, now);
    assert!(out.topology_changed);
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);

    // Nonzero completion and Error alert arm again.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;2\x07\x1b]7501;error\x07");
    ws.drain_session_output(s2, true, true, now);
    assert_eq!(
        ws.sessions[&s2].pending_command_status,
        Some(CommandStatus::Finished(Some(2)))
    );
    assert_eq!(
        ws.sessions[&s2].pending_program_status,
        Some(ProgramStatusKind::Error)
    );

    // 3. Activating tab2 clears pending badges while keeping raw status for tooltips & harbor ctl ls.
    assert!(ws.activate_tab(tab2));
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);
    assert_eq!(
        ws.sessions[&s2].command_status,
        Some(CommandStatus::Finished(Some(2)))
    );
    assert_eq!(
        ws.sessions[&s2].program_status,
        Some(ProgramStatusKind::Error)
    );
    let ctl = ws.control_ls();
    let ctl_tab2 = ctl.tabs.iter().find(|t| t.id == tab2).unwrap();
    assert_eq!(
        ctl_tab2.panes[0].command_status,
        Some(CommandStatus::Finished(Some(2)))
    );
    assert_eq!(
        ctl_tab2.panes[0].program_status,
        Some(ProgramStatusKind::Error)
    );

    // Switching away does not re-arm already acknowledged badges.
    assert!(ws.activate_tab(tab1));
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);

    // 4. Consecutive identical completion in background re-arms pending_command_status.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;0\x07");
    ws.drain_session_output(s2, true, true, now);
    assert_eq!(
        ws.sessions[&s2].pending_command_status,
        Some(CommandStatus::Finished(Some(0)))
    );
    assert!(ws.activate_tab(tab2));
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert!(ws.activate_tab(tab1));
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;0\x07");
    let out = ws.drain_session_output(s2, true, true, now);
    assert!(out.topology_changed);
    assert_eq!(
        ws.sessions[&s2].pending_command_status,
        Some(CommandStatus::Finished(Some(0)))
    );

    // 5. Active tab while window is focused stays silent; raw status still updates.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;0\x07\x1b]7501;waiting_input\x07");
    ws.drain_session_output(s1, true, true, now);
    assert_eq!(ws.sessions[&s1].pending_command_status, None);
    assert_eq!(ws.sessions[&s1].pending_program_status, None);
    assert_eq!(
        ws.sessions[&s1].command_status,
        Some(CommandStatus::Finished(Some(0)))
    );
    assert_eq!(
        ws.sessions[&s1].program_status,
        Some(ProgramStatusKind::WaitingInput)
    );

    // 6. Active tab while window is unfocused or detached DOES arm pending badges,
    // and clear_active_tab_pending_status() clears them on focus gain.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D\x07\x1b]7501;error\x07");
    let out = ws.drain_session_output(s1, true, false, now);
    assert!(out.topology_changed);
    assert_eq!(
        ws.sessions[&s1].pending_command_status,
        Some(CommandStatus::Finished(None))
    );
    assert_eq!(
        ws.sessions[&s1].pending_program_status,
        Some(ProgramStatusKind::Error)
    );
    assert!(ws.clear_active_tab_pending_status());
    assert_eq!(ws.sessions[&s1].pending_command_status, None);
    assert_eq!(ws.sessions[&s1].pending_program_status, None);
    assert!(!ws.clear_active_tab_pending_status());

    // Detached client also arms active tab.
    ws.sessions
        .get_mut(&s1)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b]133;D;3\x07");
    ws.drain_session_output(s1, false, false, now);
    assert_eq!(
        ws.sessions[&s1].pending_command_status,
        Some(CommandStatus::Finished(Some(3)))
    );

    // 7. Closing active tab clears pending badges on the fallback tab.
    assert!(!ws.close_tab(tab1));
    assert_eq!(ws.topology.active_tab, Some(tab2));
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);

    // 8. Alt-screen OSC 133;D does not arm pending_command_status.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b[?1049h\x1b]133;D;1\x07");
    ws.drain_session_output(s2, true, false, now);
    assert_eq!(ws.sessions[&s2].pending_command_status, None);

    // 9. RIS / reset_metadata clears pending status badges.
    ws.sessions
        .get_mut(&s2)
        .unwrap()
        .terminal
        .put_bytes(b"\x1b[?1049l\x1b]133;D;1\x07\x1b]7501;error\x07");
    ws.drain_session_output(s2, true, false, now);
    assert!(ws.sessions[&s2].pending_command_status.is_some());
    assert!(ws.sessions[&s2].pending_program_status.is_some());
    assert!(ws.sessions.get_mut(&s2).unwrap().reset_metadata());
    assert_eq!(ws.sessions[&s2].pending_command_status, None);
    assert_eq!(ws.sessions[&s2].pending_program_status, None);
}
