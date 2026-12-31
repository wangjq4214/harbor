//! Interactive client-server session, action, search, and config messages.

use std::collections::BTreeMap;

use harbor_config::{
    AppearanceSettings, CursorSettings, Diagnostic, EditorSettings, FontSettings, GpuSettings,
    Palette, ProfileId, ProjectRecipe, RawKeybindings, SessionProfile, ShellSettings,
};
use harbor_ipc_macros::{Decode, Encode};
use harbor_terminal::ext::CopyModeKey;
use harbor_terminal::input::TerminalEvent;
use harbor_terminal::render::{RenderTarget, TextMetrics};

use super::projection::{SessionSnapshotDto, TerminalProjectionDto};
use super::topology::{GroupIdDto, PaneIdDto, SessionIdDto, TabIdDto, WorkspaceTopologyDto};

/// Tab control actions sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum TabActionDto {
    New,
    Close(TabIdDto),
    CloseActive,
    Activate(TabIdDto),
    Next,
    Previous,
    Numeric(u8),
    NewInGroup(GroupIdDto),
}

/// Tab group lifecycle and membership actions sent by the frontend.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum GroupActionDto {
    Create {
        name: String,
        default_directory: Option<String>,
        persistent: bool,
    },
    Update {
        group_id: GroupIdDto,
        name: String,
        default_directory: Option<String>,
    },
    SetCollapsed {
        group_id: GroupIdDto,
        collapsed: bool,
    },
    SetPersistent {
        group_id: GroupIdDto,
        persistent: bool,
    },
    Delete {
        group_id: GroupIdDto,
    },
    MoveTab {
        tab_id: TabIdDto,
        group_id: Option<GroupIdDto>,
        index: Option<usize>,
    },
    CreateFromTabs {
        dragged_tab: TabIdDto,
        target_tab: TabIdDto,
    },
}

/// Branch selector along a path in `PaneNodeDto`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum SplitBranchDto {
    First,
    Second,
}

/// Cardinal direction for spatial pane focus and divider resizing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum PaneDirectionDto {
    Left,
    Right,
    Up,
    Down,
}

/// Logical (DPI-independent) workspace pane-area dimensions in dp.
#[derive(Clone, Copy, Debug, PartialEq, Encode, Decode)]
pub struct LogicalSizeDto {
    pub width: f32,
    pub height: f32,
}

/// Quick pane layout preset applied authoritatively by `harbor-server`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum PaneLayoutPresetDto {
    Equalize,
    Columns,
    Rows,
    Grid,
    MainStack,
}

/// Pane control actions sent by the frontend.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum PaneActionDto {
    SplitHorizontal,
    SplitVertical,
    Close,
    Next,
    Previous,
    Maximize,
    FocusDirection(PaneDirectionDto),
    ResizeDirection {
        direction: PaneDirectionDto,
        viewport_size: Option<LogicalSizeDto>,
    },
    SetSplitRatio {
        path: Vec<SplitBranchDto>,
        ratio: f32,
    },
    ToggleBroadcastInput,
    Focus(PaneIdDto),
    MaximizePane(PaneIdDto),
    ClosePane(PaneIdDto),
    SwapPanes {
        source: PaneIdDto,
        target: PaneIdDto,
    },
    DockPane {
        source: PaneIdDto,
        target: PaneIdDto,
        side: PaneDirectionDto,
    },
    DetachPaneToNewTab {
        pane: PaneIdDto,
        group_id: Option<GroupIdDto>,
        index: Option<usize>,
    },
    MergePaneIntoTab {
        pane: PaneIdDto,
        target_tab: TabIdDto,
    },
    ApplyLayoutPreset {
        preset: PaneLayoutPresetDto,
        anchor_pane: Option<PaneIdDto>,
    },
}

/// Floating scratchpad lifecycle actions sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ScratchpadActionDto {
    EnsureOpen,
    Close,
    PromoteToTab,
    ClearAttention,
}

