//! Wire round-trip tests for protocol v17–v19 messages (scratchpad, resume, control).

use super::*;
use crate::codec::{read_message, write_message};
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};

#[test]
fn ipc_v18_resume_and_targeted_pane_messages_round_trip() {
    assert_eq!(crate::PROTOCOL_VERSION, 34);
    let targeted = [
        ClientMessage::PaneAction(PaneActionDto::ApplyLayoutPreset {
            preset: PaneLayoutPresetDto::MainStack,
            anchor_pane: Some(PaneIdDto(2)),
        }),
        ClientMessage::PaneAction(PaneActionDto::MaximizePane(PaneIdDto(4))),
        ClientMessage::PaneAction(PaneActionDto::ClosePane(PaneIdDto(5))),
        ClientMessage::PaneAction(PaneActionDto::Restart),
        ClientMessage::PaneAction(PaneActionDto::RestartPane(PaneIdDto(6))),
        ClientMessage::PaneAction(PaneActionDto::SwapPanes {
            source: PaneIdDto(1),
            target: PaneIdDto(2),
        }),
        ClientMessage::PaneAction(PaneActionDto::DockPane {
            source: PaneIdDto(1),
            target: PaneIdDto(2),
            side: PaneDirectionDto::Left,
        }),
        ClientMessage::PaneAction(PaneActionDto::DetachPaneToNewTab {
            pane: PaneIdDto(1),
            group_id: Some(GroupIdDto(3)),
            index: Some(0),
        }),
        ClientMessage::PaneAction(PaneActionDto::MergePaneIntoTab {
            pane: PaneIdDto(1),
            target_tab: TabIdDto(2),
        }),
        ClientMessage::DropPaths {
            pane_id: PaneIdDto(3),
            paths: vec![r"C:\tmp\a b.txt".into(), r"C:\tmp\it's.txt".into()],
        },
        ClientMessage::PasteImagePath {
            session_id: SessionIdDto(8),
            path: r"C:\tmp\harbor-clip-1.png".into(),
        },
    ];
    for msg in targeted {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode targeted pane");
        let decoded: ClientMessage =
            read_message(&mut buf.as_slice()).expect("decode targeted pane");
        assert_eq!(decoded, msg);
    }
    let client_msgs = [
        ClientMessage::RequestPendingResumes,
        ClientMessage::ResumeRecord { record_id: 7 },
        ClientMessage::ResumeAllRecords,
        ClientMessage::DiscardResumeRecord { record_id: 9 },
        ClientMessage::DiscardAllResumeRecords,
    ];
    for msg in client_msgs {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode client");
        let decoded: ClientMessage = read_message(&mut buf.as_slice()).expect("decode client");
        assert_eq!(decoded, msg);
    }

    let update_client_msgs = [
        ClientMessage::CheckForUpdates,
        ClientMessage::SwitchUpdateChannel {
            channel: UpdateChannelDto::Nightly,
        },
        ClientMessage::SwitchUpdateChannel {
            channel: UpdateChannelDto::Stable,
        },
        ClientMessage::RequestInstallUpdate,
        ClientMessage::RespondUpdateConfirmation {
            generation: 12,
            confirmed: true,
        },
    ];
    for msg in update_client_msgs {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode update client");
        let decoded: ClientMessage =
            read_message(&mut buf.as_slice()).expect("decode update client");
        assert_eq!(decoded, msg);
    }

    let summary = UpdateSummaryDto {
        current_display_version: "0.2.3-nightly.5+1234567".into(),
        current_channel: Some(UpdateChannelDto::Nightly),
        target_display_version: "0.2.2+abcdef0".into(),
        target_version: "0.2.2".into(),
        target_channel: UpdateChannelDto::Stable,
        is_channel_switch: true,
        is_msi_downgrade: true,
    };
    let update_server_msgs = [
        ServerMessage::HostEffect(HostEffectDto::UpdateNotice {
            is_error: false,
            message: "Update available".into(),
        }),
        ServerMessage::UpdateStatusChanged {
            available: Some(summary.clone()),
            busy: false,
        },
        ServerMessage::UpdateConfirmationRequested(UpdateConfirmationDto {
            generation: 12,
            summary,
            package_kind: UpdatePackageKindDto::MsiPerUser,
            package_name: "harbor-0.2.2-windows-x64.msi".into(),
            package_size: 123456,
            expected_sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                .into(),
            active_session_count: 2,
            restore_session_enabled: false,
            config_pinned_channel: Some(UpdateChannelDto::Nightly),
        }),
    ];
    for msg in update_server_msgs {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode update server");
        let decoded: ServerMessage =
            read_message(&mut buf.as_slice()).expect("decode update server");
        assert_eq!(decoded, msg);
    }

    let server_msg = ServerMessage::PendingResumes {
        records: vec![PendingResumeRecordDto {
            id: 42,
            escaped_command: "pi --session abc".into(),
            program: "pi".into(),
            arg_count: 3,
            cwd: Some(r"C:\work\harbor".into()),
            report_time: 1_795_543_200,
            suspected_credentials: true,
            warning: Some("Suspected credential arguments detected".into()),
        }],
        open_overlay: true,
    };
    let mut buf = Vec::new();
    write_message(&mut buf, &server_msg).expect("encode server");
    let decoded: ServerMessage = read_message(&mut buf.as_slice()).expect("decode server");
    assert_eq!(decoded, server_msg);

    let editor_effect = ServerMessage::HostEffect(HostEffectDto::OpenInExternalEditor {
        text: "line 1\nline 2".to_owned(),
    });
    let mut buf = Vec::new();
    write_message(&mut buf, &editor_effect).expect("encode editor effect");
    let decoded: ServerMessage = read_message(&mut buf.as_slice()).expect("decode editor effect");
    assert_eq!(decoded, editor_effect);

    for failed_nav in [
        ClientMessage::SessionAction {
            session_id: SessionIdDto(5),
            action: SessionActionDto::PreviousFailedCommand,
        },
        ClientMessage::SessionAction {
            session_id: SessionIdDto(5),
            action: SessionActionDto::NextFailedCommand,
        },
    ] {
        let mut buf = Vec::new();
        write_message(&mut buf, &failed_nav).expect("encode failed nav");
        let decoded: ClientMessage = read_message(&mut buf.as_slice()).expect("decode failed nav");
        assert_eq!(decoded, failed_nav);
    }
}

