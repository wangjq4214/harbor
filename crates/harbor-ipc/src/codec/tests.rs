use std::time::Instant;

use harbor_config::{
    AccessibilityOverride, AppearanceMode, AppearanceSettings, Color, Palette, RawKeybinding,
    RawKeybindings,
};
use harbor_terminal::Terminal;
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};
use harbor_terminal::input::{
    TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
    TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

use super::*;
use crate::protocol::*;

#[test]
fn hello_messages_round_trip() {
    let client_hello = ClientHello {
        protocol_version: crate::PROTOCOL_VERSION,
        client_pid: 4242,
        mode: ConnectMode::Attach,
    };
    let mut buf = Vec::new();
    write_message(&mut buf, &client_hello).unwrap();
    let decoded: ClientHello = read_message(&mut &buf[..]).unwrap();
    assert_eq!(decoded, client_hello);

    for outcome in [
        HandshakeOutcome::Accepted,
        HandshakeOutcome::VersionMismatch { server_version: 99 },
        HandshakeOutcome::FocusedExisting,
        HandshakeOutcome::AlreadyAttached,
        HandshakeOutcome::Status(ServerStatusDto {
            server_pid: 1234,
            tab_count: 3,
            attached: true,
            portable: true,
        }),
        HandshakeOutcome::Quitting,
    ] {
        let server_hello = ServerHello {
            protocol_version: crate::PROTOCOL_VERSION,
            server_pid: 1234,
            outcome,
        };
        let mut sbuf = Vec::new();
        write_message(&mut sbuf, &server_hello).unwrap();
        let decoded: ServerHello = read_message(&mut &sbuf[..]).unwrap();
        assert_eq!(decoded, server_hello);
    }
}

#[test]
fn rejects_oversized_frame_header_without_allocating() {
    let bad_len = (MAX_FRAME_BYTES as u32) + 1;
    let bytes = bad_len.to_le_bytes();
    let err = read_frame(&mut &bytes[..]).unwrap_err();
    assert!(matches!(err, IpcError::FrameTooLarge { .. }));
}

#[test]
fn full_projection_moves_suffixes_and_delta_detaches_only_the_changed_row() {
    let mut term = Terminal::new_headless(2, 8);
    term.put_str("e\u{301}\r\n界");
    let now = Instant::now();
    let update = term.read_update(now);
    let dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    let ProjectionCellsDto::Full(cells) = &dto.cells else {
        panic!("expected full grid");
    };
    assert_eq!(cells[0].suffix, "\u{301}");
    let suffix = cells[0].suffix.as_ptr();
    let (full, _) = dto.into_projection(None, now).unwrap();
    assert_eq!(full.snapshot.cells, update.snapshot.cells);
    assert_eq!(full.snapshot.row(0)[0].suffix().as_ptr(), suffix);
    assert!(term.acknowledge_update(&update));

    term.put_str("!");
    let delta = term.read_update(now);
    let dto = TerminalProjectionDto::from_projection(delta.projection(), false, now);
    let (next, _) = dto.into_projection(Some(&full.snapshot), now).unwrap();
    assert_eq!(next.snapshot.cells, delta.snapshot.cells);
    assert_eq!(full.snapshot.cells, update.snapshot.cells);
    assert!(std::ptr::eq(full.snapshot.row(0), next.snapshot.row(0)));
    assert!(!std::ptr::eq(full.snapshot.row(1), next.snapshot.row(1)));
}

#[test]
fn terminal_projection_full_and_delta_round_trip() {
    let mut term = Terminal::new_headless(4, 10);
    term.put_str("hello");
    let now = Instant::now();
    let full_update = term.read_update(now);
    let full_dto = TerminalProjectionDto::from_projection(full_update.projection(), true, now);
    assert!(matches!(full_dto.cells, ProjectionCellsDto::Full(_)));

    let mut wire = Vec::new();
    let server_full = ServerMessage::TerminalUpdate {
        session_id: SessionIdDto(1),
        update_id: 1,
        projection: full_dto,
    };
    write_message(&mut wire, &server_full).unwrap();
    let ServerMessage::TerminalUpdate { projection, .. } = read_message(&mut &wire[..]).unwrap()
    else {
        panic!("expected TerminalUpdate");
    };
    let (client_full, blink) = projection.into_projection(None, now).unwrap();
    assert!(blink);
    assert_eq!(client_full.snapshot.cell_char(0, 0), 'h');
    assert_eq!(client_full.snapshot.cell_char(0, 4), 'o');
    assert!(term.acknowledge_update(&full_update));

    // Mutate only a partial range and verify Delta preserves unchanged cells and updates dirty ones.
    term.put_str("!");
    let delta_update = term.read_update(now);
    let delta_dto = TerminalProjectionDto::from_projection(delta_update.projection(), false, now);
    assert!(matches!(delta_dto.cells, ProjectionCellsDto::Delta(_)));
    let (client_delta, blink2) = delta_dto
        .into_projection(Some(&client_full.snapshot), now)
        .unwrap();
    assert!(!blink2);
    assert_eq!(client_delta.snapshot.cell_char(0, 0), 'h');
    assert_eq!(client_delta.snapshot.cell_char(0, 5), '!');
}

#[test]
fn client_and_server_messages_round_trip_all_variants() {
    let mut entries = std::collections::BTreeMap::new();
    entries.insert(
        "app.new-tab".to_owned(),
        vec![RawKeybinding {
            modifiers: vec!["ctrl".to_owned(), "shift".to_owned()],
            key: "t".to_owned(),
        }],
    );
    let mut profiles = std::collections::BTreeMap::new();
    profiles.insert(
        harbor_config::ProfileId::new("dev").unwrap(),
        harbor_config::SessionProfile {
            name: "Dev".to_owned(),
            launch: harbor_config::ShellSettings {
                program: Some("pwsh".to_owned()),
                args: vec!["-NoLogo".to_owned()],
                environment: std::collections::BTreeMap::from([(
                    "FOO".to_owned(),
                    "bar".to_owned(),
                )]),
                directory: Some(std::path::PathBuf::from(r"D:\Code\harbor")),
                integration: false,
                exit_behavior: harbor_config::ExitBehavior::HoldOnError,
            },
            project: Some(harbor_config::ProjectRecipe {
                environment: harbor_config::ProjectEnvironment::LocalPwsh,
                directory: r"D:\Code\harbor".to_owned(),
                agent: Some(harbor_config::AgentInvocation {
                    program: "codex".to_owned(),
                    args: vec!["--resume".to_owned()],
                }),
            }),
            integration: Some(true),
            exit_behavior: Some(harbor_config::ExitBehavior::Hold),
        },
    );
    let config = ConfigUpdateDto {
        font: harbor_config::FontSettings {
            family: Some("Cascadia Mono".to_owned()),
            size: 16.0,
            fallback: vec!["Symbols Nerd Font".to_owned(), "Microsoft YaHei".to_owned()],
            ui: harbor_config::UiFontSettings {
                family: Some("Segoe UI Variable Text".to_owned()),
                size: 15.0,
                fallback: vec!["Symbols Nerd Font".to_owned()],
            },
        },
        palette: Palette::default(),
        cursor: harbor_config::CursorSettings {
            shape: harbor_config::CursorShape::Bar,
            blink: false,
            unfocused: harbor_config::UnfocusedCursorStyle::Hollow,
        },
        gpu: harbor_config::GpuSettings {
            preference: harbor_config::GpuPreference::HighPerformance,
        },
        appearance: AppearanceSettings {
            mode: AppearanceMode::Light,
            reduced_transparency: AccessibilityOverride::Enabled,
            reduced_motion: AccessibilityOverride::Disabled,
        },
        raw_keybindings: RawKeybindings {
            entries,
            valid: true,
        },
        profiles,
        paste_image_path: true,
        editor: Some(harbor_config::EditorSettings {
            program: r"C:\Tools\Code.exe".to_owned(),
            args: vec!["--reuse-window".to_owned(), "{path}".to_owned()],
        }),
        diagnostics: vec![
            harbor_config::Diagnostic {
                level: harbor_config::DiagnosticLevel::Warning,
                message: "minor notice".to_owned(),
            },
            harbor_config::Diagnostic {
                level: harbor_config::DiagnosticLevel::Error,
                message: "fatal notice".to_owned(),
            },
        ],
    };
    let topology = WorkspaceTopologyDto {
        groups: vec![TabGroupDto {
            id: GroupIdDto(10),
            name: "Repo".to_owned(),
            default_directory: Some("~/projects/repo".to_owned()),
            color_tag: Some(TabColorTagDto::Green),
            collapsed: false,
            persistent: true,
        }],
        rail_order: vec![RailItemDto::Group(GroupIdDto(10))],
        tabs: vec![TabSummaryDto {
            id: TabIdDto(1),
            group_id: Some(GroupIdDto(10)),
            title: "pwsh".to_owned(),
            custom_title: Some("API Server".to_owned()),
            color_tag: Some(TabColorTagDto::Blue),
            pinned: true,
            focused_pane: PaneIdDto(1),
            maximized_pane: None,
            unread: true,
            command_status: Some(CommandStatus::Finished(Some(0))),
            command_duration_ms: Some(1_250),
            progress: ProgressState::Paused(Some(60)),
            program_status: Some(ProgramStatusKind::Error),
            pending_command_status: Some(CommandStatus::Finished(Some(0))),
            pending_program_status: Some(ProgramStatusKind::Error),
            needs_attention: true,
            broadcast_input: true,
            tree: PaneNodeDto::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(PaneNodeDto::Leaf {
                    pane_id: PaneIdDto(1),
                    session_id: SessionIdDto(1),
                    is_remote_ssh: false,
                    exit_state: None,
                }),
                second: Box::new(PaneNodeDto::Leaf {
                    pane_id: PaneIdDto(2),
                    session_id: SessionIdDto(2),
                    is_remote_ssh: true,
                    exit_state: Some(PaneExitStateDto { exit_code: Some(1) }),
                }),
            },
        }],
        active_tab: Some(TabIdDto(1)),
        scratchpad: None,
    };

    let client_msgs = vec![
        ClientMessage::Detach,
        ClientMessage::QuitServer,
        ClientMessage::TerminalInput {
            session_id: SessionIdDto(1),
            event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Character('a'),
                TerminalModifiers {
                    ctrl: true,
                    ..Default::default()
                },
            )),
        },
        ClientMessage::TerminalInput {
            session_id: SessionIdDto(1),
            event: TerminalEvent::Pointer(TerminalPointerEvent::new(
                (12.5, 34.0),
                TerminalPointerPhase::WheelLine { dx: 0.0, dy: -3.0 },
                TerminalPointerButton::Left,
                7,
            )),
        },
        ClientMessage::TerminalInput {
            session_id: SessionIdDto(1),
            event: TerminalEvent::Focus(TerminalFocusEvent::Gained),
        },
        ClientMessage::PasteText {
            session_id: SessionIdDto(2),
            text: "echo hi\r\n".to_owned(),
        },
        ClientMessage::ResizePanes(vec![PaneResizeDto {
            session_id: SessionIdDto(1),
            rows: 30,
            cols: 120,
        }]),
        ClientMessage::AcknowledgeUpdate {
            session_id: SessionIdDto(1),
            update_id: 42,
        },
        ClientMessage::RequestFullSync {
            session_id: SessionIdDto(1),
        },
        ClientMessage::TabAction(TabActionDto::Numeric(2)),
        ClientMessage::TabAction(TabActionDto::NewInGroup(GroupIdDto(10))),
        ClientMessage::PaneAction(PaneActionDto::SplitHorizontal),
        ClientMessage::PaneAction(PaneActionDto::FocusDirection(PaneDirectionDto::Left)),
        ClientMessage::PaneAction(PaneActionDto::FocusDirection(PaneDirectionDto::Right)),
        ClientMessage::PaneAction(PaneActionDto::FocusDirection(PaneDirectionDto::Up)),
        ClientMessage::PaneAction(PaneActionDto::FocusDirection(PaneDirectionDto::Down)),
        ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Left,
            viewport_size: Some(LogicalSizeDto {
                width: 1920.0,
                height: 1080.0,
            }),
        }),
        ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Right,
            viewport_size: Some(LogicalSizeDto {
                width: 2560.0,
                height: 1440.0,
            }),
        }),
        ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Up,
            viewport_size: None,
        }),
        ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Down,
            viewport_size: None,
        }),
        ClientMessage::PaneAction(PaneActionDto::SetSplitRatio {
            path: vec![SplitBranchDto::First, SplitBranchDto::Second],
            ratio: 0.35,
        }),
        ClientMessage::PaneAction(PaneActionDto::ToggleBroadcastInput),
        ClientMessage::PaneAction(PaneActionDto::Focus(PaneIdDto(1))),
        ClientMessage::LaunchProfile {
            profile_id: "dev".to_owned(),
            in_new_tab: true,
            source_session: Some(SessionIdDto(1)),
            target_group: Some(GroupIdDto(10)),
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::CopySelection,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::Scroll(ScrollActionDto::PageUp),
        },
        ClientMessage::SearchQuery {
            session_id: SessionIdDto(1),
            query: Some("needle".to_owned()),
            options: SearchOptionsDto {
                case_sensitive: false,
                regex: true,
            },
            scope: SearchScopeDto::AllTabs,
            step: Some(SearchStepDto::Next),
        },
        ClientMessage::ReloadConfiguration,
        ClientMessage::SetBackdropAvailable(true),
        ClientMessage::Ping { seq: 11 },
        ClientMessage::RequestImageData {
            session_id: SessionIdDto(1),
            image_id: 7,
            image_revision: 3,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::PreviousPrompt,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::NextPrompt,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::CopyCommandOutput,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::OpenOutputInEditor,
        },
        ClientMessage::CaptureQuickSave {
            session_id: SessionIdDto(2),
        },
        ClientMessage::RefreshQuickSaveBaseline,
        ClientMessage::CommitQuickSave {
            generation: 7,
            profile: harbor_config::SessionProfile {
                name: "Quick".to_owned(),
                launch: harbor_config::ShellSettings::default(),
                project: None,
                integration: Some(false),
                exit_behavior: None,
            },
        },
        ClientMessage::CancelQuickSave,
        ClientMessage::GroupAction(GroupActionDto::Create {
            name: "Work".to_owned(),
            default_directory: Some("~/work".to_owned()),
            persistent: true,
        }),
        ClientMessage::GroupAction(GroupActionDto::Update {
            group_id: GroupIdDto(10),
            name: "Renamed".to_owned(),
            default_directory: None,
        }),
        ClientMessage::GroupAction(GroupActionDto::SetCollapsed {
            group_id: GroupIdDto(10),
            collapsed: true,
        }),
        ClientMessage::GroupAction(GroupActionDto::SetPersistent {
            group_id: GroupIdDto(10),
            persistent: false,
        }),
        ClientMessage::GroupAction(GroupActionDto::Delete {
            group_id: GroupIdDto(10),
        }),
        ClientMessage::GroupAction(GroupActionDto::MoveTab {
            tab_id: TabIdDto(1),
            group_id: Some(GroupIdDto(10)),
            index: Some(0),
        }),
        ClientMessage::GroupAction(GroupActionDto::MoveTab {
            tab_id: TabIdDto(1),
            group_id: None,
            index: None,
        }),
        ClientMessage::GroupAction(GroupActionDto::MoveGroup {
            group_id: GroupIdDto(2),
            index: 0,
        }),
        ClientMessage::GroupAction(GroupActionDto::CreateFromTabs {
            dragged_tab: TabIdDto(1),
            target_tab: TabIdDto(2),
        }),
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::ClearScrollback,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(1),
            action: SessionActionDto::ResetTerminal,
        },
        ClientMessage::SetWindowFocused(true),
        ClientMessage::SetWindowFocused(false),
        ClientMessage::NextAttentionPane,
    ];

    for msg in client_msgs {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).unwrap();
        let decoded: ClientMessage = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, msg);
    }

    let mut cell = harbor_terminal::snapshot::Cell::default();
    cell.set(
        'X',
        Color::Rgb(1, 2, 3),
        Color::Indexed(42),
        harbor_terminal::snapshot::CellAttrs::default(),
        true,
    );
    let mut term = Terminal::new_headless(2, 4);
    term.put_str("AB");
    let now = Instant::now();
    let proj_dto =
        TerminalProjectionDto::from_projection(term.read_update(now).projection(), true, now);

    let server_msgs = vec![
        ServerMessage::WorkspaceSnapshot {
            topology: topology.clone(),
            sessions: vec![SessionSnapshotDto {
                session_id: SessionIdDto(1),
                update_id: 1,
                projection: proj_dto.clone(),
            }],
            config: config.clone(),
        },
        ServerMessage::WorkspaceTopologyChanged(topology),
        ServerMessage::TerminalUpdate {
            session_id: SessionIdDto(1),
            update_id: 2,
            projection: proj_dto,
        },
        ServerMessage::HostEffect(HostEffectDto::SetClipboard("abc".to_owned())),
        ServerMessage::HostEffect(HostEffectDto::OpenHyperlink(
            "https://example.com".to_owned(),
        )),
        ServerMessage::HostEffect(HostEffectDto::SetWindowTitle("Harbor".to_owned())),
        ServerMessage::HostEffect(HostEffectDto::Notice {
            is_error: true,
            message: "failed".to_owned(),
        }),
        ServerMessage::HostEffect(HostEffectDto::TerminalNotification {
            title: Some("Agent".to_owned()),
            body: "Needs input".to_owned(),
        }),
        ServerMessage::HostEffect(HostEffectDto::TerminalNotification {
            title: None,
            body: "Build complete".to_owned(),
        }),
        ServerMessage::FocusWindow,
        ServerMessage::LastTabClosed,
        ServerMessage::ServerQuitting,
        ServerMessage::ConfigReloaded(config),
        ServerMessage::SearchMatches {
            session_id: SessionIdDto(1),
            status: SearchStatusDto::Partial,
            active_session_id: Some(SessionIdDto(2)),
            active_index: Some(0),
            total: 1,
            session_spans: vec![SessionSearchSpansDto {
                session_id: SessionIdDto(2),
                spans: vec![(10, 2, 8)],
            }],
        },
        ServerMessage::Pong { seq: 11 },
        ServerMessage::TerminalImageData {
            session_id: SessionIdDto(1),
            image_id: 7,
            image_revision: 3,
            image: RgbaImagePayload {
                width: 2,
                height: 1,
                rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
            },
        },
        ServerMessage::TerminalImageEvict {
            session_id: SessionIdDto(1),
            image_ids: vec![7, 8],
        },
        ServerMessage::QuickSaveCaptured {
            result: Ok(QuickSaveDraftDto {
                session_id: SessionIdDto(1),
                launch: harbor_config::ShellSettings {
                    program: Some("pwsh".to_owned()),
                    args: Vec::new(),
                    environment: std::collections::BTreeMap::new(),
                    directory: None,
                    integration: true,
                    exit_behavior: harbor_config::ExitBehavior::Close,
                },
                project: None,
            }),
        },
        ServerMessage::QuickSaveCaptured {
            result: Err("No current session".to_owned()),
        },
        ServerMessage::QuickSaveFinished {
            generation: 7,
            result: Ok(()),
        },
        ServerMessage::QuickSaveFinished {
            generation: 8,
            result: Err("conflict".to_owned()),
        },
    ];

    for msg in server_msgs {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).unwrap();
        let decoded: ServerMessage = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, msg);
    }

    let mut modes_dto = TerminalProjectionDto::from_projection(
        Terminal::new_headless(2, 4)
            .read_update(Instant::now())
            .projection(),
        true,
        Instant::now(),
    );
    modes_dto.input_modes.kitty_keyboard_flags = 31;
    modes_dto.input_modes.modify_other_keys = 2;
    modes_dto.input_modes.win32_input_mode = true;
    let msg = ServerMessage::TerminalUpdate {
        session_id: SessionIdDto(7),
        update_id: 9,
        projection: modes_dto,
    };
    let mut buf = Vec::new();
    write_message(&mut buf, &msg).unwrap();
    let decoded: ServerMessage = read_message(&mut &buf[..]).unwrap();
    assert_eq!(decoded, msg);
}

