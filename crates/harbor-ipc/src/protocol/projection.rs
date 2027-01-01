//! Terminal cell, projection diff/patch, and initial snapshot wire types.

use std::sync::Arc;
use std::time::{Duration, Instant};

use harbor_config::{Color, Palette};
use harbor_ipc_macros::{Decode, Encode};
use harbor_terminal::graphics::ImagePlacementDescriptor;
use harbor_terminal::input::{InputModes, Preedit};
use harbor_terminal::snapshot::{
    Cell, CellAttrs, CommandDurationStatus, CopyModePendingOperator, CopyModeProjection,
    CopyModeVisualKind, CursorShape, DirtyRange, HyperlinkId, MAX_STICKY_PROMPT_ROWS,
    ScrollbarCommandMark, SelectionBounds, SnapshotCells, StickyPromptHeader, TextUnitOverflow,
    VisibleCommandDuration,
};
use harbor_terminal::{
    FrameDemand, TerminalAppearance, TerminalProjection, TerminalSnapshot, UpdateDamage,
};

use super::topology::SessionIdDto;
use crate::IpcError;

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
        let extra = harbor_terminal::snapshot::CellExtra {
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

/// Wire representation of the bounded (`<= 2` rows) OSC 133 sticky prompt header.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct StickyPromptHeaderDto {
    pub command_id: u64,
    pub start_generation: u64,
    pub cols: usize,
    pub rows: Vec<Vec<CellDto>>,
    pub duration_ms: Option<u64>,
    pub duration_status: Option<CommandDurationStatus>,
}

impl StickyPromptHeaderDto {
    pub fn from_header(header: &StickyPromptHeader) -> Self {
        Self {
            command_id: header.command_id,
            start_generation: header.start_generation,
            cols: header.cols,
            rows: header
                .rows
                .iter()
                .map(|row| row.iter().map(CellDto::from_cell).collect())
                .collect(),
            duration_ms: header.duration_ms,
            duration_status: header.duration_status,
        }
    }

    pub fn into_header(self, expected_cols: usize) -> Result<StickyPromptHeader, IpcError> {
        if self.duration_ms.is_none() && self.duration_status.is_some() {
            return Err(IpcError::Codec(
                "sticky prompt duration_status set without duration_ms".to_owned(),
            ));
        }
        if self.rows.is_empty() || self.rows.len() > MAX_STICKY_PROMPT_ROWS {
            return Err(IpcError::Codec(format!(
                "sticky prompt row count {} outside 1..={MAX_STICKY_PROMPT_ROWS}",
                self.rows.len()
            )));
        }
        if self.cols != expected_cols {
            return Err(IpcError::Codec(format!(
                "sticky prompt cols {} does not match projection cols {expected_cols}",
                self.cols
            )));
        }
        let mut rows = Vec::with_capacity(self.rows.len());
        for (idx, row) in self.rows.into_iter().enumerate() {
            if row.len() != expected_cols {
                return Err(IpcError::Codec(format!(
                    "sticky prompt row {idx} length {} does not match projection cols {expected_cols}",
                    row.len()
                )));
            }
            rows.push(row.into_iter().map(CellDto::into_cell).collect());
        }
        Ok(StickyPromptHeader {
            command_id: self.command_id,
            start_generation: self.start_generation,
            cols: self.cols,
            rows,
            duration_ms: self.duration_ms,
            duration_status: self.duration_status,
        })
    }
}

/// Wire representation of active Vi / Copy mode visual selection sub-mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum CopyModeVisualKindDto {
    Character,
    Line,
    Block,
}

/// Wire representation of pending multi-key operator inside Vi / Copy mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum CopyModePendingOperatorDto {
    G,
    Y,
}

/// Wire representation of projected Vi / Copy mode state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct CopyModeProjectionDto {
    pub visual: Option<CopyModeVisualKindDto>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub pending_count: Option<u32>,
    pub pending_operator: Option<CopyModePendingOperatorDto>,
    pub cursor_line_1based: usize,
    pub total_lines: usize,
}