#[test]
fn ipc_v17_scratchpad_messages_and_topology_round_trip() {
    assert_eq!(crate::PROTOCOL_VERSION, 34);
    for action in [
        ScratchpadActionDto::EnsureOpen,
        ScratchpadActionDto::Close,
        ScratchpadActionDto::PromoteToTab,
        ScratchpadActionDto::ClearAttention,
    ] {
        let msg = ClientMessage::ScratchpadAction(action);
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode scratchpad action");
        let decoded: ClientMessage =
            read_message(&mut buf.as_slice()).expect("decode scratchpad action");
        assert_eq!(decoded, msg);
    }

    let topology_msg = ServerMessage::WorkspaceTopologyChanged(WorkspaceTopologyDto {
        groups: Vec::new(),
        rail_order: Vec::new(),
        tabs: Vec::new(),
        active_tab: None,
        scratchpad: Some(ScratchpadSummaryDto {
            session_id: SessionIdDto(99),
            title: "pwsh".to_owned(),
            unread: true,
            command_status: Some(CommandStatus::Finished(Some(0))),
            command_duration_ms: Some(420),
            progress: ProgressState::Normal(Some(50)),
            program_status: Some(ProgramStatusKind::WaitingInput),
            needs_attention: true,
        }),
    });
    let mut buf = Vec::new();
    write_message(&mut buf, &topology_msg).expect("encode scratchpad topology");
    let decoded: ServerMessage =
        read_message(&mut buf.as_slice()).expect("decode scratchpad topology");
    assert_eq!(decoded, topology_msg);
}

