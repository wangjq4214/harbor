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
    pub color_tag: Option<TabColorTagDto>,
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

/// Wire exit status attached to a held-exited pane leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct PaneExitStateDto {
    /// Child process exit code, or `None` if unavailable.
    pub exit_code: Option<u32>,
}

/// Recursive binary pane split tree.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum PaneNodeDto {
    Leaf {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
        /// `true` when the backing session was launched via `ssh` / `ssh.exe`.
        is_remote_ssh: bool,
        /// Present when the session has exited and is held for inspection / restart.
        exit_state: Option<PaneExitStateDto>,
    },
    Split {
        axis: SplitAxisDto,
        ratio: f32,
        first: Box<PaneNodeDto>,
        second: Box<PaneNodeDto>,
    },
}

impl PaneNodeDto {
    /// Returns the session owning `target_pane` inside this subtree.
    pub fn find_session_for_pane(&self, target_pane: PaneIdDto) -> Option<SessionIdDto> {
        match self {
            Self::Leaf {
                pane_id,
                session_id,
                ..
            } => (*pane_id == target_pane).then_some(*session_id),
            Self::Split { first, second, .. } => first
                .find_session_for_pane(target_pane)
                .or_else(|| second.find_session_for_pane(target_pane)),
        }
    }

    /// Appends every leaf `(pane_id, session_id)` in pre-order traversal.
    pub fn collect_sessions(&self, out: &mut Vec<(PaneIdDto, SessionIdDto)>) {
        match self {
            Self::Leaf {
                pane_id,
                session_id,
                ..
            } => out.push((*pane_id, *session_id)),
            Self::Split { first, second, .. } => {
                first.collect_sessions(out);
                second.collect_sessions(out);
            }
        }
    }

    /// Returns whether `target_session` exists in this subtree and was launched via SSH.
    pub fn session_is_remote_ssh(&self, target_session: SessionIdDto) -> Option<bool> {
        match self {
            Self::Leaf {
                session_id,
                is_remote_ssh,
                ..
            } => (*session_id == target_session).then_some(*is_remote_ssh),
            Self::Split { first, second, .. } => first
                .session_is_remote_ssh(target_session)
                .or_else(|| second.session_is_remote_ssh(target_session)),
        }
    }

    /// Returns the held-exited state for `target_pane`, if present and exited.
    pub fn pane_exit_state(&self, target_pane: PaneIdDto) -> Option<PaneExitStateDto> {
        match self {
            Self::Leaf {
                pane_id,
                exit_state,
                ..
            } => (*pane_id == target_pane).then_some(*exit_state).flatten(),
            Self::Split { first, second, .. } => first
                .pane_exit_state(target_pane)
                .or_else(|| second.pane_exit_state(target_pane)),
        }
    }
}

/// Curated preset color tag assigned to a regular tab.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Encode, Decode)]
pub enum TabColorTagDto {
    Red,
    Orange,
    Yellow,
    Green,
    Cyan,
    Blue,
    Purple,
}

impl TabColorTagDto {
    /// Returns the canonical lowercase string representation used in JSON and CLI.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Cyan => "cyan",
            Self::Blue => "blue",
            Self::Purple => "purple",
        }
    }

    /// Parses a canonical lowercase color tag name.
    pub fn from_str_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "red" => Some(Self::Red),
            "orange" => Some(Self::Orange),
            "yellow" => Some(Self::Yellow),
            "green" => Some(Self::Green),
            "cyan" => Some(Self::Cyan),
            "blue" => Some(Self::Blue),
            "purple" => Some(Self::Purple),
            _ => None,
        }
    }
}

/// Wire summary of a single workspace tab.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct TabSummaryDto {
    pub id: TabIdDto,
    pub group_id: Option<GroupIdDto>,
    pub title: String,
    pub custom_title: Option<String>,
    pub color_tag: Option<TabColorTagDto>,
    pub pinned: bool,
    pub focused_pane: PaneIdDto,
    pub maximized_pane: Option<PaneIdDto>,
    pub unread: bool,
    pub command_status: Option<CommandStatus>,
    pub command_duration_ms: Option<u64>,
    pub progress: ProgressState,
    pub program_status: Option<ProgramStatusKind>,
    pub pending_command_status: Option<CommandStatus>,
    pub pending_program_status: Option<ProgramStatusKind>,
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

impl WorkspaceTopologyDto {
    /// Returns the currently active tab summary, if any.
    pub fn active_tab(&self) -> Option<&TabSummaryDto> {
        let active = self.active_tab?;
        self.tabs.iter().find(|t| t.id == active)
    }

    /// Returns the focused pane's session ID in the active tab, if any.
    pub fn active_session_id(&self) -> Option<SessionIdDto> {
        let tab = self.active_tab()?;
        tab.tree.find_session_for_pane(tab.focused_pane)
    }

    /// Collects all live session IDs referenced by tabs and the optional scratchpad.
    pub fn collect_session_ids(&self, out: &mut Vec<SessionIdDto>) {
        let mut leaves = Vec::new();
        for tab in &self.tabs {
            leaves.clear();
            tab.tree.collect_sessions(&mut leaves);
            out.extend(leaves.iter().map(|&(_, sid)| sid));
        }
        if let Some(scratchpad) = &self.scratchpad {
            out.push(scratchpad.session_id);
        }
    }
}