impl CopyModeProjectionDto {
    pub fn from_projection(cm: CopyModeProjection) -> Self {
        Self {
            visual: cm.visual.map(|v| match v {
                CopyModeVisualKind::Character => CopyModeVisualKindDto::Character,
                CopyModeVisualKind::Line => CopyModeVisualKindDto::Line,
                CopyModeVisualKind::Block => CopyModeVisualKindDto::Block,
            }),
            cursor_col: cm.cursor_col,
            cursor_row: cm.cursor_row,
            pending_count: cm.pending_count,
            pending_operator: cm.pending_operator.map(|op| match op {
                CopyModePendingOperator::G => CopyModePendingOperatorDto::G,
                CopyModePendingOperator::Y => CopyModePendingOperatorDto::Y,
            }),
            cursor_line_1based: cm.cursor_line_1based,
            total_lines: cm.total_lines,
        }
    }

    pub fn into_projection(self) -> CopyModeProjection {
        CopyModeProjection {
            visual: self.visual.map(|v| match v {
                CopyModeVisualKindDto::Character => CopyModeVisualKind::Character,
                CopyModeVisualKindDto::Line => CopyModeVisualKind::Line,
                CopyModeVisualKindDto::Block => CopyModeVisualKind::Block,
            }),
            cursor_col: self.cursor_col,
            cursor_row: self.cursor_row,
            pending_count: self.pending_count,
            pending_operator: self.pending_operator.map(|op| match op {
                CopyModePendingOperatorDto::G => CopyModePendingOperator::G,
                CopyModePendingOperatorDto::Y => CopyModePendingOperator::Y,
            }),
            cursor_line_1based: self.cursor_line_1based,
            total_lines: self.total_lines,
        }
    }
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
    pub scrollbar_marks: Vec<ScrollbarCommandMark>,
    pub command_durations: Vec<VisibleCommandDuration>,
    pub sticky_prompt: Option<StickyPromptHeaderDto>,
    pub copy_mode: Option<CopyModeProjectionDto>,
}

/// Maximum number of primary-buffer OSC 133 scrollbar marks permitted on the wire.
const MAX_SCROLLBAR_MARKS: usize = 256;

/// Maximum number of visible primary-buffer OSC 133 command durations permitted on the wire.
const MAX_COMMAND_DURATIONS: usize = 256;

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
            scrollbar_marks: projection.scrollbar_marks.to_vec(),
            command_durations: projection.command_durations.to_vec(),
            sticky_prompt: projection
                .sticky_prompt
                .as_deref()
                .map(StickyPromptHeaderDto::from_header),
            copy_mode: projection
                .copy_mode
                .map(CopyModeProjectionDto::from_projection),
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

        if self.scrollbar_marks.len() > MAX_SCROLLBAR_MARKS {
            return Err(IpcError::Codec(format!(
                "scrollbar mark count {} exceeds maximum {MAX_SCROLLBAR_MARKS}",
                self.scrollbar_marks.len()
            )));
        }
        if self.command_durations.len() > MAX_COMMAND_DURATIONS {
            return Err(IpcError::Codec(format!(
                "command duration count {} exceeds maximum {MAX_COMMAND_DURATIONS}",
                self.command_durations.len()
            )));
        }
        if let Some(bad) = self.command_durations.iter().find(|d| d.row >= self.rows) {
            return Err(IpcError::Codec(format!(
                "command duration row {} outside projection rows 0..{}",
                bad.row, self.rows
            )));
        }

        let sticky_prompt = self
            .sticky_prompt
            .map(|header| header.into_header(self.cols).map(Arc::new))
            .transpose()?;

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
            scrollbar_marks: self.scrollbar_marks.into(),
            command_durations: self.command_durations.into(),
            sticky_prompt,
            copy_mode: self.copy_mode.map(CopyModeProjectionDto::into_projection),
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