/// Typed modal key command sent to server-owned Vi / Copy mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum CopyModeKeyDto {
    Left,
    Down,
    Up,
    Right,
    LineStart,
    FirstNonBlank,
    LineEnd,
    WordForward,
    WordBackward,
    WordEnd,
    BigWordForward,
    BigWordBackward,
    BigWordEnd,
    ViewportTop,
    ViewportMiddle,
    ViewportBottom,
    PendingG,
    BottomOrLine,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    Digit(u8),
    ToggleVisualChar,
    ToggleVisualLine,
    ToggleVisualBlock,
    SwapAnchor,
    Yank,
    ConfirmYank,
    Escape,
    Exit,
}

impl From<CopyModeKey> for CopyModeKeyDto {
    fn from(value: CopyModeKey) -> Self {
        match value {
            CopyModeKey::Left => Self::Left,
            CopyModeKey::Down => Self::Down,
            CopyModeKey::Up => Self::Up,
            CopyModeKey::Right => Self::Right,
            CopyModeKey::LineStart => Self::LineStart,
            CopyModeKey::FirstNonBlank => Self::FirstNonBlank,
            CopyModeKey::LineEnd => Self::LineEnd,
            CopyModeKey::WordForward => Self::WordForward,
            CopyModeKey::WordBackward => Self::WordBackward,
            CopyModeKey::WordEnd => Self::WordEnd,
            CopyModeKey::BigWordForward => Self::BigWordForward,
            CopyModeKey::BigWordBackward => Self::BigWordBackward,
            CopyModeKey::BigWordEnd => Self::BigWordEnd,
            CopyModeKey::ViewportTop => Self::ViewportTop,
            CopyModeKey::ViewportMiddle => Self::ViewportMiddle,
            CopyModeKey::ViewportBottom => Self::ViewportBottom,
            CopyModeKey::PendingG => Self::PendingG,
            CopyModeKey::BottomOrLine => Self::BottomOrLine,
            CopyModeKey::HalfPageUp => Self::HalfPageUp,
            CopyModeKey::HalfPageDown => Self::HalfPageDown,
            CopyModeKey::PageUp => Self::PageUp,
            CopyModeKey::PageDown => Self::PageDown,
            CopyModeKey::Digit(d) => Self::Digit(d),
            CopyModeKey::ToggleVisualChar => Self::ToggleVisualChar,
            CopyModeKey::ToggleVisualLine => Self::ToggleVisualLine,
            CopyModeKey::ToggleVisualBlock => Self::ToggleVisualBlock,
            CopyModeKey::SwapAnchor => Self::SwapAnchor,
            CopyModeKey::Yank => Self::Yank,
            CopyModeKey::ConfirmYank => Self::ConfirmYank,
            CopyModeKey::Escape => Self::Escape,
            CopyModeKey::Exit => Self::Exit,
        }
    }
}

impl From<CopyModeKeyDto> for CopyModeKey {
    fn from(value: CopyModeKeyDto) -> Self {
        match value {
            CopyModeKeyDto::Left => Self::Left,
            CopyModeKeyDto::Down => Self::Down,
            CopyModeKeyDto::Up => Self::Up,
            CopyModeKeyDto::Right => Self::Right,
            CopyModeKeyDto::LineStart => Self::LineStart,
            CopyModeKeyDto::FirstNonBlank => Self::FirstNonBlank,
            CopyModeKeyDto::LineEnd => Self::LineEnd,
            CopyModeKeyDto::WordForward => Self::WordForward,
            CopyModeKeyDto::WordBackward => Self::WordBackward,
            CopyModeKeyDto::WordEnd => Self::WordEnd,
            CopyModeKeyDto::BigWordForward => Self::BigWordForward,
            CopyModeKeyDto::BigWordBackward => Self::BigWordBackward,
            CopyModeKeyDto::BigWordEnd => Self::BigWordEnd,
            CopyModeKeyDto::ViewportTop => Self::ViewportTop,
            CopyModeKeyDto::ViewportMiddle => Self::ViewportMiddle,
            CopyModeKeyDto::ViewportBottom => Self::ViewportBottom,
            CopyModeKeyDto::PendingG => Self::PendingG,
            CopyModeKeyDto::BottomOrLine => Self::BottomOrLine,
            CopyModeKeyDto::HalfPageUp => Self::HalfPageUp,
            CopyModeKeyDto::HalfPageDown => Self::HalfPageDown,
            CopyModeKeyDto::PageUp => Self::PageUp,
            CopyModeKeyDto::PageDown => Self::PageDown,
            CopyModeKeyDto::Digit(d) => Self::Digit(d),
            CopyModeKeyDto::ToggleVisualChar => Self::ToggleVisualChar,
            CopyModeKeyDto::ToggleVisualLine => Self::ToggleVisualLine,
            CopyModeKeyDto::ToggleVisualBlock => Self::ToggleVisualBlock,
            CopyModeKeyDto::SwapAnchor => Self::SwapAnchor,
            CopyModeKeyDto::Yank => Self::Yank,
            CopyModeKeyDto::ConfirmYank => Self::ConfirmYank,
            CopyModeKeyDto::Escape => Self::Escape,
            CopyModeKeyDto::Exit => Self::Exit,
        }
    }
}

