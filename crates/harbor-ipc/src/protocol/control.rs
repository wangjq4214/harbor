//! One-shot CLI control-plane (harbor ctl) wire messages.

use harbor_ipc_macros::{Decode, Encode};
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};

use super::topology::{
    GroupIdDto, PaneIdDto, RailItemDto, SessionIdDto, SplitAxisDto, TabColorTagDto, TabGroupDto,
    TabIdDto,
};

/// Named key accepted by `harbor ctl send --key <name>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlKey {
    Enter,
    Tab,
    Escape,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Ctrl(char),
}

/// Payload delivered by `harbor ctl send` strictly to one pane.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlSendPayload {
    Text {
        text: String,
        enter: bool,
        no_paste: bool,
    },
    Key(ControlKey),
}

/// Read-only capture mode accepted by `harbor ctl capture`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlCaptureMode {
    Visible,
    Lines(usize),
    LastCommand,
}

/// Target selector accepted by `harbor ctl focus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlFocusTarget {
    Pane(PaneIdDto),
    Tab(TabIdDto),
}

/// Custom-title mutation accepted by `harbor ctl tab`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlTabTitleUpdate {
    Set(String),
    Clear,
}

/// Preset color-tag mutation accepted by `harbor ctl tab`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlTabColorUpdate {
    Set(TabColorTagDto),
    Clear,
}

/// One-shot control-plane request sent over `ConnectMode::Control`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlRequest {
    Ls,
    New {
        group_id: Option<GroupIdDto>,
        profile_id: Option<String>,
        directory: Option<String>,
    },
    Split {
        target_pane: Option<PaneIdDto>,
        direction: SplitAxisDto,
        profile_id: Option<String>,
        directory: Option<String>,
    },
    Send {
        target_pane: Option<PaneIdDto>,
        payload: ControlSendPayload,
    },
    Capture {
        target_pane: Option<PaneIdDto>,
        mode: ControlCaptureMode,
    },
    Focus {
        target: ControlFocusTarget,
    },
    Tab {
        target: Option<ControlFocusTarget>,
        title: Option<ControlTabTitleUpdate>,
        color_tag: Option<ControlTabColorUpdate>,
        pinned: Option<bool>,
    },
}

/// Metadata snapshot of one regular workspace pane returned by `ctl ls`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlPaneDto {
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
    pub tab_id: TabIdDto,
    pub focused: bool,
    pub active: bool,
    pub title: String,
    pub profile_id: Option<String>,
    pub cwd: Option<String>,
    pub rows: usize,
    pub cols: usize,
    pub is_alt_screen: bool,
    pub unread: bool,
    pub needs_attention: bool,
    pub command_status: Option<CommandStatus>,
    pub progress: ProgressState,
    pub program_status: Option<ProgramStatusKind>,
}

/// Metadata snapshot of one regular workspace tab returned by `ctl ls`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlTabDto {
    pub id: TabIdDto,
    pub group_id: Option<GroupIdDto>,
    pub title: String,
    pub custom_title: Option<String>,
    pub color_tag: Option<TabColorTagDto>,
    pub pinned: bool,
    pub active: bool,
    pub focused_pane: PaneIdDto,
    pub maximized_pane: Option<PaneIdDto>,
    pub broadcast_input: bool,
    pub unread: bool,
    pub needs_attention: bool,
    pub panes: Vec<ControlPaneDto>,
}

/// Full regular-workspace topology and status returned by `ctl ls`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlLsPayload {
    pub groups: Vec<TabGroupDto>,
    pub rail_order: Vec<RailItemDto>,
    pub active_tab: Option<TabIdDto>,
    pub tabs: Vec<ControlTabDto>,
}

/// Identifiers locating a regular workspace pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlPaneLocation {
    pub tab_id: TabIdDto,
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
}

/// Identifiers of a newly created tab or split pane.
pub type ControlSpawnResult = ControlPaneLocation;

/// Plain-text capture payload returned by `ctl capture`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlCapturePayload {
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
    pub mode: ControlCaptureMode,
    pub text: String,
}

/// Resulting active tab/pane identifiers returned by `ctl focus`.
pub type ControlFocusResult = ControlPaneLocation;

/// Resulting tab metadata returned by `ctl tab`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlTabResult {
    pub tab_id: TabIdDto,
    pub title: String,
    pub custom_title: Option<String>,
    pub color_tag: Option<TabColorTagDto>,
    pub pinned: bool,
}

/// One-shot control-plane response returned over `ConnectMode::Control`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlResponse {
    Ls(ControlLsPayload),
    New(ControlPaneLocation),
    Split(ControlPaneLocation),
    Sent {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    },
    Capture(ControlCapturePayload),
    Focused(ControlPaneLocation),
    Tab(ControlTabResult),
    Error {
        message: String,
    },
}