#[test]
fn protocol_v5_round_trips_rich_keyboard_kitty_image_sync_and_shell_workflows() {
    use harbor_terminal::input::{TerminalKeyLocation, TerminalKeyMetadata};

    assert_eq!(crate::PROTOCOL_VERSION, 36);

    for progress in [
        ProgressState::Hidden,
        ProgressState::Normal(None),
        ProgressState::Normal(Some(45)),
        ProgressState::Error(Some(80)),
        ProgressState::Indeterminate,
        ProgressState::Paused(Some(60)),
    ] {
        let mut buf = Vec::new();
        write_message(&mut buf, &progress).unwrap();
        let decoded: ProgressState = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, progress);
    }

    for status in [
        ProgramStatusKind::Running,
        ProgramStatusKind::WaitingInput,
        ProgramStatusKind::Idle,
        ProgramStatusKind::Error,
    ] {
        let mut buf = Vec::new();
        write_message(&mut buf, &status).unwrap();
        let decoded: ProgramStatusKind = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, status);
    }

    for status in [
        CommandStatus::Running,
        CommandStatus::Finished(None),
        CommandStatus::Finished(Some(0)),
        CommandStatus::Finished(Some(2)),
    ] {
        let mut buf = Vec::new();
        write_message(&mut buf, &status).unwrap();
        let decoded: CommandStatus = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, status);
    }

    let all_new_keys = [
        TerminalKey::CapsLock,
        TerminalKey::NumLock,
        TerminalKey::ScrollLock,
        TerminalKey::PrintScreen,
        TerminalKey::Pause,
        TerminalKey::Menu,
        TerminalKey::ShiftLeft,
        TerminalKey::ShiftRight,
        TerminalKey::ControlLeft,
        TerminalKey::ControlRight,
        TerminalKey::AltLeft,
        TerminalKey::AltRight,
        TerminalKey::SuperLeft,
        TerminalKey::SuperRight,
    ];

    let rich_modifiers = TerminalModifiers {
        shift: true,
        ctrl: false,
        alt: true,
        meta: true,
        caps_lock: true,
        num_lock: true,
    };

    let rich_metadata = TerminalKeyMetadata {
        repeat: true,
        location: TerminalKeyLocation::Numpad,
        unshifted_key: Some('1'),
        shifted_key: Some('!'),
        base_layout_key: Some('1'),
        text: Some("!".to_owned()),
    };

    for (idx, key) in all_new_keys.into_iter().enumerate() {
        let loc = match idx % 4 {
            0 => TerminalKeyLocation::Standard,
            1 => TerminalKeyLocation::Left,
            2 => TerminalKeyLocation::Right,
            _ => TerminalKeyLocation::Numpad,
        };
        let event = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
            key,
            modifiers: rich_modifiers,
            metadata: TerminalKeyMetadata {
                location: loc,
                ..rich_metadata.clone()
            },
        });
        let msg = ClientMessage::TerminalInput {
            session_id: SessionIdDto(3),
            event,
        };
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).unwrap();
        let decoded: ClientMessage = read_message(&mut &buf[..]).unwrap();
        assert_eq!(decoded, msg);
    }

    let key_up = ClientMessage::TerminalInput {
        session_id: SessionIdDto(4),
        event: TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
            key: TerminalKey::Character('с'),
            modifiers: TerminalModifiers {
                caps_lock: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                repeat: false,
                location: TerminalKeyLocation::Standard,
                unshifted_key: None,
                shifted_key: None,
                base_layout_key: Some('c'),
                text: None,
            },
        }),
    };
    let mut buf = Vec::new();
    write_message(&mut buf, &key_up).unwrap();
    let decoded: ClientMessage = read_message(&mut &buf[..]).unwrap();
    assert_eq!(decoded, key_up);

    // Verify TerminalProjectionDto carries lightweight placement descriptors without pixels.
    let mut term = Terminal::new_headless(6, 12);
    let now = Instant::now();
    term.put_bytes(b"\x1b_Ga=T,i=5,f=32,s=1,v=1,p=2,c=3,r=2,z=-4;AQIDBA==\x1b\\");
    let update = term.read_update(now);
    let dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    assert_eq!(dto.image_placements.len(), 1);
    assert_eq!(dto.image_placements[0].image_id, 5);
    assert_eq!(
        dto.image_placements[0].z_band,
        harbor_terminal::graphics::PlacementZBand::BelowText
    );

    let msg = ServerMessage::TerminalUpdate {
        session_id: SessionIdDto(1),
        update_id: 1,
        projection: dto,
    };
    let mut pbuf = Vec::new();
    write_message(&mut pbuf, &msg).unwrap();
    let ServerMessage::TerminalUpdate { projection, .. } =
        read_message::<_, ServerMessage>(&mut &pbuf[..]).unwrap()
    else {
        panic!("expected TerminalUpdate");
    };
    let (roundtripped, _) = projection.into_projection(None, now).unwrap();
    assert_eq!(roundtripped.image_placements, update.image_placements);
    assert_eq!(
        roundtripped.image_inventory_revision,
        update.image_inventory_revision
    );

    // Verify scrollbar_marks round-trip and >256 decode bound rejection.
    use harbor_terminal::snapshot::{CommandMarkKind, ScrollbarCommandMark};
    let mut marked_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    marked_dto.scrollbar_marks = vec![
        ScrollbarCommandMark {
            generation: 0,
            kind: CommandMarkKind::Pass,
        },
        ScrollbarCommandMark {
            generation: 2,
            kind: CommandMarkKind::Fail,
        },
    ];
    let mut mbuf = Vec::new();
    write_message(&mut mbuf, &marked_dto).unwrap();
    let decoded_dto: TerminalProjectionDto = read_message(&mut &mbuf[..]).unwrap();
    let (marked_proj, _) = decoded_dto.into_projection(None, now).unwrap();
    assert_eq!(marked_proj.scrollbar_marks.len(), 2);
    assert_eq!(marked_proj.scrollbar_marks[0].kind, CommandMarkKind::Pass);
    assert_eq!(marked_proj.scrollbar_marks[1].kind, CommandMarkKind::Fail);

    let mut oversized_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    oversized_dto.scrollbar_marks = (0..257)
        .map(|g| ScrollbarCommandMark {
            generation: g,
            kind: CommandMarkKind::Fail,
        })
        .collect();
    let mut obuf = Vec::new();
    write_message(&mut obuf, &oversized_dto).unwrap();
    let decoded_oversized: TerminalProjectionDto = read_message(&mut &obuf[..]).unwrap();
    assert!(decoded_oversized.into_projection(None, now).is_err());

    // Verify sticky_prompt round-trip (None, 1 row, 2 rows) and malformed rejection.
    use crate::protocol::{CellDto, StickyPromptHeaderDto};
    use harbor_terminal::snapshot::Cell;
    let base_cell = CellDto::from_cell(&Cell::default());
    let mut sticky_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    let cols = sticky_dto.cols;
    let mut row_a = vec![base_cell.clone(); cols];
    row_a[0].ch = '$';
    let mut row_b = vec![base_cell.clone(); cols];
    row_b[0].ch = '>';
    sticky_dto.sticky_prompt = Some(StickyPromptHeaderDto {
        command_id: 7,
        start_generation: 1,
        cols,
        rows: vec![row_a.clone(), row_b.clone()],
        duration_ms: Some(42),
        duration_status: Some(harbor_terminal::snapshot::CommandDurationStatus::Pass),
    });
    sticky_dto.command_durations = vec![harbor_terminal::snapshot::VisibleCommandDuration {
        row: 0,
        duration_ms: 42,
        status: harbor_terminal::snapshot::CommandDurationStatus::Pass,
    }];
    let mut sbuf = Vec::new();
    write_message(&mut sbuf, &sticky_dto).unwrap();
    let decoded_sticky: TerminalProjectionDto = read_message(&mut &sbuf[..]).unwrap();
    let (sticky_proj, _) = decoded_sticky.into_projection(None, now).unwrap();
    let sticky = sticky_proj.sticky_prompt.as_ref().expect("sticky prompt");
    assert_eq!(sticky.command_id, 7);
    assert_eq!(sticky.row_count(), 2);
    assert_eq!(sticky.rows[0][0].ch, '$');
    assert_eq!(sticky.rows[1][0].ch, '>');
    assert_eq!(sticky.duration_ms, Some(42));
    assert_eq!(
        sticky.duration_status,
        Some(harbor_terminal::snapshot::CommandDurationStatus::Pass)
    );
    assert_eq!(sticky_proj.command_durations.len(), 1);
    assert_eq!(sticky_proj.command_durations[0].row, 0);
    assert_eq!(sticky_proj.command_durations[0].duration_ms, 42);

    // Reject inconsistent sticky header duration_status without duration_ms.
    let mut bad_status_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    bad_status_dto.sticky_prompt = Some(StickyPromptHeaderDto {
        command_id: 7,
        start_generation: 1,
        cols,
        rows: vec![row_a.clone()],
        duration_ms: None,
        duration_status: Some(harbor_terminal::snapshot::CommandDurationStatus::Fail),
    });
    assert!(bad_status_dto.into_projection(None, now).is_err());

    // Reject out-of-range row and >256 visible duration entries.
    let mut bad_row_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    bad_row_dto.command_durations = vec![harbor_terminal::snapshot::VisibleCommandDuration {
        row: bad_row_dto.rows,
        duration_ms: 10,
        status: harbor_terminal::snapshot::CommandDurationStatus::Neutral,
    }];
    assert!(bad_row_dto.into_projection(None, now).is_err());

    let mut too_many_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    too_many_dto.command_durations = (0..257)
        .map(|_| harbor_terminal::snapshot::VisibleCommandDuration {
            row: 0,
            duration_ms: 10,
            status: harbor_terminal::snapshot::CommandDurationStatus::Pass,
        })
        .collect();
    assert!(too_many_dto.into_projection(None, now).is_err());

    for bad_rows in [
        Vec::new(),
        vec![row_a.clone(), row_b.clone(), row_a.clone()],
        vec![vec![base_cell.clone(); cols.saturating_sub(1)]],
    ] {
        let mut bad_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
        bad_dto.sticky_prompt = Some(StickyPromptHeaderDto {
            command_id: 7,
            start_generation: 1,
            cols,
            rows: bad_rows,
            duration_ms: None,
            duration_status: None,
        });
        assert!(bad_dto.into_projection(None, now).is_err());
    }
    let mut bad_cols_dto = TerminalProjectionDto::from_projection(update.projection(), true, now);
    bad_cols_dto.sticky_prompt = Some(StickyPromptHeaderDto {
        command_id: 7,
        start_generation: 1,
        cols: cols + 1,
        rows: vec![row_a],
        duration_ms: None,
        duration_status: None,
    });
    assert!(bad_cols_dto.into_projection(None, now).is_err());

    // 16 MiB TerminalImageData stays safely under MAX_FRAME_BYTES (64 MiB).
    let max_blob = ServerMessage::TerminalImageData {
        session_id: SessionIdDto(1),
        image_id: 5,
        image_revision: 1,
        image: RgbaImagePayload {
            width: 2048,
            height: 2048,
            rgba: vec![7; 2048 * 2048 * 4],
        },
    };
    let mut bbuf = Vec::new();
    write_message(&mut bbuf, &max_blob).unwrap();
    assert!(bbuf.len() < MAX_FRAME_BYTES);
    let decoded_blob: ServerMessage = read_message(&mut &bbuf[..]).unwrap();
    assert_eq!(decoded_blob, max_blob);

    // Reject oversized dimensions during encode/decode.
    let bad_blob = ServerMessage::TerminalImageData {
        session_id: SessionIdDto(1),
        image_id: 5,
        image_revision: 1,
        image: RgbaImagePayload {
            width: 4097,
            height: 1,
            rgba: vec![0; 4097 * 4],
        },
    };
    assert!(write_message(&mut Vec::new(), &bad_blob).is_err());
}

