//! Serializable IPC protocol messages bridging `harbor-server` and `harbor`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use harbor_config::{
    AppearanceSettings, Color, Palette, ProfileId, ProjectRecipe, RawKeybindings, SessionProfile,
    ShellSettings,
};
use harbor_terminal::graphics::{ImagePlacementDescriptor, PlacementZBand};
use harbor_terminal::{
    Cell, CellAttrs, CommandStatus, CursorShape, DirtyRange, FrameDemand, HyperlinkId, InputModes,
    Preedit, ProgramStatusKind, ProgressState, SelectionBounds, SnapshotCells, TerminalAppearance,
    TerminalEvent, TerminalProjection, TerminalSnapshot, TextUnitOverflow, UpdateDamage,
};

use crate::IpcError;

/// Connection intent presented in `ClientHello`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectMode {
    Attach,
    FocusOnly,
    ProbeStatus,
    RequestQuit,
}

/// Initial client handshake frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientHello {
    pub protocol_version: u32,
    pub client_pid: u32,
    pub mode: ConnectMode,
}

/// Live server status returned for `ConnectMode::ProbeStatus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServerStatusDto {
    pub server_pid: u32,
    pub tab_count: usize,
    pub attached: bool,
    pub portable: bool,
}

/// Result of the server's handshake validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandshakeOutcome {
    Accepted,
    VersionMismatch { server_version: u32 },
    FocusedExisting,
    AlreadyAttached,
    Status(ServerStatusDto),
    Quitting,
}

/// Initial server handshake reply frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServerHello {
    pub protocol_version: u32,
    pub server_pid: u32,
    pub outcome: HandshakeOutcome,
}

/// Stable workspace (tab) identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TabIdDto(pub u64);

/// Stable pane identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PaneIdDto(pub u64);

/// Stable terminal session identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionIdDto(pub u64);

/// Stable tab group identity on the wire.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct GroupIdDto(pub u64);

/// Wire summary of a single vertical tab group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabGroupDto {
    pub id: GroupIdDto,
    pub name: String,
    pub default_directory: Option<String>,
    pub collapsed: bool,
    pub persistent: bool,
}

/// Top-level entry in the vertical tab rail order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailItemDto {
    Tab(TabIdDto),
    Group(GroupIdDto),
}

/// Split axis mirroring `harbor_widget::SplitAxis`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SplitAxisDto {
    Horizontal,
    Vertical,
}

/// Recursive binary pane split tree.
#[derive(Clone, Debug, PartialEq)]
pub enum PaneNodeDto {
    Leaf {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    },
    Split {
        axis: SplitAxisDto,
        ratio: f32,
        first: Box<PaneNodeDto>,
        second: Box<PaneNodeDto>,
    },
}

/// Latest primary-buffer OSC 133 command status for a tab's focused session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandStatusDto {
    Running,
    Finished(Option<i32>),
}

impl From<CommandStatus> for CommandStatusDto {
    fn from(status: CommandStatus) -> Self {
        match status {
            CommandStatus::Running => Self::Running,
            CommandStatus::Finished(code) => Self::Finished(code),
        }
    }
}

impl From<CommandStatusDto> for CommandStatus {
    fn from(status: CommandStatusDto) -> Self {
        match status {
            CommandStatusDto::Running => Self::Running,
            CommandStatusDto::Finished(code) => Self::Finished(code),
        }
    }
}

/// Wire representation of `OSC 9;4` progress state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProgressStateDto {
    #[default]
    Hidden,
    Normal(Option<u8>),
    Error(Option<u8>),
    Indeterminate,
    Paused(Option<u8>),
}

impl From<ProgressState> for ProgressStateDto {
    fn from(state: ProgressState) -> Self {
        match state {
            ProgressState::Hidden => Self::Hidden,
            ProgressState::Normal(pct) => Self::Normal(pct),
            ProgressState::Error(pct) => Self::Error(pct),
            ProgressState::Indeterminate => Self::Indeterminate,
            ProgressState::Paused(pct) => Self::Paused(pct),
        }
    }
}

impl From<ProgressStateDto> for ProgressState {
    fn from(state: ProgressStateDto) -> Self {
        match state {
            ProgressStateDto::Hidden => Self::Hidden,
            ProgressStateDto::Normal(pct) => Self::Normal(pct),
            ProgressStateDto::Error(pct) => Self::Error(pct),
            ProgressStateDto::Indeterminate => Self::Indeterminate,
            ProgressStateDto::Paused(pct) => Self::Paused(pct),
        }
    }
}

/// Wire representation of strict-allowlist `OSC 7501` program status kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStatusKindDto {
    Running,
    WaitingInput,
    Idle,
    Error,
}

