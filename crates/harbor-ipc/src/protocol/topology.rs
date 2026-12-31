//! Workspace, tab, group, and pane topology wire types.

use harbor_ipc_macros::{Decode, Encode};
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};

/// Stable workspace (tab) identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Encode, Decode)]
pub struct TabIdDto(pub u64);

/// Stable pane identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Encode, Decode)]
pub struct PaneIdDto(pub u64);

/// Stable terminal session identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Encode, Decode)]
pub struct SessionIdDto(pub u64);

/// Stable tab group identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Encode, Decode)]
pub struct GroupIdDto(pub u64);

/// Wire summary of a single vertical tab group.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct TabGroupDto {
    pub id: GroupIdDto,
    pub name: String,
    pub default_directory: Option<String>,
    pub collapsed: bool,
    pub persistent: bool,
}

/// Top-level entry in the vertical tab rail order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum RailItemDto {
    Tab(TabIdDto),
    Group(GroupIdDto),
}

/// Split axis mirroring `harbor_widget::SplitAxis`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum SplitAxisDto {
    Horizontal,
    Vertical,
}

/// Recursive binary pane split tree.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum PaneNodeDto {
    Leaf {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
        /// `true` when the backing session was launched via `ssh` / `ssh.exe`.
        is_remote_ssh: bool,
    },
    Split {
        axis: SplitAxisDto,
        ratio: f32,
        first: Box<PaneNodeDto>,
        second: Box<PaneNodeDto>,
    },
}

/// Wire summary of a single workspace tab.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct TabSummaryDto {
    pub id: TabIdDto,
    pub group_id: Option<GroupIdDto>,
    pub title: String,
    pub focused_pane: PaneIdDto,
    pub maximized_pane: Option<PaneIdDto>,
    pub unread: bool,
    pub command_status: Option<CommandStatus>,
    pub command_duration_ms: Option<u64>,
    pub progress: ProgressState,
    pub program_status: Option<ProgramStatusKind>,
    pub needs_attention: bool,
    /// Whether input is broadcast across all panes in this tab.
    pub broadcast_input: bool,
    pub tree: PaneNodeDto,
}

/// Wire summary of the optional window-level floating scratchpad session.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct ScratchpadSummaryDto {
    pub session_id: SessionIdDto,
    pub title: String,
    pub unread: bool,
    pub command_status: Option<CommandStatus>,
    pub command_duration_ms: Option<u64>,
    pub progress: ProgressState,
    pub program_status: Option<ProgramStatusKind>,
    pub needs_attention: bool,
}

/// Full workspace topology snapshot.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct WorkspaceTopologyDto {
    pub groups: Vec<TabGroupDto>,
    pub rail_order: Vec<RailItemDto>,
    pub tabs: Vec<TabSummaryDto>,
    pub active_tab: Option<TabIdDto>,
    pub scratchpad: Option<ScratchpadSummaryDto>,
}