/// Vi / Copy mode lifecycle and key actions sent over IPC.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum CopyModeActionDto {
    Enter,
    Exit,
    Key(CopyModeKeyDto),
}

/// Single-session terminal actions sent over IPC.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum SessionActionDto {
    CopySelection,
    Scroll(ScrollActionDto),
    PreviousPrompt,
    NextPrompt,
    PreviousFailedCommand,
    NextFailedCommand,
    CopyCommandOutput,
    OpenOutputInEditor,
    ClearScrollback,
    ResetTerminal,
    CopyMode(CopyModeActionDto),
}

/// Scrollback commands sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ScrollActionDto {
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// Search navigation step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum SearchStepDto {
    Next,
    Previous,
}

/// Case-sensitivity and regex options for scrollback search.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct SearchOptionsDto {
    pub case_sensitive: bool,
    pub regex: bool,
}

impl Default for SearchOptionsDto {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            regex: false,
        }
    }
}

/// Target scope for cooperative scrollback search.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Encode, Decode)]
pub enum SearchScopeDto {
    #[default]
    CurrentPane,
    CurrentTab,
    AllTabs,
}

/// Structured status/error reported for the active search query.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Encode, Decode)]
pub enum SearchStatusDto {
    #[default]
    Idle,
    Searching,
    Complete,
    Partial,
    InvalidRegex,
    RegexTooLarge,
    TooLong,
}

/// Projected match highlight spans for one session.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct SessionSearchSpansDto {
    pub session_id: SessionIdDto,
    pub spans: Vec<(u64, usize, usize)>,
}

/// Transactional pane resize entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct PaneResizeDto {
    pub session_id: SessionIdDto,
    pub rows: usize,
    pub cols: usize,
}

/// Client-observed physical geometry and font metrics used for server-side pointer hit-testing.
#[derive(Clone, Copy, Debug, PartialEq, Encode, Decode)]
pub struct PaneGeometryDto {
    pub session_id: SessionIdDto,
    pub allocation_origin: (f32, f32),
    pub allocation_size: (u32, u32),
    pub surface_size: (u32, u32),
    pub scale_factor: f32,
    pub cell_width: f32,
    pub line_height: f32,
    pub ascent: f32,
    pub underline_position: f32,
    pub underline_thickness: f32,
    pub strikethrough_position: f32,
    pub strikethrough_thickness: f32,
}

