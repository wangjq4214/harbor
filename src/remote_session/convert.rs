//! Pure conversions between `harbor-app` / `harbor-widget` types and `harbor-ipc` DTOs.

use harbor_app::command::{PaneCommand, PaneLayoutPreset};
use harbor_app::overlay::confirmation::{
    UpdateChannelKind, UpdateConfirmationDetails, UpdatePackageKind,
};
use harbor_app::overlay::resume::ResumeRecordView;
use harbor_app::pane::drag::PaneDockSide;
use harbor_app::tab_model::{
    PaneExitState, RailItem, TabColorTag, TabGroupId, TabGroupSnapshot, TabId,
};
use harbor_app::tab_rail::view::TabCommand;
use harbor_app::workspace::{GroupEditorSubmission, SearchScope};
use harbor_ipc::protocol::{
    GroupActionDto, GroupIdDto, LogicalSizeDto, PaneActionDto, PaneDirectionDto, PaneExitStateDto,
    PaneIdDto, PaneLayoutPresetDto, PendingResumeRecordDto, RailItemDto, SearchScopeDto,
    SplitAxisDto, SplitBranchDto, TabActionDto, TabColorTagDto, TabGroupDto, TabIdDto,
    UpdateChannelDto, UpdateConfirmationDto, UpdatePackageKindDto,
};
use harbor_widget::prelude::SplitAxis;

pub(super) fn tab_color_tag_to_dto(tag: TabColorTag) -> TabColorTagDto {
    match tag {
        TabColorTag::Red => TabColorTagDto::Red,
        TabColorTag::Orange => TabColorTagDto::Orange,
        TabColorTag::Yellow => TabColorTagDto::Yellow,
        TabColorTag::Green => TabColorTagDto::Green,
        TabColorTag::Cyan => TabColorTagDto::Cyan,
        TabColorTag::Blue => TabColorTagDto::Blue,
        TabColorTag::Purple => TabColorTagDto::Purple,
    }
}

pub(super) fn tab_color_tag_from_dto(tag: TabColorTagDto) -> TabColorTag {
    match tag {
        TabColorTagDto::Red => TabColorTag::Red,
        TabColorTagDto::Orange => TabColorTag::Orange,
        TabColorTagDto::Yellow => TabColorTag::Yellow,
        TabColorTagDto::Green => TabColorTag::Green,
        TabColorTagDto::Cyan => TabColorTag::Cyan,
        TabColorTagDto::Blue => TabColorTag::Blue,
        TabColorTagDto::Purple => TabColorTag::Purple,
    }
}

pub(super) fn tab_command_to_dto(cmd: TabCommand) -> Option<TabActionDto> {
    Some(match cmd {
        TabCommand::New => TabActionDto::New,
        TabCommand::NewInGroup(gid) => TabActionDto::NewInGroup(GroupIdDto(gid.0)),
        TabCommand::Close(id) => TabActionDto::Close(TabIdDto(id.0)),
        TabCommand::CloseActive => TabActionDto::CloseActive,
        TabCommand::Activate(id) => TabActionDto::Activate(TabIdDto(id.0)),
        TabCommand::Next => TabActionDto::Next,
        TabCommand::Previous => TabActionDto::Previous,
        TabCommand::Numeric(idx) => TabActionDto::Numeric(idx.get()),
        TabCommand::OpenContextMenu { .. }
        | TabCommand::OpenRename(_)
        | TabCommand::CommitRename
        | TabCommand::ClearName(_)
        | TabCommand::SetColorTag { .. }
        | TabCommand::TogglePin(_)
        | TabCommand::ClosePopup => return None,
    })
}