#[test]
fn ipc_v19_control_messages_round_trip() {
    assert_eq!(crate::PROTOCOL_VERSION, 34);
    let hello = ClientHello {
        protocol_version: crate::PROTOCOL_VERSION,
        client_pid: 1234,
        mode: ConnectMode::Control,
    };
    let mut buf = Vec::new();
    write_message(&mut buf, &hello).expect("encode control hello");
    let decoded_hello: ClientHello =
        read_message(&mut buf.as_slice()).expect("decode control hello");
    assert_eq!(decoded_hello, hello);

    let requests = [
        ControlRequest::Ls,
        ControlRequest::New {
            group_id: Some(GroupIdDto(7)),
            profile_id: Some("pwsh".to_owned()),
            directory: Some(r"C:\work\harbor".to_owned()),
        },
        ControlRequest::Split {
            target_pane: Some(PaneIdDto(2)),
            direction: SplitAxisDto::Vertical,
            profile_id: None,
            directory: Some(r"C:\tmp".to_owned()),
        },
        ControlRequest::Send {
            target_pane: Some(PaneIdDto(3)),
            payload: ControlSendPayload::Text {
                text: "echo hi\nline2".to_owned(),
                enter: true,
                no_paste: false,
            },
        },
        ControlRequest::Send {
            target_pane: None,
            payload: ControlSendPayload::Key(ControlKey::Ctrl('c')),
        },
        ControlRequest::Capture {
            target_pane: Some(PaneIdDto(4)),
            mode: ControlCaptureMode::Visible,
        },
        ControlRequest::Capture {
            target_pane: None,
            mode: ControlCaptureMode::Lines(50),
        },
        ControlRequest::Capture {
            target_pane: Some(PaneIdDto(5)),
            mode: ControlCaptureMode::LastCommand,
        },
        ControlRequest::Focus {
            target: ControlFocusTarget::Pane(PaneIdDto(6)),
        },
        ControlRequest::Focus {
            target: ControlFocusTarget::Tab(TabIdDto(9)),
        },
        ControlRequest::Tab {
            target: Some(ControlFocusTarget::Tab(TabIdDto(4))),
            title: Some(ControlTabTitleUpdate::Set("API".to_owned())),
            color_tag: Some(ControlTabColorUpdate::Set(TabColorTagDto::Green)),
            pinned: Some(true),
        },
        ControlRequest::Tab {
            target: Some(ControlFocusTarget::Pane(PaneIdDto(5))),
            title: Some(ControlTabTitleUpdate::Clear),
            color_tag: Some(ControlTabColorUpdate::Clear),
            pinned: Some(false),
        },
        ControlRequest::Tab {
            target: None,
            title: None,
            color_tag: Some(ControlTabColorUpdate::Set(TabColorTagDto::Blue)),
            pinned: None,
        },
    ];
    for req in requests {
        let mut buf = Vec::new();
        write_message(&mut buf, &req).expect("encode control request");
        let decoded: ControlRequest =
            read_message(&mut buf.as_slice()).expect("decode control request");
        assert_eq!(decoded, req);
    }

    let responses = [
        ControlResponse::Ls(ControlLsPayload {
            groups: vec![TabGroupDto {
                id: GroupIdDto(1),
                name: "Work".to_owned(),
                default_directory: Some(r"C:\work".to_owned()),
                color_tag: None,
                collapsed: false,
                persistent: true,
            }],
            rail_order: vec![
                RailItemDto::Group(GroupIdDto(1)),
                RailItemDto::Tab(TabIdDto(2)),
            ],
            active_tab: Some(TabIdDto(2)),
            tabs: vec![ControlTabDto {
                id: TabIdDto(2),
                group_id: Some(GroupIdDto(1)),
                title: "pwsh".to_owned(),
                custom_title: Some("API".to_owned()),
                color_tag: Some(TabColorTagDto::Cyan),
                pinned: true,
                active: true,
                focused_pane: PaneIdDto(10),
                maximized_pane: Some(PaneIdDto(10)),
                broadcast_input: false,
                unread: false,
                needs_attention: true,
                panes: vec![ControlPaneDto {
                    pane_id: PaneIdDto(10),
                    session_id: SessionIdDto(20),
                    tab_id: TabIdDto(2),
                    focused: true,
                    active: true,
                    title: "pwsh".to_owned(),
                    profile_id: Some("default".to_owned()),
                    cwd: Some(r"C:\work\harbor".to_owned()),
                    rows: 30,
                    cols: 120,
                    is_alt_screen: false,
                    unread: false,
                    needs_attention: true,
                    command_status: Some(CommandStatus::Finished(Some(0))),
                    progress: ProgressState::Normal(Some(75)),
                    program_status: Some(ProgramStatusKind::WaitingInput),
                }],
            }],
        }),
        ControlResponse::New(ControlSpawnResult {
            tab_id: TabIdDto(3),
            pane_id: PaneIdDto(11),
            session_id: SessionIdDto(21),
        }),
        ControlResponse::Split(ControlSpawnResult {
            tab_id: TabIdDto(3),
            pane_id: PaneIdDto(12),
            session_id: SessionIdDto(22),
        }),
        ControlResponse::Sent {
            pane_id: PaneIdDto(12),
            session_id: SessionIdDto(22),
        },
        ControlResponse::Capture(ControlCapturePayload {
            pane_id: PaneIdDto(12),
            session_id: SessionIdDto(22),
            mode: ControlCaptureMode::Lines(20),
            text: "hello\nworld".to_owned(),
        }),
        ControlResponse::Focused(ControlFocusResult {
            tab_id: TabIdDto(3),
            pane_id: PaneIdDto(12),
            session_id: SessionIdDto(22),
        }),
        ControlResponse::Tab(ControlTabResult {
            tab_id: TabIdDto(3),
            title: "API".to_owned(),
            custom_title: Some("API".to_owned()),
            color_tag: Some(TabColorTagDto::Green),
            pinned: true,
        }),
        ControlResponse::Error {
            message: "pane 99 does not exist".to_owned(),
        },
    ];
    for resp in responses {
        let mut buf = Vec::new();
        write_message(&mut buf, &resp).expect("encode control response");
        let decoded: ControlResponse =
            read_message(&mut buf.as_slice()).expect("decode control response");
        assert_eq!(decoded, resp);
    }
}

