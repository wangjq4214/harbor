//! Shared workspace, tab group, pane, and session identity/snapshot types.

pub use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};
use harbor_terminal::events::{ShellIntegrationMarker, WorkingDirectoryMetadata};
use harbor_widget::ext::ExternalDrawId;

/// Stable workspace (tab rail) identity; never a session or external draw identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabId(pub u64);

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Stable vertical tab group identity; projected from `harbor-server`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabGroupId(pub u64);

impl std::fmt::Display for TabGroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Read-only product state for a vertical tab group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabGroupSnapshot {
    pub id: TabGroupId,
    pub name: String,
    pub default_directory: Option<String>,
    pub color_tag: Option<TabColorTag>,
    pub collapsed: bool,
    pub persistent: bool,
}

/// Top-level entry in the vertical tab rail order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailItem {
    Tab(TabId),
    Group(TabGroupId),
}

/// Strongly-typed 1-based index for tab rail navigation (1..=9).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct TabIndex(u8);

impl TabIndex {
    /// Creates a `TabIndex` if `index` is within the valid range 1..=9.
    pub const fn new(index: u8) -> Option<Self> {
        if index >= 1 && index <= 9 {
            Some(Self(index))
        } else {
            None
        }
    }

    /// Creates a `TabIndex` for a known-valid digit in 1..=9.
    #[inline]
    pub const fn from_valid_u8(index: u8) -> Self {
        debug_assert!(index >= 1 && index <= 9);
        Self(index)
    }

    /// Returns the 0-based index suitable for array/slice indexing.
    #[inline]
    pub const fn to_zero_based(self) -> usize {
        (self.0 - 1) as usize
    }

    /// Returns the 1-based index (1..=9).
    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Host routing token identifying a server-owned terminal session.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(pub u64);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Stable presentation identity, independent of position, session and draw registration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PaneId(pub u64);

/// Source capability for delayed Host operations.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PaneBinding {
    pub workspace: TabId,
    pub pane: PaneId,
    pub session: SessionId,
}

pub use harbor_terminal::events::format_command_duration;

/// Exit status attached to a held-exited pane leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaneExitState {
    pub exit_code: Option<u32>,
}

/// Curated preset color tag assigned to a regular tab.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TabColorTag {
    Red,
    Orange,
    Yellow,
    Green,
    Cyan,
    Blue,
    Purple,
}

impl TabColorTag {
    pub const ALL: [Self; 7] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Cyan,
        Self::Blue,
        Self::Purple,
    ];

    pub const fn id(self) -> &'static str {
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Cyan => "Cyan",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
        }
    }
}

/// Read-only product state for a tab rail or Host test.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabSnapshot {
    pub id: TabId,
    pub group_id: Option<TabGroupId>,
    pub binding: PaneBinding,
    pub title: String,
    pub custom_title: Option<String>,
    pub color_tag: Option<TabColorTag>,
    pub pinned: bool,
    pub working_directory: Option<WorkingDirectoryMetadata>,
    pub shell_integration: Option<ShellIntegrationMarker>,
    pub command_status: Option<CommandStatus>,
    pub command_duration_ms: Option<u64>,
    pub progress: ProgressState,
    pub program_status: Option<ProgramStatusKind>,
    pub pending_command_status: Option<CommandStatus>,
    pub pending_program_status: Option<ProgramStatusKind>,
    pub needs_attention: bool,
    pub unread: bool,
    pub draw_id: ExternalDrawId,
    pub active: bool,
    pub pane_count: usize,
    pub maximized: bool,
    pub broadcast_input: bool,
    pub focused_pane_exited: bool,
}

impl TabSnapshot {
    /// Returns the latest validated OSC 7 metadata retained for this tab.
    pub const fn working_directory(&self) -> Option<&WorkingDirectoryMetadata> {
        self.working_directory.as_ref()
    }

    /// Returns the latest validated OSC 133 marker retained for this tab.
    pub const fn shell_integration(&self) -> Option<ShellIntegrationMarker> {
        self.shell_integration
    }

    /// Returns the latest primary-buffer OSC 133 command status retained for this tab.
    pub const fn command_status(&self) -> Option<CommandStatus> {
        self.command_status
    }

    /// Returns the latest primary-buffer OSC 133 completed command duration in milliseconds.
    pub const fn command_duration_ms(&self) -> Option<u64> {
        self.command_duration_ms
    }
}