impl PaneGeometryDto {
    /// Packs `RenderTarget` and `TextMetrics` for `session_id` into the wire DTO.
    pub fn from_render_geometry(
        session_id: SessionIdDto,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> Self {
        Self {
            session_id,
            allocation_origin: target.allocation_origin,
            allocation_size: target.allocation_size,
            surface_size: target.surface_size,
            scale_factor: target.scale_factor,
            cell_width: metrics.cell_width,
            line_height: metrics.line_height,
            ascent: metrics.ascent,
            underline_position: metrics.underline_position,
            underline_thickness: metrics.underline_thickness,
            strikethrough_position: metrics.strikethrough_position,
            strikethrough_thickness: metrics.strikethrough_thickness,
        }
    }

    pub fn render_target(&self) -> RenderTarget {
        RenderTarget::new_with_scale(
            self.allocation_origin,
            self.allocation_size,
            self.surface_size,
            self.scale_factor,
        )
    }

    pub fn text_metrics(&self) -> TextMetrics {
        TextMetrics {
            cell_width: self.cell_width,
            line_height: self.line_height,
            ascent: self.ascent,
            underline_position: self.underline_position,
            underline_thickness: self.underline_thickness,
            strikethrough_position: self.strikethrough_position,
            strikethrough_thickness: self.strikethrough_thickness,
        }
    }
}

impl From<&PaneGeometryDto> for RenderTarget {
    fn from(dto: &PaneGeometryDto) -> Self {
        dto.render_target()
    }
}

impl From<&PaneGeometryDto> for TextMetrics {
    fn from(dto: &PaneGeometryDto) -> Self {
        dto.text_metrics()
    }
}

impl From<PaneGeometryDto> for (RenderTarget, TextMetrics) {
    fn from(dto: PaneGeometryDto) -> Self {
        (dto.render_target(), dto.text_metrics())
    }
}

/// Release channel selected by the built-in auto-updater.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum UpdateChannelDto {
    Stable,
    Nightly,
}

/// Installed package format reported in update confirmation overlays.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum UpdatePackageKindDto {
    MsiPerUser,
    MsiPerMachine,
    PortableZip,
}

/// Compact summary of an available update or channel transition.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct UpdateSummaryDto {
    pub current_display_version: String,
    pub current_channel: Option<UpdateChannelDto>,
    pub target_display_version: String,
    pub target_version: String,
    pub target_channel: UpdateChannelDto,
    pub is_channel_switch: bool,
    pub is_msi_downgrade: bool,
}

/// Full confirmation payload shown in Harbor's unified in-window overlay before downloading/applying.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct UpdateConfirmationDto {
    pub generation: u64,
    pub summary: UpdateSummaryDto,
    pub package_kind: UpdatePackageKindDto,
    pub package_name: String,
    pub package_size: u64,
    pub expected_sha256: String,
    pub active_session_count: usize,
    pub restore_session_enabled: bool,
    /// Present when `config.toml` explicitly pins a channel opposite to `summary.target_channel`.
    pub config_pinned_channel: Option<UpdateChannelDto>,
}

/// Messages sent from `harbor.exe` to `harbor-server.exe`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum ClientMessage {
    Detach,
    QuitServer,
    TerminalInput {
        session_id: SessionIdDto,
        event: TerminalEvent,
    },
    PasteText {
        session_id: SessionIdDto,
        text: String,
    },
    DropPaths {
        pane_id: PaneIdDto,
        paths: Vec<String>,
    },
    PasteImagePath {
        session_id: SessionIdDto,
        path: String,
    },
    ResizePanes(Vec<PaneResizeDto>),
    AcknowledgeUpdate {
        session_id: SessionIdDto,
        update_id: u64,
    },
    RequestFullSync {
        session_id: SessionIdDto,
    },
    TabAction(TabActionDto),
    PaneAction(PaneActionDto),
    ScratchpadAction(ScratchpadActionDto),
    SessionAction {
        session_id: SessionIdDto,
        action: SessionActionDto,
    },
    LaunchProfile {
        profile_id: String,
        in_new_tab: bool,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
    },
    SearchQuery {
        session_id: SessionIdDto,
        query: Option<String>,
        options: SearchOptionsDto,
        scope: SearchScopeDto,
        step: Option<SearchStepDto>,
    },
    ReloadConfiguration,
    SetBackdropAvailable(bool),
    Ping {
        seq: u64,
    },
    SetPaneGeometry(Vec<PaneGeometryDto>),
    RequestImageData {
        session_id: SessionIdDto,
        image_id: u32,
        image_revision: u64,
    },
    CaptureQuickSave {
        session_id: SessionIdDto,
    },
    RefreshQuickSaveBaseline,
    CommitQuickSave {
        generation: u64,
        profile: SessionProfile,
    },
    CancelQuickSave,
    GroupAction(GroupActionDto),
    SetWindowFocused(bool),
    NextAttentionPane,
    RequestPendingResumes,
    ResumeRecord {
        record_id: u64,
    },
    ResumeAllRecords,
    DiscardResumeRecord {
        record_id: u64,
    },
    DiscardAllResumeRecords,
    CheckForUpdates,
    SwitchUpdateChannel {
        channel: UpdateChannelDto,
    },
    RequestInstallUpdate,
    RespondUpdateConfirmation {
        generation: u64,
        confirmed: bool,
    },
}