#[test]
fn ipc_v31_copy_mode_actions_and_projection_round_trip() {
    assert_eq!(crate::PROTOCOL_VERSION, 34);
    for action in [
        CopyModeActionDto::Enter,
        CopyModeActionDto::Exit,
        CopyModeActionDto::Key(harbor_terminal::ext::CopyModeKey::ToggleVisualBlock),
        CopyModeActionDto::Key(harbor_terminal::ext::CopyModeKey::Digit(5)),
        CopyModeActionDto::Key(harbor_terminal::ext::CopyModeKey::Yank),
    ] {
        let msg = ClientMessage::SessionAction {
            session_id: SessionIdDto(42),
            action: SessionActionDto::CopyMode(action),
        };
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode copy mode action");
        let decoded: ClientMessage =
            read_message(&mut buf.as_slice()).expect("decode copy mode action");
        assert_eq!(decoded, msg);
    }

    let dto =
        CopyModeProjectionDto::from_projection(harbor_terminal::snapshot::CopyModeProjection {
            visual: Some(harbor_terminal::snapshot::CopyModeVisualKind::Block),
            cursor_col: 7,
            cursor_row: 3,
            pending_count: Some(12),
            pending_operator: Some(harbor_terminal::snapshot::CopyModePendingOperator::G),
            cursor_line_1based: 18,
            total_lines: 40,
        });
    let mut buf = Vec::new();
    write_message(&mut buf, &dto).expect("encode copy mode projection");
    let decoded: CopyModeProjectionDto =
        read_message(&mut buf.as_slice()).expect("decode copy mode projection");
    assert_eq!(decoded, dto);

    let tree = PaneNodeDto::Split {
        axis: SplitAxisDto::Vertical,
        ratio: 0.5,
        first: Box::new(PaneNodeDto::Leaf {
            pane_id: PaneIdDto(1),
            session_id: SessionIdDto(10),
            is_remote_ssh: false,
            exit_state: Some(PaneExitStateDto { exit_code: Some(0) }),
        }),
        second: Box::new(PaneNodeDto::Split {
            axis: SplitAxisDto::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneNodeDto::Leaf {
                pane_id: PaneIdDto(2),
                session_id: SessionIdDto(20),
                is_remote_ssh: false,
                exit_state: Some(PaneExitStateDto { exit_code: None }),
            }),
            second: Box::new(PaneNodeDto::Leaf {
                pane_id: PaneIdDto(3),
                session_id: SessionIdDto(30),
                is_remote_ssh: false,
                exit_state: None,
            }),
        }),
    };
    let mut tree_buf = Vec::new();
    write_message(&mut tree_buf, &tree).expect("encode pane tree");
    let decoded_tree: PaneNodeDto =
        read_message(&mut tree_buf.as_slice()).expect("decode pane tree");
    assert_eq!(decoded_tree, tree);
    assert_eq!(
        decoded_tree.pane_exit_state(PaneIdDto(1)),
        Some(PaneExitStateDto { exit_code: Some(0) })
    );
    assert_eq!(
        decoded_tree.pane_exit_state(PaneIdDto(2)),
        Some(PaneExitStateDto { exit_code: None })
    );
    assert_eq!(decoded_tree.pane_exit_state(PaneIdDto(3)), None);
    assert_eq!(decoded_tree.pane_exit_state(PaneIdDto(99)), None);
    assert_eq!(decoded.into_projection(), dto.into_projection());
}

