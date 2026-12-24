//! Serializable IPC protocol messages bridging `harbor-server` and `harbor`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use harbor_config::{
    AppearanceSettings, Color, Palette, ProfileId, ProjectRecipe, RawKeybindings, SessionProfile,
    ShellSettings,
};
use harbor_ipc_macros::{Decode, Encode};
use harbor_terminal::graphics::ImagePlacementDescriptor;
use harbor_terminal::{
    Cell, CellAttrs, CommandStatus, CursorShape, DirtyRange, FrameDemand, HyperlinkId, InputModes,
    Preedit, ProgramStatusKind, ProgressState, SelectionBounds, SnapshotCells, TerminalAppearance,
    TerminalEvent, TerminalProjection, TerminalSnapshot, TextUnitOverflow, UpdateDamage,
};

use crate::IpcError;

/// Connection intent presented in `ClientHello`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ConnectMode {
    Attach,
    FocusOnly,
    ProbeStatus,
    RequestQuit,
    Control,
}

/// Initial client handshake frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ClientHello {
    pub protocol_version: u32,
    pub client_pid: u32,
    pub mode: ConnectMode,
}

/// Live server status returned for `ConnectMode::ProbeStatus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ServerStatusDto {
    pub server_pid: u32,
    pub tab_count: usize,
    pub attached: bool,
    pub portable: bool,
}

/// Result of the server's handshake validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum HandshakeOutcome {
    Accepted,
    VersionMismatch { server_version: u32 },
    FocusedExisting,
    AlreadyAttached,
    Status(ServerStatusDto),
    Quitting,
}

/// Initial server handshake reply frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ServerHello {
    pub protocol_version: u32,
    pub server_pid: u32,
    pub outcome: HandshakeOutcome,
}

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

/// Wire representation of one terminal grid cell.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct CellDto {
    pub ch: char,
    pub suffix: String,
    pub overflow_tail_is_zwj: Option<bool>,
    pub width: u8,
    pub isolated_mark: bool,
    pub wide_continuation: bool,
    pub fg: Color,
    pub bg: Color,
    pub attrs: u16,
    pub underline_color: Color,
    pub protected: bool,
    pub hyperlink: Option<u32>,
}

impl CellDto {
    pub fn from_cell(cell: &Cell) -> Self {
        Self {
            ch: cell.ch,
            suffix: cell.suffix().to_owned(),
            overflow_tail_is_zwj: cell.text_overflow().tail_is_zwj(),
            width: cell.width,
            isolated_mark: cell.isolated_mark,
            wide_continuation: cell.wide_continuation,
            fg: cell.fg,
            bg: cell.bg,
            attrs: cell.attrs.raw(),
            underline_color: cell.underline_color(),
            protected: cell.protected,
            hyperlink: cell.hyperlink().map(HyperlinkId::get),
        }
    }

    pub fn into_cell(self) -> Cell {
        let extra = harbor_terminal::CellExtra {
            suffix: self.suffix,
            text_overflow: TextUnitOverflow::from_tail_is_zwj(self.overflow_tail_is_zwj),
            underline_color: self.underline_color,
            hyperlink: self.hyperlink.and_then(HyperlinkId::from_u32),
        }
        .into_option();
        Cell {
            ch: self.ch,
            width: self.width,
            isolated_mark: self.isolated_mark,
            wide_continuation: self.wide_continuation,
            fg: self.fg,
            bg: self.bg,
            attrs: CellAttrs::from_raw(self.attrs),
            protected: self.protected,
            extra,
        }
    }
}

/// Contiguous run of dirty cells within one visible terminal row.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct DirtyCellRunDto {
    pub row: usize,
    pub start_col: usize,
    pub cells: Vec<CellDto>,
}

/// Either a complete visible grid or only the damaged cell runs since the last acknowledged update.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ProjectionCellsDto {
    Full(Vec<CellDto>),
    Delta(Vec<DirtyCellRunDto>),
}

/// Serializable snapshot or incremental delta of a `TerminalProjection`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct TerminalProjectionDto {
    pub rows: usize,
    pub cols: usize,
    pub cells: ProjectionCellsDto,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    pub cursor_blink: bool,
    pub cursor_shape: CursorShape,
    pub scroll_count: usize,
    pub view_offset: usize,
    pub history_start: u64,
    pub wrapped: Vec<bool>,
    pub is_alt: bool,
    pub input_modes: InputModes,
    pub dirty_ranges: Vec<DirtyRange>,
    pub selection: Option<SelectionBounds>,
    pub preedit: Option<Preedit>,
    pub palette: Palette,
    pub backdrop_available: bool,
    pub redraw_now: bool,
    pub deadline_after_ms: Option<u64>,
    pub ordinary_present_eligible: bool,
    pub blink_visible: bool,
    pub image_placements: Vec<ImagePlacementDescriptor>,
    pub image_inventory_revision: u64,
}

