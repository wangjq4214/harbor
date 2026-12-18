use std::time::Instant;

use harbor_ipc::protocol::PaneResizeDto;
use harbor_terminal::TerminalOutputEvent;

use super::*;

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
            terminal: term,
            title: "pwsh".to_owned(),
            shell_fallback: "pwsh".to_owned(),
            working_directory: None,
            command_status: None,
            unread: false,
            size: TerminalSize { rows: 8, cols: 20 },
            next_update_id: 1,
            pending_updates: BTreeMap::new(),
            synced_images: HashMap::new(),
        },
    );
    ws.tabs.push(ServerTab {
        id: tab_id,
        focused_pane: pane_id,
        maximized_pane: None,
        tree: PaneNodeDto::Leaf {
            pane_id,
            session_id: sid,
        },
        panes: vec![ServerPane {
            id: pane_id,
            session_id: sid,
        }],
    });
    ws.active_tab = Some(tab_id);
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
            width: 1,
            height: 1,
            rgba,
            ..
        } if *session_id == sid && rgba == &[1, 2, 3, 4]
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
        let msgs = ws.resize_panes(
            vec![PaneResizeDto {
                session_id: sid,
                rows: 8,
                cols,
            }],
            now,
        );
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
fn split_command_inherits_validated_osc7_respects_shell_directory_and_rejects_untrusted_uris() {
    let temp = tempfile::tempdir().expect("tempdir");
    let valid_dir = temp.path().join("split_target");
    let configured_dir = temp.path().join("configured_dir");
    std::fs::create_dir_all(&valid_dir).expect("create valid dir");
    std::fs::create_dir_all(&configured_dir).expect("create configured dir");

    let valid_uri = format!(
        "file://localhost/{}",
        valid_dir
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
    // while NewTab (default_shell_command) uses the default launch directory (~).
    let default_dir = harbor_config::default_launch_directory().unwrap();
    let (split_cmd, pinned) = ws.resolve_split_command(sid);
    assert_eq!(split_cmd.directory.as_deref(), Some(valid_dir.as_path()));
    assert!(pinned.is_some());
    assert_eq!(
        ws.default_shell_command().directory.as_deref(),
        Some(default_dir.as_path())
    );

    // When [shell].directory is configured, SplitPane prefers [shell].directory over OSC 7.
    ws.settings.shell.directory = Some(configured_dir.clone());
    let (override_cmd, override_pinned) = ws.resolve_split_command(sid);
    assert_eq!(
        override_cmd.directory.as_deref(),
        Some(configured_dir.as_path())
    );
    assert!(override_pinned.is_none());
    ws.settings.shell.directory = None;

    // Untrusted, remote, UNC, traversal, backslash, and missing paths must be rejected safely.
    for bad_uri in [
        "file://remote-host/C:/Windows",
        "file://127.0.0.1/C:/Windows",
        "file:////remote-host/share",
        "file:///C:/../Windows",
        "file:///C:/%5C%5Cremote/share",
        "file:///C:/harbor-nonexistent-osc7-dir-99999",
    ] {
        let session = ws.sessions.get_mut(&sid).unwrap();
        session.working_directory = None;
        session.terminal.put_str(&format!("\x1b]7;{bad_uri}\x07"));
        for event in session.terminal.drain_output_events() {
            if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                session.working_directory = Some(meta);
            }
        }
        let (fallback_cmd, fallback_pinned) = ws.resolve_split_command(sid);
        assert_eq!(
            fallback_cmd.directory.as_deref(),
            Some(default_dir.as_path()),
            "uri must not inherit: {bad_uri}"
        );
        assert!(fallback_pinned.is_none(), "uri must not pin: {bad_uri}");
    }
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
        session.command_status = session
            .terminal
            .latest_command_status()
            .map(CommandStatusDto::from);
    }

    // Detach/reattach snapshot preserves latest CommandStatusDto.
    let ServerMessage::WorkspaceSnapshot { topology, .. } = ws.build_workspace_snapshot(now) else {
        panic!("expected WorkspaceSnapshot");
    };
    assert_eq!(
        topology.tabs[0].command_status,
        Some(CommandStatusDto::Finished(Some(2)))
    );

    // Prompt navigation + CopyCommandOutput target navigated command.
    assert!(ws.previous_prompt(sid, now).is_some());
    assert!(ws.previous_prompt(sid, now).is_some());
    let (update, effects) = ws.copy_command_output(sid, now);
    assert!(update.is_some());
    assert_eq!(
        effects,
        vec![HostEffectDto::SetClipboard("first-out".to_owned())]
    );

    // Stale / unknown session IDs are rejected cleanly without side effects.
    let stale = SessionIdDto(999);
    assert!(ws.previous_prompt(stale, now).is_none());
    assert!(ws.next_prompt(stale, now).is_none());
    let (stale_update, stale_effects) = ws.copy_command_output(stale, now);
    assert!(stale_update.is_none());
    assert!(stale_effects.is_empty());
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
            },
            project: None,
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
            },
            project: None,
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
            },
            project: None,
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
            },
            project: Some(harbor_config::ProjectRecipe {
                environment: harbor_config::ProjectEnvironment::LocalPwsh,
                directory: project_dir.to_string_lossy().into_owned(),
                agent: None,
            }),
        },
    );

    // 1. Explicit directory wins over configured profile dir and OSC 7.
    let (cmd, pinned) = ws
        .resolve_profile_launch("configured", Some(sid), Some(&explicit_dir))
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(explicit_dir.as_path()));
    assert!(pinned.is_none());

    // 2. Configured profile directory wins over OSC 7.
    let (cmd, pinned) = ws
        .resolve_profile_launch("configured", Some(sid), None)
        .unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(configured_dir.as_path()));
    assert!(pinned.is_none());

    // 3. Invalid configured directory fails visibly without falling back to OSC 7 or cwd.
    assert!(
        ws.resolve_profile_launch("invalid_dir", Some(sid), None)
            .is_err()
    );

    // 4. Plain profile inherits validated local OSC 7 directory and isolates [shell] env.
    let (cmd, pinned) = ws.resolve_profile_launch("plain", Some(sid), None).unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(osc7_dir.as_path()));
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
    let (cmd, pinned) = ws.resolve_profile_launch("plain", Some(sid), None).unwrap();
    assert_eq!(
        cmd.directory,
        Some(harbor_config::default_launch_directory().unwrap())
    );
    assert!(pinned.is_none());

    // 6. Project preset uses its saved project directory (never OSC 7 or explicit dir).
    let (cmd, _) = ws.resolve_profile_launch("proj", Some(sid), None).unwrap();
    assert_eq!(cmd.directory.as_deref(), Some(project_dir.as_path()));
    assert!(
        ws.resolve_profile_launch("proj", Some(sid), Some(&explicit_dir))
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
        },
        project: None,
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