#[test]
fn ipc_v34_tab_metadata_and_actions_round_trip() {
    assert_eq!(crate::PROTOCOL_VERSION, 34);
    for tag in [
        TabColorTagDto::Red,
        TabColorTagDto::Orange,
        TabColorTagDto::Yellow,
        TabColorTagDto::Green,
        TabColorTagDto::Cyan,
        TabColorTagDto::Blue,
        TabColorTagDto::Purple,
    ] {
        assert_eq!(TabColorTagDto::from_str_name(tag.as_str()), Some(tag));
    }
    assert_eq!(TabColorTagDto::from_str_name("unknown"), None);

    for action in [
        TabActionDto::ForceClose(TabIdDto(3)),
        TabActionDto::SetTitle {
            tab_id: TabIdDto(3),
            title: Some("API".to_owned()),
        },
        TabActionDto::SetTitle {
            tab_id: TabIdDto(3),
            title: None,
        },
        TabActionDto::SetColorTag {
            tab_id: TabIdDto(3),
            color_tag: Some(TabColorTagDto::Purple),
        },
        TabActionDto::SetColorTag {
            tab_id: TabIdDto(3),
            color_tag: None,
        },
        TabActionDto::SetPinned {
            tab_id: TabIdDto(3),
            pinned: true,
        },
    ] {
        let msg = ClientMessage::TabAction(action);
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode tab action");
        let decoded: ClientMessage = read_message(&mut buf.as_slice()).expect("decode tab action");
        assert_eq!(decoded, msg);
    }

    for group_action in [
        GroupActionDto::SetColorTag {
            group_id: GroupIdDto(1),
            color_tag: Some(TabColorTagDto::Cyan),
        },
        GroupActionDto::SetColorTag {
            group_id: GroupIdDto(1),
            color_tag: None,
        },
    ] {
        let msg = ClientMessage::GroupAction(group_action);
        let mut buf = Vec::new();
        write_message(&mut buf, &msg).expect("encode group color action");
        let decoded: ClientMessage =
            read_message(&mut buf.as_slice()).expect("decode group color action");
        assert_eq!(decoded, msg);
    }
}