impl TerminalProjectionDto {
    /// Converts an engine `TerminalProjection` into a wire DTO (full or incremental delta).
    pub fn from_projection(
        projection: &TerminalProjection,
        blink_visible: bool,
        now: Instant,
    ) -> Self {
        let snap = &projection.snapshot;
        let cells = match &projection.damage {
            UpdateDamage::FullUpload => {
                let mut cells = Vec::with_capacity(snap.cells.len());
                cells.extend(snap.cells.iter().map(CellDto::from_cell));
                ProjectionCellsDto::Full(cells)
            }
            UpdateDamage::Ranges(ranges) => {
                let mut runs = Vec::with_capacity(ranges.len());
                for range in ranges {
                    if range.row >= snap.rows || range.start_col >= range.end_col {
                        continue;
                    }
                    let end = range.end_col.min(snap.cols);
                    let row_cells = snap.row(range.row);
                    let cells = row_cells[range.start_col..end]
                        .iter()
                        .map(CellDto::from_cell)
                        .collect();
                    runs.push(DirtyCellRunDto {
                        row: range.row,
                        start_col: range.start_col,
                        cells,
                    });
                }
                ProjectionCellsDto::Delta(runs)
            }
        };
        let deadline_after_ms = projection.frame_demand.deadline.map(|deadline| {
            deadline
                .saturating_duration_since(now)
                .as_millis()
                .min(u128::from(u64::MAX)) as u64
        });
        Self {
            rows: snap.rows,
            cols: snap.cols,
            cells,
            cursor_x: snap.cursor_x,
            cursor_y: snap.cursor_y,
            cursor_visible: snap.cursor_visible,
            cursor_blink: snap.cursor_blink,
            cursor_shape: snap.cursor_shape,
            scroll_count: snap.scroll_count,
            view_offset: snap.view_offset,
            history_start: snap.history_start,
            wrapped: snap.wrapped.clone(),
            is_alt: snap.is_alt,
            input_modes: snap.input_modes,
            dirty_ranges: match &projection.damage {
                UpdateDamage::FullUpload => Vec::new(),
                UpdateDamage::Ranges(ranges) => ranges.clone(),
            },
            selection: projection.selection,
            preedit: projection.preedit.clone(),
            palette: projection.appearance.palette(),
            backdrop_available: projection.backdrop_available,
            redraw_now: projection.frame_demand.redraw_now,
            deadline_after_ms,
            ordinary_present_eligible: projection.frame_demand.ordinary_present_eligible,
            blink_visible,
            image_placements: projection.image_placements.to_vec(),
            image_inventory_revision: projection.image_inventory_revision,
        }
    }

    /// Reconstructs a `TerminalProjection` (and `blink_visible`) on the client by either
    /// building a full grid or patching `previous`.
    pub fn into_projection(
        self,
        previous: Option<&TerminalSnapshot>,
        now: Instant,
    ) -> Result<(TerminalProjection, bool), IpcError> {
        let (cells, damage) = match self.cells {
            ProjectionCellsDto::Full(raw_cells) => {
                let expected = self.rows.saturating_mul(self.cols);
                if raw_cells.len() != expected {
                    return Err(IpcError::Codec(format!(
                        "full projection cell count {} does not match {}x{}",
                        raw_cells.len(),
                        self.rows,
                        self.cols
                    )));
                }
                (
                    SnapshotCells::map_grid(raw_cells, self.cols, CellDto::into_cell),
                    UpdateDamage::FullUpload,
                )
            }
            ProjectionCellsDto::Delta(runs) => {
                let Some(prev) = previous else {
                    return Err(IpcError::Codec(
                        "received incremental delta without a prior full snapshot".to_owned(),
                    ));
                };
                if prev.rows != self.rows || prev.cols != self.cols {
                    return Err(IpcError::Codec(format!(
                        "delta dimensions {}x{} do not match prior snapshot {}x{}",
                        self.rows, self.cols, prev.rows, prev.cols
                    )));
                }
                let mut patched = prev.cells.clone();
                for run in runs {
                    if run.row >= self.rows || run.start_col + run.cells.len() > self.cols {
                        return Err(IpcError::Codec(
                            "dirty cell run exceeds snapshot bounds".to_owned(),
                        ));
                    }
                    let row_slice = patched.row_mut(run.row, self.cols);
                    for (offset, cell) in run.cells.into_iter().enumerate() {
                        row_slice[run.start_col + offset] = cell.into_cell();
                    }
                }
                (patched, UpdateDamage::Ranges(self.dirty_ranges.clone()))
            }
        };

        let snapshot = Arc::new(TerminalSnapshot {
            rows: self.rows,
            cols: self.cols,
            cells,
            cursor_x: self.cursor_x,
            cursor_y: self.cursor_y,
            cursor_visible: self.cursor_visible,
            cursor_blink: self.cursor_blink,
            cursor_shape: self.cursor_shape,
            scroll_count: self.scroll_count,
            view_offset: self.view_offset,
            history_start: self.history_start,
            wrapped: self.wrapped,
            is_alt: self.is_alt,
            input_modes: self.input_modes,
            dirty_ranges: self.dirty_ranges,
        });

        let projection = TerminalProjection {
            snapshot,
            damage,
            selection: self.selection,
            preedit: self.preedit,
            appearance: TerminalAppearance::from_palette(self.palette),
            backdrop_available: self.backdrop_available,
            frame_demand: FrameDemand {
                redraw_now: self.redraw_now,
                deadline: self
                    .deadline_after_ms
                    .map(|ms| now + Duration::from_millis(ms)),
                ordinary_present_eligible: self.ordinary_present_eligible,
            },
            image_placements: self.image_placements.into(),
            image_inventory_revision: self.image_inventory_revision,
        };
        Ok((projection, self.blink_visible))
    }
}