#[test]
fn palette_selection_foreground_roundtrips() {
    for selection_foreground in [None, Some(Rgba::from_rgb8(0x1e, 0x1e, 0x2e))] {
        let palette = Palette {
            selection_foreground,
            ..Palette::default()
        };
        let mut buf = Vec::new();
        palette.encode(&mut buf).unwrap();
        let mut cursor = Cursor::new(&buf);
        let decoded = Palette::decode(&mut cursor).unwrap();
        assert_eq!(decoded, palette);
    }
}

#[test]
fn config_types_and_pane_geometry_preserve_v29_wire_layout() {
    use harbor_config::{Diagnostic, DiagnosticLevel, FontSettings, UiFontSettings};
    use harbor_terminal::render::{RenderTarget, TextMetrics};

    // DiagnosticLevel tags must match the historical (is_error: bool) wire encoding (0=Warning, 1=Error).
    let mut warn_wire = Vec::new();
    DiagnosticLevel::Warning.encode(&mut warn_wire).unwrap();
    assert_eq!(warn_wire, [0]);
    let mut err_wire = Vec::new();
    DiagnosticLevel::Error.encode(&mut err_wire).unwrap();
    assert_eq!(err_wire, [1]);

    let diags = vec![
        Diagnostic {
            level: DiagnosticLevel::Warning,
            message: "warn".to_owned(),
        },
        Diagnostic {
            level: DiagnosticLevel::Error,
            message: "err".to_owned(),
        },
    ];
    let mut diag_buf = Vec::new();
    diags.encode(&mut diag_buf).unwrap();
    let legacy_diags = vec![(false, "warn".to_owned()), (true, "err".to_owned())];
    let mut legacy_diag_buf = Vec::new();
    legacy_diags.encode(&mut legacy_diag_buf).unwrap();
    assert_eq!(diag_buf, legacy_diag_buf);

    let font = FontSettings {
        family: Some("JetBrains Mono".to_owned()),
        size: 15.5,
        fallback: vec!["Symbols Nerd Font".to_owned()],
        ui: UiFontSettings {
            family: Some("Segoe UI".to_owned()),
            size: 14.0,
            fallback: vec!["Microsoft YaHei".to_owned()],
        },
    };
    let mut font_buf = Vec::new();
    font.encode(&mut font_buf).unwrap();
    let mut cursor = Cursor::new(&font_buf);
    assert_eq!(FontSettings::decode(&mut cursor).unwrap(), font);
    assert_eq!(cursor.remaining(), 0);

    let target = RenderTarget::new_with_scale((12.0, 24.0), (800, 600), (1600, 1200), 1.5);
    let metrics = TextMetrics {
        cell_width: 9.0,
        line_height: 18.0,
        ascent: 14.0,
        underline_position: 2.0,
        underline_thickness: 1.5,
        strikethrough_position: 6.0,
        strikethrough_thickness: 1.0,
    };
    let dto = PaneGeometryDto::from_render_geometry(SessionIdDto(7), target, &metrics);
    let (roundtrip_target, roundtrip_metrics): (RenderTarget, TextMetrics) = dto.into();
    assert_eq!(roundtrip_target, target);
    assert_eq!(roundtrip_metrics, metrics);
}

#[test]
fn selection_bounds_round_trips_linear_and_block_modes() {
    use harbor_terminal::snapshot::SelectionBounds;

    for bounds in [
        SelectionBounds::linear(1, 2, 4, 9),
        SelectionBounds::block(3, 5, 8, 12),
    ] {
        let mut buf = Vec::new();
        bounds.encode(&mut buf).unwrap();
        let mut cursor = Cursor::new(&buf);
        let decoded = SelectionBounds::decode(&mut cursor).unwrap();
        assert_eq!(decoded, bounds);
        assert_eq!(cursor.remaining(), 0);
    }
}