/// Token-free, display-escaped summary of a persisted OSC 7577 resume record.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct PendingResumeRecordDto {
    pub id: u64,
    pub escaped_command: String,
    pub program: String,
    pub arg_count: usize,
    pub cwd: Option<String>,
    pub report_time: u64,
    pub suspected_credentials: bool,
    pub warning: Option<String>,
}

/// Captured session draft sent from `harbor-server.exe` to populate the Quick Save overlay.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct QuickSaveDraftDto {
    pub session_id: SessionIdDto,
    pub launch: ShellSettings,
    pub project: Option<ProjectRecipe>,
}

/// Host-side effects forwarded from `harbor-server.exe` to `harbor.exe`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum HostEffectDto {
    SetClipboard(String),
    OpenHyperlink(String),
    SetWindowTitle(String),
    Notice { is_error: bool, message: String },
    UpdateNotice { is_error: bool, message: String },
    TerminalNotification { title: Option<String>, body: String },
    OpenInExternalEditor { text: String },
}

/// Serializable subset of `harbor_config::Settings` needed by the frontend UI.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct ConfigUpdateDto {
    pub font: FontSettings,
    pub palette: Palette,
    pub cursor: CursorSettings,
    pub gpu: GpuSettings,
    pub appearance: AppearanceSettings,
    pub raw_keybindings: RawKeybindings,
    pub profiles: BTreeMap<ProfileId, SessionProfile>,
    pub paste_image_path: bool,
    pub editor: Option<EditorSettings>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Bounds-checked RGBA8 image payload transferred in `ServerMessage::TerminalImageData`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RgbaImagePayload {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Messages sent from `harbor-server.exe` to `harbor.exe`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum ServerMessage {
    WorkspaceSnapshot {
        topology: WorkspaceTopologyDto,
        sessions: Vec<SessionSnapshotDto>,
        config: ConfigUpdateDto,
    },
    WorkspaceTopologyChanged(WorkspaceTopologyDto),
    TerminalUpdate {
        session_id: SessionIdDto,
        update_id: u64,
        projection: TerminalProjectionDto,
    },
    HostEffect(HostEffectDto),
    FocusWindow,
    LastTabClosed,
    ServerQuitting,
    ConfigReloaded(ConfigUpdateDto),
    SearchMatches {
        session_id: SessionIdDto,
        status: SearchStatusDto,
        active_session_id: Option<SessionIdDto>,
        active_index: Option<usize>,
        total: usize,
        session_spans: Vec<SessionSearchSpansDto>,
    },
    Pong {
        seq: u64,
    },
    TerminalImageData {
        session_id: SessionIdDto,
        image_id: u32,
        image_revision: u64,
        image: RgbaImagePayload,
    },
    TerminalImageEvict {
        session_id: SessionIdDto,
        image_ids: Vec<u32>,
    },
    QuickSaveCaptured {
        result: Result<QuickSaveDraftDto, String>,
    },
    QuickSaveFinished {
        generation: u64,
        result: Result<(), String>,
    },
    PendingResumes {
        records: Vec<PendingResumeRecordDto>,
        open_overlay: bool,
    },
    UpdateStatusChanged {
        available: Option<UpdateSummaryDto>,
        busy: bool,
    },
    UpdateConfirmationRequested(UpdateConfirmationDto),
}