/// Initial session payload delivered in `ServerMessage::WorkspaceSnapshot`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct SessionSnapshotDto {
    pub session_id: SessionIdDto,
    pub update_id: u64,
    pub projection: TerminalProjectionDto,
}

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
    ResizeDirection(PaneDirectionDto),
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
}

/// Floating scratchpad lifecycle actions sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ScratchpadActionDto {
    EnsureOpen,
    Close,
    PromoteToTab,
    ClearAttention,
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
    LaunchProfile {
        profile_id: String,
        in_new_tab: bool,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
    },
    CopySelection {
        session_id: SessionIdDto,
    },
    ScrollAction {
        session_id: SessionIdDto,
        action: ScrollActionDto,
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
    PreviousPrompt {
        session_id: SessionIdDto,
    },
    NextPrompt {
        session_id: SessionIdDto,
    },
    CopyCommandOutput {
        session_id: SessionIdDto,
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
    ClearScrollback {
        session_id: SessionIdDto,
    },
    ResetTerminal {
        session_id: SessionIdDto,
    },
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
    TerminalNotification { title: Option<String>, body: String },
}

/// Serializable subset of `harbor_config::Settings` needed by the frontend UI.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct ConfigUpdateDto {
    pub font_family: Option<String>,
    pub font_size: f32,
    pub palette: Palette,
    pub appearance: AppearanceSettings,
    pub raw_keybindings: RawKeybindings,
    pub profiles: BTreeMap<ProfileId, SessionProfile>,
    pub paste_image_path: bool,
    pub diagnostics: Vec<(bool, String)>,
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
}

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

/// Identifiers of a newly created tab or split pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlSpawnResult {
    pub tab_id: TabIdDto,
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
}

/// Plain-text capture payload returned by `ctl capture`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlCapturePayload {
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
    pub mode: ControlCaptureMode,
    pub text: String,
}

/// Resulting active tab/pane identifiers returned by `ctl focus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ControlFocusResult {
    pub tab_id: TabIdDto,
    pub pane_id: PaneIdDto,
    pub session_id: SessionIdDto,
}

/// One-shot control-plane response returned over `ConnectMode::Control`.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ControlResponse {
    Ls(ControlLsPayload),
    New(ControlSpawnResult),
    Split(ControlSpawnResult),
    Sent {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    },
    Capture(ControlCapturePayload),
    Focused(ControlFocusResult),
    Error {
        message: String,
    },
}

#[cfg(test)]
mod resume_tests {
    use super::*;
    use crate::codec::{read_message, write_message};

    #[test]
    fn ipc_v18_resume_and_targeted_pane_messages_round_trip() {
        assert_eq!(crate::PROTOCOL_VERSION, 19);
        let targeted = [
            ClientMessage::PaneAction(PaneActionDto::MaximizePane(PaneIdDto(4))),
            ClientMessage::PaneAction(PaneActionDto::ClosePane(PaneIdDto(5))),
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
    }

    #[test]
    fn ipc_v17_scratchpad_messages_and_topology_round_trip() {
        assert_eq!(crate::PROTOCOL_VERSION, 19);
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
        assert_eq!(crate::PROTOCOL_VERSION, 19);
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
}