impl ProgramStatusKindDto {
    pub const fn severity(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Running => 1,
            Self::Error => 2,
            Self::WaitingInput => 3,
        }
    }

    pub const fn merge_active(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        let a = match a {
            Some(Self::Idle) | None => None,
            Some(kind) => Some(kind),
        };
        let b = match b {
            Some(Self::Idle) | None => None,
            Some(kind) => Some(kind),
        };
        match (a, b) {
            (None, other) | (other, None) => other,
            (Some(x), Some(y)) => {
                if y.severity() > x.severity() {
                    Some(y)
                } else {
                    Some(x)
                }
            }
        }
    }
}

impl From<ProgramStatusKind> for ProgramStatusKindDto {
    fn from(kind: ProgramStatusKind) -> Self {
        match kind {
            ProgramStatusKind::Running => Self::Running,
            ProgramStatusKind::WaitingInput => Self::WaitingInput,
            ProgramStatusKind::Idle => Self::Idle,
            ProgramStatusKind::Error => Self::Error,
        }
    }
}

impl From<ProgramStatusKindDto> for ProgramStatusKind {
    fn from(kind: ProgramStatusKindDto) -> Self {
        match kind {
            ProgramStatusKindDto::Running => Self::Running,
            ProgramStatusKindDto::WaitingInput => Self::WaitingInput,
            ProgramStatusKindDto::Idle => Self::Idle,
            ProgramStatusKindDto::Error => Self::Error,
        }
    }
}

/// Wire summary of a single workspace tab.
#[derive(Clone, Debug, PartialEq)]
pub struct TabSummaryDto {
    pub id: TabIdDto,
    pub group_id: Option<GroupIdDto>,
    pub title: String,
    pub focused_pane: PaneIdDto,
    pub maximized_pane: Option<PaneIdDto>,
    pub unread: bool,
    pub command_status: Option<CommandStatusDto>,
    pub progress: ProgressStateDto,
    pub program_status: Option<ProgramStatusKindDto>,
    pub needs_attention: bool,
    /// Whether input is broadcast across all panes in this tab.
    pub broadcast_input: bool,
    pub tree: PaneNodeDto,
}

/// Full workspace topology snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceTopologyDto {
    pub groups: Vec<TabGroupDto>,
    pub rail_order: Vec<RailItemDto>,
    pub tabs: Vec<TabSummaryDto>,
    pub active_tab: Option<TabIdDto>,
}

/// Wire representation of one terminal grid cell.
#[derive(Clone, Debug, Eq, PartialEq)]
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirtyCellRunDto {
    pub row: usize,
    pub start_col: usize,
    pub cells: Vec<CellDto>,
}

/// Either a complete visible grid or only the damaged cell runs since the last acknowledged update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionCellsDto {
    Full(Vec<CellDto>),
    Delta(Vec<DirtyCellRunDto>),
}

/// Wire z-order band mirroring `harbor_terminal::graphics::PlacementZBand`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementZBandDto {
    BelowText,
    AboveText,
}

impl From<PlacementZBand> for PlacementZBandDto {
    fn from(band: PlacementZBand) -> Self {
        match band {
            PlacementZBand::BelowText => Self::BelowText,
            PlacementZBand::AboveText => Self::AboveText,
        }
    }
}

impl From<PlacementZBandDto> for PlacementZBand {
    fn from(band: PlacementZBandDto) -> Self {
        match band {
            PlacementZBandDto::BelowText => Self::BelowText,
            PlacementZBandDto::AboveText => Self::AboveText,
        }
    }
}

/// Lightweight wire descriptor for a visible Kitty image placement (no RGBA pixels).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImagePlacementDescriptorDto {
    pub image_id: u32,
    pub image_revision: u64,
    pub placement_id: u32,
    pub placement_order: u64,
    pub z_index: i32,
    pub z_band: PlacementZBandDto,
    pub row: i32,
    pub col: i32,
    pub cols: u32,
    pub rows: u32,
    pub cell_x_offset: u32,
    pub cell_y_offset: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_width: u32,
    pub src_height: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub clip_row_start: u32,
    pub clip_row_end: u32,
    pub clip_col_start: u32,
    pub clip_col_end: u32,
}

impl From<&ImagePlacementDescriptor> for ImagePlacementDescriptorDto {
    fn from(desc: &ImagePlacementDescriptor) -> Self {
        Self {
            image_id: desc.image_id,
            image_revision: desc.image_revision,
            placement_id: desc.placement_id,
            placement_order: desc.placement_order,
            z_index: desc.z_index,
            z_band: desc.z_band.into(),
            row: desc.row,
            col: desc.col,
            cols: desc.cols,
            rows: desc.rows,
            cell_x_offset: desc.cell_x_offset,
            cell_y_offset: desc.cell_y_offset,
            src_x: desc.src_x,
            src_y: desc.src_y,
            src_width: desc.src_width,
            src_height: desc.src_height,
            image_width: desc.image_width,
            image_height: desc.image_height,
            clip_row_start: desc.clip_row_start,
            clip_row_end: desc.clip_row_end,
            clip_col_start: desc.clip_col_start,
            clip_col_end: desc.clip_col_end,
        }
    }
}