pub(super) fn pane_command_to_dto(
    cmd: PaneCommand,
    viewport_size: Option<LogicalSizeDto>,
) -> PaneActionDto {
    match cmd {
        PaneCommand::SplitHorizontal => PaneActionDto::SplitHorizontal,
        PaneCommand::SplitVertical => PaneActionDto::SplitVertical,
        PaneCommand::Close => PaneActionDto::Close,
        PaneCommand::ClosePane(binding) => PaneActionDto::ClosePane(PaneIdDto(binding.pane.0)),
        PaneCommand::Restart => PaneActionDto::Restart,
        PaneCommand::RestartPane(binding) => PaneActionDto::RestartPane(PaneIdDto(binding.pane.0)),
        PaneCommand::Next => PaneActionDto::Next,
        PaneCommand::Previous => PaneActionDto::Previous,
        PaneCommand::Maximize => PaneActionDto::Maximize,
        PaneCommand::MaximizePane(binding) => {
            PaneActionDto::MaximizePane(PaneIdDto(binding.pane.0))
        }
        PaneCommand::Focus(binding) => PaneActionDto::Focus(PaneIdDto(binding.pane.0)),
        PaneCommand::FocusLeft => PaneActionDto::FocusDirection(PaneDirectionDto::Left),
        PaneCommand::FocusRight => PaneActionDto::FocusDirection(PaneDirectionDto::Right),
        PaneCommand::FocusUp => PaneActionDto::FocusDirection(PaneDirectionDto::Up),
        PaneCommand::FocusDown => PaneActionDto::FocusDirection(PaneDirectionDto::Down),
        PaneCommand::ResizeLeft => PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Left,
            viewport_size,
        },
        PaneCommand::ResizeRight => PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Right,
            viewport_size,
        },
        PaneCommand::ResizeUp => PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Up,
            viewport_size,
        },
        PaneCommand::ResizeDown => PaneActionDto::ResizeDirection {
            direction: PaneDirectionDto::Down,
            viewport_size,
        },
        PaneCommand::ToggleBroadcastInput => PaneActionDto::ToggleBroadcastInput,
        PaneCommand::SwapPanes { source, target } => PaneActionDto::SwapPanes {
            source: PaneIdDto(source.0),
            target: PaneIdDto(target.0),
        },
        PaneCommand::DockPane {
            source,
            target,
            side,
        } => PaneActionDto::DockPane {
            source: PaneIdDto(source.0),
            target: PaneIdDto(target.0),
            side: dock_side_to_dto(side),
        },
        PaneCommand::DetachToNewTab {
            pane,
            group_id,
            index,
        } => PaneActionDto::DetachPaneToNewTab {
            pane: PaneIdDto(pane.0),
            group_id: group_id.map(|g| GroupIdDto(g.0)),
            index,
        },
        PaneCommand::MergeIntoTab { pane, target_tab } => PaneActionDto::MergePaneIntoTab {
            pane: PaneIdDto(pane.0),
            target_tab: TabIdDto(target_tab.0),
        },
        PaneCommand::ApplyLayoutPreset { preset, anchor } => PaneActionDto::ApplyLayoutPreset {
            preset: match preset {
                PaneLayoutPreset::Equalize => PaneLayoutPresetDto::Equalize,
                PaneLayoutPreset::Columns => PaneLayoutPresetDto::Columns,
                PaneLayoutPreset::Rows => PaneLayoutPresetDto::Rows,
                PaneLayoutPreset::Grid => PaneLayoutPresetDto::Grid,
                PaneLayoutPreset::MainStack => PaneLayoutPresetDto::MainStack,
            },
            anchor_pane: anchor.map(|p| PaneIdDto(p.0)),
        },
    }
}

pub(super) fn pane_exit_state_from_dto(dto: PaneExitStateDto) -> PaneExitState {
    PaneExitState {
        exit_code: dto.exit_code,
    }
}

fn dock_side_to_dto(side: PaneDockSide) -> PaneDirectionDto {
    match side {
        PaneDockSide::Left => PaneDirectionDto::Left,
        PaneDockSide::Right => PaneDirectionDto::Right,
        PaneDockSide::Up => PaneDirectionDto::Up,
        PaneDockSide::Down => PaneDirectionDto::Down,
    }
}

pub(super) fn group_editor_submission_to_dto(submission: GroupEditorSubmission) -> GroupActionDto {
    match submission {
        GroupEditorSubmission::Create {
            name,
            default_directory,
            persistent,
        } => GroupActionDto::Create {
            name,
            default_directory,
            persistent,
        },
        GroupEditorSubmission::Update {
            group_id,
            name,
            default_directory,
        } => GroupActionDto::Update {
            group_id: GroupIdDto(group_id.0),
            name,
            default_directory,
        },
    }
}

pub(super) fn split_axis_from_dto(axis: SplitAxisDto) -> SplitAxis {
    match axis {
        SplitAxisDto::Horizontal => SplitAxis::Horizontal,
        SplitAxisDto::Vertical => SplitAxis::Vertical,
    }
}

pub(super) fn split_path_to_dto(path: Vec<bool>) -> Vec<SplitBranchDto> {
    path.into_iter()
        .map(|is_second| {
            if is_second {
                SplitBranchDto::Second
            } else {
                SplitBranchDto::First
            }
        })
        .collect()
}

pub(super) fn search_scope_to_dto(scope: SearchScope) -> SearchScopeDto {
    match scope {
        SearchScope::CurrentPane => SearchScopeDto::CurrentPane,
        SearchScope::CurrentTab => SearchScopeDto::CurrentTab,
        SearchScope::AllTabs => SearchScopeDto::AllTabs,
    }
}

pub(super) fn group_snapshot_from_dto(group: &TabGroupDto) -> TabGroupSnapshot {
    TabGroupSnapshot {
        id: TabGroupId(group.id.0),
        name: group.name.clone(),
        default_directory: group.default_directory.clone(),
        color_tag: group.color_tag.map(tab_color_tag_from_dto),
        collapsed: group.collapsed,
        persistent: group.persistent,
    }
}

pub(super) fn rail_item_from_dto(item: &RailItemDto) -> RailItem {
    match item {
        RailItemDto::Tab(id) => RailItem::Tab(TabId(id.0)),
        RailItemDto::Group(id) => RailItem::Group(TabGroupId(id.0)),
    }
}

pub(super) fn resume_record_to_view(record: PendingResumeRecordDto) -> ResumeRecordView {
    ResumeRecordView {
        id: record.id,
        escaped_command: record.escaped_command,
        program: record.program,
        arg_count: record.arg_count,
        cwd: record.cwd,
        report_time: record.report_time,
        suspected_credentials: record.suspected_credentials,
        warning: record.warning,
    }
}

fn update_channel_from_dto(channel: UpdateChannelDto) -> UpdateChannelKind {
    match channel {
        UpdateChannelDto::Stable => UpdateChannelKind::Stable,
        UpdateChannelDto::Nightly => UpdateChannelKind::Nightly,
    }
}

pub(super) fn update_confirmation_details(
    dto: &UpdateConfirmationDto,
) -> UpdateConfirmationDetails {
    UpdateConfirmationDetails {
        current_display_version: dto.summary.current_display_version.clone(),
        current_channel: dto.summary.current_channel.map(update_channel_from_dto),
        target_display_version: dto.summary.target_display_version.clone(),
        target_channel: update_channel_from_dto(dto.summary.target_channel),
        is_channel_switch: dto.summary.is_channel_switch,
        is_msi_downgrade: dto.summary.is_msi_downgrade,
        package_kind: match dto.package_kind {
            UpdatePackageKindDto::MsiPerUser => UpdatePackageKind::MsiPerUser,
            UpdatePackageKindDto::MsiPerMachine => UpdatePackageKind::MsiPerMachine,
            UpdatePackageKindDto::PortableZip => UpdatePackageKind::PortableZip,
        },
        package_name: dto.package_name.clone(),
        package_size: dto.package_size,
        expected_sha256: dto.expected_sha256.clone(),
        active_session_count: dto.active_session_count,
        restore_session_enabled: dto.restore_session_enabled,
        config_pinned_channel: dto.config_pinned_channel.map(update_channel_from_dto),
    }
}