impl From<ImagePlacementDescriptorDto> for ImagePlacementDescriptor {
    fn from(dto: ImagePlacementDescriptorDto) -> Self {
        Self {
            image_id: dto.image_id,
            image_revision: dto.image_revision,
            placement_id: dto.placement_id,
            placement_order: dto.placement_order,
            z_index: dto.z_index,
            z_band: dto.z_band.into(),
            row: dto.row,
            col: dto.col,
            cols: dto.cols,
            rows: dto.rows,
            cell_x_offset: dto.cell_x_offset,
            cell_y_offset: dto.cell_y_offset,
            src_x: dto.src_x,
            src_y: dto.src_y,
            src_width: dto.src_width,
            src_height: dto.src_height,
            image_width: dto.image_width,
            image_height: dto.image_height,
            clip_row_start: dto.clip_row_start,
            clip_row_end: dto.clip_row_end,
            clip_col_start: dto.clip_col_start,
            clip_col_end: dto.clip_col_end,
        }
    }
}

/// Serializable snapshot or incremental delta of a `TerminalProjection`.
#[derive(Clone, Debug, PartialEq)]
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
    pub image_placements: Vec<ImagePlacementDescriptorDto>,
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
            image_placements: projection
                .image_placements
                .iter()
                .map(ImagePlacementDescriptorDto::from)
                .collect(),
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
            image_placements: self
                .image_placements
                .into_iter()
                .map(Into::into)
                .collect::<Vec<_>>()
                .into(),
            image_inventory_revision: self.image_inventory_revision,
        };
        Ok((projection, self.blink_visible))
    }
}

/// Initial session payload delivered in `ServerMessage::WorkspaceSnapshot`.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSnapshotDto {
    pub session_id: SessionIdDto,
    pub update_id: u64,
    pub projection: TerminalProjectionDto,
}

/// Tab control actions sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabActionDto {
    New,
    NewInGroup(GroupIdDto),
    Close(TabIdDto),
    CloseActive,
    Activate(TabIdDto),
    Next,
    Previous,
    Numeric(u8),
}

/// Tab group lifecycle and membership actions sent by the frontend.
#[derive(Clone, Debug, Eq, PartialEq)]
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SplitBranchDto {
    First,
    Second,
}

/// Cardinal direction for spatial pane focus and divider resizing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneDirectionDto {
    Left,
    Right,
    Up,
    Down,
}

/// Pane control actions sent by the frontend.
#[derive(Clone, Debug, PartialEq)]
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
}

/// Scrollback commands sent by the frontend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScrollActionDto {
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// Search navigation step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchStepDto {
    Next,
    Previous,
}

/// Case-sensitivity and regex options for scrollback search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchScopeDto {
    #[default]
    CurrentPane,
    CurrentTab,
    AllTabs,
}

/// Structured status/error reported for the active search query.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSearchSpansDto {
    pub session_id: SessionIdDto,
    pub spans: Vec<(u64, usize, usize)>,
}

/// Transactional pane resize entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaneResizeDto {
    pub session_id: SessionIdDto,
    pub rows: usize,
    pub cols: usize,
}

/// Client-observed physical geometry and font metrics used for server-side pointer hit-testing.
#[derive(Clone, Copy, Debug, PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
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
}

/// Captured session draft sent from `harbor-server.exe` to populate the Quick Save overlay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuickSaveDraftDto {
    pub session_id: SessionIdDto,
    pub launch: ShellSettings,
    pub project: Option<ProjectRecipe>,
}

/// Host-side effects forwarded from `harbor-server.exe` to `harbor.exe`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostEffectDto {
    SetClipboard(String),
    OpenHyperlink(String),
    SetWindowTitle(String),
    Notice { is_error: bool, message: String },
    TerminalNotification { title: Option<String>, body: String },
}

/// Serializable subset of `harbor_config::Settings` needed by the frontend UI.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigUpdateDto {
    pub font_family: Option<String>,
    pub font_size: f32,
    pub palette: Palette,
    pub appearance: AppearanceSettings,
    pub raw_keybindings: RawKeybindings,
    pub profiles: BTreeMap<ProfileId, SessionProfile>,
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
#[derive(Clone, Debug, PartialEq)]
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
}
