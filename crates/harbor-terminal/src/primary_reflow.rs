//! Detached primary-screen geometry reflow.
//!
//! Preparation decodes retained logical content, repacks width, establishes the
//! live viewport according to the producer's history policy, evicts capacity
//! overflow, and materializes an owned `NormalBuf` in a fresh generation epoch.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::content_anchor::{Affinity, ContentAnchor, derive_anchor};
use crate::logical_content::{
    self, DecodeError, LogicalAtomOffset, LogicalGlyph, LogicalLine, SourceSpan,
};
use crate::normal_buf::{
    CellSource, CellState, LogicalLineId, NormalBuf, ProducerLiveBoundary, RowMetadata,
};
use crate::screen::Cell;
use crate::selection_model::GenPos;

mod projection;
#[cfg(test)]
use crate::normal_buf::DetachedRow as ReflowedRow;
use crate::normal_buf::StorageError;
use projection::ProjectedCell;

struct FlatProjectedRows<'a> {
    cells: Vec<ProjectedCell<'a>>,
    cell_state: Vec<CellState>,
    row_offsets: Vec<usize>,
    metadata: Vec<RowMetadata>,
    row_source_bytes: Vec<usize>,
}

impl<'a> FlatProjectedRows<'a> {
    fn with_capacity_rows(cols: usize, est_rows: usize) -> Result<Self, PreparationError> {
        let est_cells = est_rows
            .checked_mul(cols)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let mut cells = Vec::new();
        cells
            .try_reserve(est_cells)
            .map_err(|_| PreparationError::AllocationFailed)?;
        let mut cell_state = Vec::new();
        cell_state
            .try_reserve(est_cells)
            .map_err(|_| PreparationError::AllocationFailed)?;
        let mut row_offsets = Vec::new();
        row_offsets
            .try_reserve(est_rows)
            .map_err(|_| PreparationError::AllocationFailed)?;
        let mut metadata = Vec::new();
        metadata
            .try_reserve(est_rows)
            .map_err(|_| PreparationError::AllocationFailed)?;
        let mut row_source_bytes = Vec::new();
        row_source_bytes
            .try_reserve(est_rows)
            .map_err(|_| PreparationError::AllocationFailed)?;
        Ok(Self {
            cells,
            cell_state,
            row_offsets,
            metadata,
            row_source_bytes,
        })
    }

    #[inline]
    fn len(&self) -> usize {
        self.metadata.len()
    }

    fn try_reserve_rows(&mut self, additional: usize) -> Result<(), PreparationError> {
        self.row_offsets
            .try_reserve(additional)
            .map_err(|_| PreparationError::AllocationFailed)?;
        self.metadata
            .try_reserve(additional)
            .map_err(|_| PreparationError::AllocationFailed)?;
        self.row_source_bytes
            .try_reserve(additional)
            .map_err(|_| PreparationError::AllocationFailed)?;
        Ok(())
    }

    fn push_blank(
        &mut self,
        line_id: LogicalLineId,
        logical_start: usize,
        logical_atom_start: usize,
        soft_wrapped: bool,
        head_truncated: bool,
    ) -> Result<usize, PreparationError> {
        self.row_offsets
            .try_reserve(1)
            .map_err(|_| PreparationError::AllocationFailed)?;
        self.metadata
            .try_reserve(1)
            .map_err(|_| PreparationError::AllocationFailed)?;
        self.row_source_bytes
            .try_reserve(1)
            .map_err(|_| PreparationError::AllocationFailed)?;
        let row_index = self.metadata.len();
        self.row_offsets.push(self.cells.len());
        self.metadata.push(RowMetadata {
            logical_line_id: line_id,
            logical_start,
            logical_atom_start,
            meaningful_extent: 0,
            soft_wrapped,
            head_truncated,
        });
        self.row_source_bytes.push(0);
        Ok(row_index)
    }

    #[inline]
    fn try_reserve_cells(&mut self, additional: usize) -> Result<(), PreparationError> {
        self.cells
            .len()
            .checked_add(additional)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        self.cells
            .try_reserve(additional)
            .map_err(|_| PreparationError::AllocationFailed)?;
        self.cell_state
            .try_reserve(additional)
            .map_err(|_| PreparationError::AllocationFailed)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum AnchorTracking<'a> {
    #[cfg(test)]
    All,
    Only {
        generations: &'a [u64],
        line_ids: &'a [LogicalLineId],
    },
}

impl AnchorTracking<'_> {
    #[inline]
    fn tracks(&self, line_id: LogicalLineId, generations: &[u64]) -> bool {
        match self {
            #[cfg(test)]
            Self::All => true,
            Self::Only {
                generations: wanted_gens,
                line_ids: wanted_lines,
            } => {
                wanted_lines.contains(&line_id)
                    || generations
                        .iter()
                        .any(|generation| wanted_gens.contains(generation))
            }
        }
    }
}

const MIN_REFLOW_COLS: usize = 2;

/// Which rows the producer includes in its own resize calculations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReflowViewport {
    /// Reclaim retained history when the reflowed content fits.
    PullHistory,
    /// ConPTY has no scrollback: reflow its live rows independently of history.
    /// Final source-row tail styles fit producer geometry without extra
    /// rows; overflow is discarded to match producer-relative redraw coordinates.
    PreserveLiveTop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReflowPosition {
    pub(crate) row: usize,
    pub(crate) col: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProjectedInsertion {
    pub(crate) position: GenPos,
    pub(crate) pending_wrap: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparedProjection<T> {
    Absent,
    Projected(T),
    Invalid,
}

#[cfg(test)]
impl ReflowedRow {
    fn blank(
        cols: usize,
        line_id: LogicalLineId,
        logical_start: usize,
        logical_atom_start: usize,
        soft_wrapped: bool,
        head_truncated: bool,
    ) -> Result<Self, PreparationError> {
        Self::blank_with(
            cols,
            line_id,
            logical_start,
            logical_atom_start,
            soft_wrapped,
            head_truncated,
        )
    }
}

#[cfg(test)]
impl<C: Clone + Default> ReflowedRow<C> {
    fn blank_with(
        cols: usize,
        line_id: LogicalLineId,
        logical_start: usize,
        logical_atom_start: usize,
        soft_wrapped: bool,
        head_truncated: bool,
    ) -> Result<Self, PreparationError> {
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(cols)
            .map_err(|_| PreparationError::AllocationFailed)?;
        cells.resize(cols, C::default());
        let mut cell_state = Vec::new();
        cell_state
            .try_reserve_exact(cols)
            .map_err(|_| PreparationError::AllocationFailed)?;
        cell_state.resize(cols, CellState::default());
        Ok(Self {
            cells,
            cell_state,
            metadata: RowMetadata {
                logical_line_id: line_id,
                logical_start,
                logical_atom_start,
                meaningful_extent: 0,
                soft_wrapped,
                head_truncated,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReflowedAtom {
    atom_offset: LogicalAtomOffset,
    source_span: SourceSpan,
    // Coordinates before history eviction; retained coordinates are derived on projection.
    position: ReflowPosition,
    end_col: usize,
}

/// Primary reflow keeps ordinary tail spaces through cursor insertion points.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CursorRetention {
    Position(GenPos),
    Anchor(ContentAnchor),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ReflowedLine {
    source_generations: Vec<u64>,
    // Packed-row range before eviction, retained-row range afterward. A zero
    // count means the line was completely evicted, including empty lines.
    first_row: usize,
    row_count: usize,
    atom_start: LogicalAtomOffset,
    atoms: Vec<ReflowedAtom>,
}

impl ReflowedLine {
    fn retained_first_row(&self) -> Option<usize> {
        (self.row_count != 0).then_some(self.first_row)
    }

    fn atom_at(&self, offset: LogicalAtomOffset) -> Option<&ReflowedAtom> {
        offset
            .0
            .checked_sub(self.atom_start.0)
            .and_then(|index| self.atoms.get(index))
            .filter(|atom| atom.atom_offset == offset)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedPrimaryResize {
    source_cols: usize,
    target_rows: usize,
    cols: usize,
    lines: HashMap<LogicalLineId, ReflowedLine>,
    normal: NormalBuf,
    dropped_rows: usize,
    /// Rows evicted from the packed suffix buffer (excludes `pre_dropped_rows`),
    /// matching the coordinate frame of `ReflowedAtom::position.row`.
    packed_dropped_rows: usize,
    pub(crate) live_cursor: PreparedProjection<ProjectedInsertion>,
    pub(crate) saved_cursor: PreparedProjection<ProjectedInsertion>,
    pub(crate) review: PreparedProjection<GenPos>,
}

impl PreparedPrimaryResize {
    #[cfg(test)]
    pub(crate) fn prepare_geometry(
        normal: &NormalBuf,
        requested_rows: usize,
        requested_cols: usize,
    ) -> Result<Self, PreparationError> {
        Self::prepare_geometry_with_cursor_floor(normal, requested_rows, requested_cols, None)
    }

    #[cfg(test)]
    pub(crate) fn prepare_geometry_with_cursor_floor(
        normal: &NormalBuf,
        requested_rows: usize,
        requested_cols: usize,
        cursor_floor: Option<usize>,
    ) -> Result<Self, PreparationError> {
        Self::prepare_geometry_with_viewport(
            normal,
            requested_rows,
            requested_cols,
            cursor_floor,
            ReflowViewport::PullHistory,
            &[],
        )
    }

    #[cfg(test)]
    pub(crate) fn prepare_geometry_with_viewport(
        normal: &NormalBuf,
        requested_rows: usize,
        requested_cols: usize,
        cursor_floor: Option<usize>,
        viewport: ReflowViewport,
        retained_cursors: &[CursorRetention],
    ) -> Result<Self, PreparationError> {
        Self::prepare_geometry_with_limits(
            normal,
            requested_rows,
            requested_cols,
            cursor_floor,
            viewport,
            retained_cursors,
            normal.history_limits(),
        )
    }

    #[cfg(test)]
    pub(crate) fn prepare_geometry_with_limits(
        normal: &NormalBuf,
        requested_rows: usize,
        requested_cols: usize,
        cursor_floor: Option<usize>,
        viewport: ReflowViewport,
        retained_cursors: &[CursorRetention],
        limits: harbor_config::HistoryLimits,
    ) -> Result<Self, PreparationError> {
        Self::prepare_geometry_with_tracking(
            normal,
            (requested_rows, requested_cols),
            cursor_floor,
            viewport,
            retained_cursors,
            limits,
            AnchorTracking::All,
        )
    }

    pub(crate) fn prepare_geometry_with_tracking(
        normal: &NormalBuf,
        (requested_rows, requested_cols): (usize, usize),
        cursor_floor: Option<usize>,
        viewport: ReflowViewport,
        retained_cursors: &[CursorRetention],
        limits: harbor_config::HistoryLimits,
        tracking: AnchorTracking<'_>,
    ) -> Result<Self, PreparationError> {
        let target_rows = requested_rows.max(1);
        let cols = requested_cols.max(MIN_REFLOW_COLS);
        let active_count = normal.active_retained_row_count(cursor_floor);
        let source_live_top = normal
            .history_start()
            .checked_add(
                u64::try_from(normal.scroll_count())
                    .map_err(|_| PreparationError::ArithmeticOverflow)?,
            )
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let live_boundary =
            (viewport == ReflowViewport::PreserveLiveTop).then_some(source_live_top);
        let existing_producer_boundary = (viewport == ReflowViewport::PreserveLiveTop)
            .then(|| normal.producer_live_boundary())
            .flatten();

        let budget = limits.max_rows.saturating_add(target_rows);
        let skip_until_gen = if matches!(tracking, AnchorTracking::Only { .. }) {
            compute_pre_eviction_cutoff(
                normal,
                active_count,
                target_rows,
                cols,
                live_boundary,
                limits,
            )
        } else {
            None
        };
        let mut pre_eviction_active = skip_until_gen.is_some();
        let mut pre_dropped_rows = 0usize;

        let est_rows = if cols < normal.cols() {
            let raw = active_count.saturating_mul((normal.cols() / cols).max(1));
            if pre_eviction_active {
                raw.min(budget.saturating_add((normal.cols() / cols).max(1) + 4))
            } else {
                raw
            }
        } else {
            active_count
        };
        let mut rows = FlatProjectedRows::with_capacity_rows(cols, est_rows)?;
        let mut lines = HashMap::new();
        match tracking {
            #[cfg(test)]
            AnchorTracking::All => {}
            AnchorTracking::Only {
                generations,
                line_ids,
            } => {
                lines
                    .try_reserve(generations.len().saturating_add(line_ids.len()))
                    .map_err(|_| PreparationError::AllocationFailed)?;
            }
        }

        let mut boundary_live_top: Option<usize> = None;
        let mut boundary_producer: Option<(LogicalLineId, usize, usize, RejoinedLiveSuffix)> = None;
        let mut source_live_top_row: Option<usize> = None;
        let mut simple_line_scratch = LogicalLine {
            line_id: LogicalLineId(0),
            head_truncated: false,
            atom_start: LogicalAtomOffset(0),
            cell_start: 0,
            generations: Vec::with_capacity(1),
            glyphs: Vec::with_capacity(normal.cols()),
        };
        logical_content::visit_lines_or_simple_rows_active(normal, active_count, |item| {
            let line = match item {
                logical_content::DecodedItem::SimpleAsciiRow(row) => {
                    let record_line =
                        tracking.tracks(row.metadata.logical_line_id, &[row.generation]);
                    let has_cursor = retained_cursors.iter().any(|cursor| match cursor {
                        CursorRetention::Position(pos) => pos.generation == row.generation,
                        CursorRetention::Anchor(anchor) => {
                            anchor.line_id == row.metadata.logical_line_id
                        }
                    });
                    let has_producer_boundary =
                        existing_producer_boundary.is_some_and(|boundary| {
                            boundary.logical_line_id == row.metadata.logical_line_id
                        });
                    if pre_eviction_active {
                        if should_pre_evict(
                            skip_until_gen,
                            row.generation,
                            record_line,
                            has_cursor,
                            has_producer_boundary,
                            live_boundary.is_some_and(|top| row.generation >= top),
                        ) {
                            pre_dropped_rows = pre_dropped_rows
                                .checked_add(count_simple_ascii_rows(row, cols, live_boundary))
                                .ok_or(PreparationError::ArithmeticOverflow)?;
                            return Ok(());
                        }
                        pre_eviction_active = false;
                    }
                    if !record_line && !has_cursor && !has_producer_boundary {
                        let first_row = rows.len();
                        let first_live_row =
                            pack_simple_ascii_row(row, cols, live_boundary, &mut rows)?;
                        if viewport == ReflowViewport::PreserveLiveTop
                            && row.generation == source_live_top
                        {
                            let row_count = rows
                                .len()
                                .checked_sub(first_row)
                                .ok_or(PreparationError::ArithmeticOverflow)?;
                            source_live_top_row =
                                Some(first_live_row.unwrap_or(first_row + row_count - 1));
                        }
                        return Ok(());
                    }
                    // Populate the reusable scratch line when anchor/cursor tracking applies.
                    simple_line_scratch.generations.clear();
                    simple_line_scratch.glyphs.clear();
                    simple_line_scratch.line_id = row.metadata.logical_line_id;
                    simple_line_scratch.head_truncated = false;
                    simple_line_scratch.atom_start =
                        LogicalAtomOffset(row.metadata.logical_atom_start);
                    simple_line_scratch.cell_start = row.metadata.logical_start;
                    simple_line_scratch.generations.push(row.generation);
                    let ext = row.metadata.meaningful_extent.min(row.cells.len());
                    for col in 0..ext {
                        simple_line_scratch
                            .glyphs
                            .push(logical_content::LogicalLineGlyph {
                                atom_offset: LogicalAtomOffset(
                                    row.metadata.logical_atom_start + col,
                                ),
                                source_span: SourceSpan {
                                    generation: row.generation,
                                    start_col: col,
                                    end_col: col,
                                },
                                glyph: LogicalGlyph {
                                    cell: &row.cells[col],
                                    width: 1,
                                    cell_state: row.cell_state[col],
                                    continuation_state: None,
                                },
                            });
                    }
                    &mut simple_line_scratch
                }
                logical_content::DecodedItem::Line(line) => line,
            };
            let record_line = tracking.tracks(line.line_id, &line.generations);
            if pre_eviction_active {
                let last_gen = line.generations.last().copied().unwrap_or(u64::MAX);
                let has_cursor = cursor_retained_glyph_count(line, retained_cursors) > 0;
                let has_producer_boundary = existing_producer_boundary
                    .is_some_and(|boundary| boundary.logical_line_id == line.line_id);
                let touches_live =
                    live_boundary.is_some_and(|top| line.generations.iter().any(|&g| g >= top));
                if should_pre_evict(
                    skip_until_gen,
                    last_gen,
                    record_line,
                    has_cursor,
                    has_producer_boundary,
                    touches_live,
                ) {
                    pre_dropped_rows = pre_dropped_rows
                        .checked_add(count_line_rows(line, cols, live_boundary)?)
                        .ok_or(PreparationError::ArithmeticOverflow)?;
                    return Ok(());
                }
                pre_eviction_active = false;
            }
            let first_row = rows.len();
            let PackedLine {
                atoms,
                rejoined_live,
                first_live_row,
                atom_count,
            } = pack_line(
                line,
                cols,
                live_boundary,
                existing_producer_boundary,
                retained_cursors,
                record_line,
                &mut rows,
            )?;
            // ConPTY's first live row can belong to a history-spanning logical
            // line with no retained atoms in that row. Keep its empty physical
            // boundary row so history cannot be pulled into the producer viewport.
            if live_boundary.is_some_and(|top| {
                line.generations.contains(&top)
                    && line.generations.iter().any(|&generation| generation < top)
                    && first_live_row.is_none()
            }) {
                let last = rows.metadata.last().ok_or(PreparationError::Invariant(
                    "missing history row at live boundary",
                ))?;
                let logical_start = last
                    .logical_start
                    .checked_add(last.meaningful_extent)
                    .ok_or(PreparationError::ArithmeticOverflow)?;
                let atom_start = line
                    .atom_start
                    .0
                    .checked_add(atom_count)
                    .ok_or(PreparationError::ArithmeticOverflow)?;
                rows.push_blank(line.line_id, logical_start, atom_start, true, false)?;
            }
            let line_id = line.line_id;
            let atom_start = line.atom_start;
            let row_count = rows
                .len()
                .checked_sub(first_row)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            if viewport == ReflowViewport::PreserveLiveTop
                && line.generations.contains(&source_live_top)
            {
                source_live_top_row = Some(first_live_row.unwrap_or(first_row + row_count - 1));
            }
            if let Some(suffix) = rejoined_live {
                let live_rows = suffix.suffix_rows.min(row_count);
                boundary_live_top = Some(first_row + row_count - live_rows);
                boundary_producer = Some((line_id, first_row, row_count, suffix));
            }
            if record_line {
                let source_generations = line.generations.clone();
                if lines
                    .insert(
                        line_id,
                        ReflowedLine {
                            source_generations,
                            first_row,
                            row_count,
                            atom_start,
                            atoms,
                        },
                    )
                    .is_some()
                {
                    return Err(PreparationError::Invariant(
                        "logical line identity was reused",
                    ));
                }
            }
            Ok(())
        })?;

        // Preserve ConPTY's live/history boundary even when it splits a logical
        // line. Pulling history into newly available space would put our cursor
        // on a different row from the producer's next absolute cursor command.
        let live_top = if viewport == ReflowViewport::PreserveLiveTop {
            boundary_live_top
                .or(source_live_top_row)
                .ok_or(PreparationError::Invariant(
                    "source live viewport is missing",
                ))?
        } else {
            0
        };
        // Only unwritten rows below active content are filled; history remains
        // available for scrolling, selection and copy in either policy.
        let blank_count = target_rows.saturating_sub(rows.len() - live_top);
        rows.try_reserve_rows(blank_count)?;
        #[cfg(test)]
        let track_all = matches!(tracking, AnchorTracking::All);
        #[cfg(not(test))]
        let track_all = false;
        if track_all {
            lines
                .try_reserve(blank_count)
                .map_err(|_| PreparationError::AllocationFailed)?;
        }
        let mut next_logical_line_id = normal.next_logical_line_id();
        let filled_rows = rows
            .len()
            .checked_add(blank_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        while rows.len() < filled_rows {
            let line_id = LogicalLineId(next_logical_line_id);
            next_logical_line_id = next_logical_line_id
                .checked_add(1)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            let first_row = rows.push_blank(line_id, 0, 0, false, false)?;
            if track_all {
                lines.insert(
                    line_id,
                    ReflowedLine {
                        source_generations: Vec::new(),
                        first_row,
                        row_count: 1,
                        atom_start: LogicalAtomOffset(0),
                        atoms: Vec::new(),
                    },
                );
            }
        }

        let next_producer_boundary = if viewport == ReflowViewport::PreserveLiveTop {
            let final_live_top = rows.len().saturating_sub(target_rows);
            boundary_producer.and_then(|(line_id, first_row, row_count, suffix)| {
                if final_live_top <= live_top {
                    Some(ProducerLiveBoundary {
                        logical_line_id: line_id,
                        atom_offset: suffix.producer_atom_offset,
                    })
                } else if final_live_top < first_row + row_count {
                    let extra_scrolled = final_live_top - live_top;
                    suffix
                        .suffix_row_starts
                        .get(extra_scrolled)
                        .copied()
                        .map(|atom_offset| ProducerLiveBoundary {
                            logical_line_id: line_id,
                            atom_offset,
                        })
                } else {
                    None
                }
            })
        } else {
            None
        };

        let (dropped_rows, retained_history_bytes) =
            evict_history_overflow(&mut rows, &mut lines, target_rows, limits)?;
        let retained_row_count = rows.len() - dropped_rows;
        let total_dropped_rows = pre_dropped_rows
            .checked_add(dropped_rows)
            .ok_or(PreparationError::ArithmeticOverflow)?;

        let generation_base = normal
            .newest_generation_exclusive()
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let final_generation_count =
            u64::try_from(retained_row_count).map_err(|_| PreparationError::ArithmeticOverflow)?;
        generation_base
            .checked_add(final_generation_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let mut detached = NormalBuf::from_prepared_flat(crate::normal_buf::PreparedFlatBuffer {
            cells: &rows.cells,
            cell_state: &rows.cell_state,
            row_offsets: &rows.row_offsets[dropped_rows..],
            metadata: &rows.metadata[dropped_rows..],
            visible_rows: target_rows,
            cols,
            limits,
            next_logical_line_id,
            history_start: generation_base,
            view_offset: 0,
            precomputed_history_bytes: Some(retained_history_bytes),
        })?;
        detached.set_producer_live_boundary(next_producer_boundary);

        let prepared = Self {
            source_cols: normal.cols(),
            target_rows,
            cols,
            lines,
            normal: detached,
            dropped_rows: total_dropped_rows,
            packed_dropped_rows: dropped_rows,
            live_cursor: PreparedProjection::Invalid,
            saved_cursor: PreparedProjection::Absent,
            review: PreparedProjection::Absent,
        };
        // Keep validation after detached-ring construction so preparation errors
        // retain their original precedence, then discard the read-only projections.
        #[cfg(any(debug_assertions, test))]
        prepared.validate(retained_row_count)?;
        Ok(prepared)
    }

    #[cfg(test)]
    pub(crate) fn cols(&self) -> usize {
        self.cols
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<crate::normal_buf::RetainedRow<'_>> {
        self.normal.retained_rows().collect()
    }

    #[cfg(test)]
    pub(crate) fn target_rows(&self) -> usize {
        self.target_rows
    }

    #[cfg(test)]
    pub(crate) fn dropped_rows(&self) -> usize {
        self.dropped_rows
    }

    pub(crate) fn normal(&self) -> &NormalBuf {
        &self.normal
    }

    pub(crate) fn into_screen_parts(
        self,
    ) -> (
        NormalBuf,
        PreparedProjection<ProjectedInsertion>,
        PreparedProjection<ProjectedInsertion>,
        PreparedProjection<GenPos>,
    ) {
        (
            self.normal,
            self.live_cursor,
            self.saved_cursor,
            self.review,
        )
    }

    pub(crate) fn source_anchor(
        &self,
        position: GenPos,
        affinity: Affinity,
    ) -> Option<ContentAnchor> {
        let (line_id, line) = self
            .lines
            .iter()
            .find(|(_, line)| line.source_generations.contains(&position.generation))?;
        derive_anchor(
            *line_id,
            line.atom_start,
            self.source_cols,
            position,
            affinity,
            line.atoms.len(),
            |index| {
                let atom = &line.atoms[index];
                (atom.atom_offset, atom.source_span)
            },
        )
    }

    pub(crate) fn source_cursor_anchor(
        &self,
        position: GenPos,
        pending_wrap: bool,
    ) -> Option<ContentAnchor> {
        // Pending wrap is the insertion point after the cell under the cursor,
        // which can be on an earlier physical row of a longer logical line.
        self.source_anchor(
            position,
            if pending_wrap {
                Affinity::After
            } else {
                Affinity::Before
            },
        )
    }

    fn resolve_anchor_target(&self, anchor: ContentAnchor) -> Option<AnchorTarget<'_>> {
        let line = self.lines.get(&anchor.line_id)?;
        if line.atoms.is_empty() {
            return Some(AnchorTarget::EmptyLine {
                first_row: line.retained_first_row()?,
            });
        }
        if anchor.prefers_previous_projection() {
            let previous_offset = anchor.offset.0.checked_sub(1)?;
            if let Some(atom) = line.atom_at(LogicalAtomOffset(previous_offset)) {
                let position = self.retained_atom_position(atom)?;
                return Some(AnchorTarget::PreviousAtom { atom, position });
            }
            return Some(AnchorTarget::LineStart {
                first_row: line.retained_first_row()?,
            });
        }
        if let Some(atom) = line.atom_at(anchor.offset) {
            let position = self.retained_atom_position(atom)?;
            return Some(AnchorTarget::Atom {
                atom,
                position,
                affinity: anchor.affinity,
            });
        }
        let end_offset = line.atom_start.0.checked_add(line.atoms.len())?;
        if anchor.offset.0 != end_offset {
            return None;
        }
        let atom = line
            .atoms
            .iter()
            .rev()
            .find(|atom| atom.position.row >= self.packed_dropped_rows)?;
        let position = self.retained_atom_position(atom)?;
        Some(AnchorTarget::EndOfLine {
            atom,
            position,
            line_last_row: line
                .retained_first_row()
                .map(|first| first + line.row_count.saturating_sub(1)),
        })
    }

    pub(crate) fn project_selection(&self, anchor: ContentAnchor) -> Option<GenPos> {
        match self.resolve_anchor_target(anchor)? {
            AnchorTarget::EmptyLine { first_row } => self.final_gen_pos(ReflowPosition {
                row: first_row,
                col: anchor
                    .projection_hint_col()
                    .unwrap_or(0)
                    .min(self.cols.saturating_sub(1)),
            }),
            AnchorTarget::PreviousAtom { atom, position } => self.final_gen_pos(ReflowPosition {
                row: position.row,
                col: atom.end_col,
            }),
            AnchorTarget::LineStart { first_row } => self.final_gen_pos(ReflowPosition {
                row: first_row,
                col: 0,
            }),
            AnchorTarget::Atom {
                atom,
                position,
                affinity,
            } => self.final_gen_pos(match affinity {
                Affinity::Before => position,
                Affinity::After => ReflowPosition {
                    row: position.row,
                    col: atom.end_col,
                },
            }),
            AnchorTarget::EndOfLine {
                atom,
                position,
                line_last_row,
            } => self.final_gen_pos(match anchor.affinity {
                Affinity::Before => ReflowPosition {
                    row: position.row,
                    col: atom.end_col,
                },
                Affinity::After => ReflowPosition {
                    row: line_last_row?,
                    col: self.cols.saturating_sub(1),
                },
            }),
        }
    }

    pub(crate) fn project_cursor(&self, anchor: ContentAnchor) -> Option<ProjectedInsertion> {
        match self.resolve_anchor_target(anchor)? {
            AnchorTarget::EmptyLine { first_row } => Some(ProjectedInsertion {
                position: self.final_gen_pos(ReflowPosition {
                    row: first_row,
                    col: anchor
                        .projection_hint_col()
                        .unwrap_or(0)
                        .min(self.cols.saturating_sub(1)),
                })?,
                pending_wrap: false,
            }),
            AnchorTarget::PreviousAtom { atom, .. } => self.insertion_after(atom),
            AnchorTarget::LineStart { first_row } => Some(ProjectedInsertion {
                position: self.final_gen_pos(ReflowPosition {
                    row: first_row,
                    col: 0,
                })?,
                pending_wrap: false,
            }),
            AnchorTarget::Atom {
                atom,
                position,
                affinity,
            } => match affinity {
                Affinity::Before => Some(ProjectedInsertion {
                    position: self.final_gen_pos(position)?,
                    pending_wrap: false,
                }),
                Affinity::After => self.insertion_after(atom),
            },
            AnchorTarget::EndOfLine { atom, .. } => {
                let mut insertion = self.insertion_after(atom)?;
                // An insertion point beyond the last written atom can be parked in
                // unwritten cells; keep that gap when the target row has room.
                if let Some(hint) = anchor.projection_hint()
                    && hint.generation == atom.source_span.generation
                    && let Some(source_after) = atom.source_span.end_col.checked_add(1)
                    && hint.col > source_after
                {
                    let gap = hint.col - source_after;
                    insertion.position.col = insertion
                        .position
                        .col
                        .saturating_add(gap)
                        .min(self.cols.saturating_sub(1));
                    insertion.pending_wrap = false;
                }
                Some(insertion)
            }
        }
    }

    pub(crate) fn attach_screen_anchors(
        mut self,
        live_cursor: ContentAnchor,
        saved_cursor: PreparedProjection<ContentAnchor>,
        review: PreparedProjection<ContentAnchor>,
    ) -> Result<Self, PreparationError> {
        let live_cursor = self
            .project_cursor(live_cursor)
            .ok_or(PreparationError::UnresolvedLiveCursor)?;
        let history_rows = u64::try_from(self.normal.scroll_count())
            .map_err(|_| PreparationError::ArithmeticOverflow)?;
        let live_top = self
            .normal
            .history_start()
            .checked_add(history_rows)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let target_rows =
            u64::try_from(self.target_rows).map_err(|_| PreparationError::ArithmeticOverflow)?;
        let live_end = live_top
            .checked_add(target_rows)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let is_live =
            |position: GenPos| position.generation >= live_top && position.generation < live_end;
        if !is_live(live_cursor.position) {
            return Err(PreparationError::UnresolvedLiveCursor);
        }
        self.live_cursor = PreparedProjection::Projected(live_cursor);
        self.saved_cursor = match saved_cursor {
            PreparedProjection::Projected(anchor) => self
                .project_cursor(anchor)
                .filter(|projection| is_live(projection.position))
                .map_or(PreparedProjection::Invalid, PreparedProjection::Projected),
            PreparedProjection::Absent => PreparedProjection::Absent,
            PreparedProjection::Invalid => PreparedProjection::Invalid,
        };
        self.review = match review {
            PreparedProjection::Projected(anchor) => self.project_selection(anchor).map_or_else(
                || self.oldest_retained_projection(),
                PreparedProjection::Projected,
            ),
            PreparedProjection::Absent => PreparedProjection::Absent,
            PreparedProjection::Invalid => self.oldest_retained_projection(),
        };
        if matches!(
            self.review,
            PreparedProjection::Projected(position) if position.generation >= live_top
        ) {
            self.review = PreparedProjection::Projected(GenPos::new(live_top, 0));
        }
        let view_offset = match self.review {
            PreparedProjection::Projected(position) if position.generation < live_top => {
                usize::try_from(live_top - position.generation)
                    .map_err(|_| PreparationError::ArithmeticOverflow)?
            }
            _ => 0,
        };
        self.normal.set_view_offset(view_offset);
        Ok(self)
    }

    fn oldest_retained_projection(&self) -> PreparedProjection<GenPos> {
        PreparedProjection::Projected(GenPos::new(self.normal.history_start(), 0))
    }

    fn final_gen_pos(&self, position: ReflowPosition) -> Option<GenPos> {
        if position.row >= self.normal.retained_rows().len() || position.col >= self.cols {
            return None;
        }
        let row = u64::try_from(position.row).ok()?;
        Some(GenPos::new(
            self.normal.history_start().checked_add(row)?,
            position.col,
        ))
    }

    fn retained_atom_position(&self, atom: &ReflowedAtom) -> Option<ReflowPosition> {
        Some(ReflowPosition {
            row: atom.position.row.checked_sub(self.packed_dropped_rows)?,
            col: atom.position.col,
        })
    }

    fn insertion_after(&self, atom: &ReflowedAtom) -> Option<ProjectedInsertion> {
        let position = self.retained_atom_position(atom)?;
        let insertion_col = atom.end_col.saturating_add(1);
        Some(ProjectedInsertion {
            position: self.final_gen_pos(ReflowPosition {
                row: position.row,
                col: insertion_col.min(self.cols.saturating_sub(1)),
            })?,
            pending_wrap: insertion_col >= self.cols,
        })
    }

    #[cfg(any(debug_assertions, test))]
    fn validate(&self, row_count: usize) -> Result<(), PreparationError> {
        if self.normal.rows() != self.target_rows
            || self.normal.cols() != self.cols
            || self.normal.scroll_count().checked_add(self.target_rows) != Some(row_count)
        {
            return Err(PreparationError::Invariant(
                "detached ring placement disagrees with prepared rows",
            ));
        }
        let mut previous: Option<(RowMetadata, usize)> = None;
        for row in self.normal.retained_rows() {
            if row.cells.len() != self.cols || row.cell_state.len() != self.cols {
                return Err(PreparationError::Invariant("projected row width mismatch"));
            }
            if row.metadata.meaningful_extent > self.cols {
                return Err(PreparationError::Invariant(
                    "projected row extent exceeds width",
                ));
            }
            let mut col = 0usize;
            let mut atom_count = 0usize;
            while col < row.metadata.meaningful_extent {
                let cell = &row.cells[col];
                if cell.wide_continuation {
                    return Err(PreparationError::Invariant("orphan projected continuation"));
                }
                atom_count = atom_count
                    .checked_add(1)
                    .ok_or(PreparationError::ArithmeticOverflow)?;
                if cell.grid_width() == 2 {
                    if col + 1 >= row.metadata.meaningful_extent
                        || !row.cells[col + 1].wide_continuation
                    {
                        return Err(PreparationError::Invariant("split projected wide glyph"));
                    }
                    col += 2;
                } else {
                    col += 1;
                }
            }
            if row.cell_state[row.metadata.meaningful_extent..]
                .iter()
                .any(|state| state.is_meaningful())
            {
                return Err(PreparationError::Invariant(
                    "generated padding became meaningful",
                ));
            }
            if let Some((prior, prior_atom_count)) = previous {
                if row.metadata.soft_wrapped {
                    let expected_cell_start = prior
                        .logical_start
                        .checked_add(prior.meaningful_extent)
                        .ok_or(PreparationError::ArithmeticOverflow)?;
                    let expected_atom_start = prior
                        .logical_atom_start
                        .checked_add(prior_atom_count)
                        .ok_or(PreparationError::ArithmeticOverflow)?;
                    if row.metadata.logical_line_id != prior.logical_line_id
                        || row.metadata.logical_start != expected_cell_start
                        || row.metadata.logical_atom_start != expected_atom_start
                    {
                        return Err(PreparationError::Invariant(
                            "projected continuation metadata is inconsistent",
                        ));
                    }
                }
            } else if row.metadata.soft_wrapped && !row.metadata.head_truncated {
                return Err(PreparationError::Invariant(
                    "projected leading continuation is not truncated",
                ));
            }
            previous = Some((row.metadata, atom_count));
        }
        Ok(())
    }
}

fn cursor_retained_glyph_count<C>(line: &LogicalLine<C>, cursors: &[CursorRetention]) -> usize {
    // Keep the atom under each cursor as well as its preceding spaces, so a
    // "before" anchor still has an on-grid position after narrowing.
    cursors.iter().fold(0, |end, cursor| {
        let needed = match cursor {
            CursorRetention::Position(position)
                if line.generations.contains(&position.generation) =>
            {
                line.glyphs
                    .iter()
                    .position(|logical| {
                        logical.source_span.generation > position.generation
                            || (logical.source_span.generation == position.generation
                                && logical.source_span.end_col >= position.col)
                    })
                    .map_or(line.glyphs.len(), |index| index + 1)
            }
            CursorRetention::Anchor(anchor) if anchor.line_id == line.line_id => anchor
                .offset
                .0
                .saturating_sub(line.atom_start.0)
                .saturating_add(1)
                .min(line.glyphs.len()),
            _ => 0,
        };
        end.max(needed)
    })
}

/// Drops history rows beyond the row/byte budget and rebases retained line evidence.
///
/// Only rows before the live viewport are candidates; a cut that splits a logical
/// line marks the surviving head truncated instead of dropping the whole line.
fn evict_history_overflow(
    rows: &mut FlatProjectedRows<'_>,
    lines: &mut HashMap<LogicalLineId, ReflowedLine>,
    target_rows: usize,
    limits: harbor_config::HistoryLimits,
) -> Result<(usize, usize), PreparationError> {
    let budget = limits
        .max_rows
        .checked_add(target_rows)
        .ok_or(PreparationError::ArithmeticOverflow)?;
    let row_count = rows.len();
    let mut dropped_rows = row_count.saturating_sub(budget);
    let history_end = row_count.saturating_sub(target_rows);
    let mut bytes: usize = rows.row_source_bytes[dropped_rows..history_end]
        .iter()
        .sum();
    while bytes > limits.max_bytes && dropped_rows < history_end {
        bytes -= rows.row_source_bytes[dropped_rows];
        dropped_rows += 1;
    }

    if dropped_rows > history_end {
        return Err(PreparationError::Invariant(
            "capacity eviction entered live viewport",
        ));
    }
    let partial_head = dropped_rows > 0
        && dropped_rows < row_count
        && rows.metadata[dropped_rows - 1].logical_line_id
            == rows.metadata[dropped_rows].logical_line_id;
    if partial_head {
        rows.metadata
            .get_mut(dropped_rows)
            .ok_or(PreparationError::Invariant("capacity removed every row"))?
            .head_truncated = true;
    }

    for line in lines.values_mut() {
        let end = line
            .first_row
            .checked_add(line.row_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let retained_start = line.first_row.max(dropped_rows);
        if retained_start < end {
            line.first_row = retained_start - dropped_rows;
            line.row_count = end - retained_start;
        } else {
            line.first_row = 0;
            line.row_count = 0;
        }
    }
    Ok((dropped_rows, bytes))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RejoinedLiveSuffix {
    pub(super) producer_atom_offset: usize,
    pub(super) suffix_rows: usize,
    pub(super) suffix_row_starts: Vec<usize>,
}

pub(super) fn analyze_rejoined_live_suffix<C>(
    glyphs: &[crate::logical_content::LogicalLineGlyph<C>],
    retained_count: usize,
    geometry_count: usize,
    producer_atom_offset: usize,
    cols: usize,
) -> Option<RejoinedLiveSuffix> {
    let mut suffix_row_starts = Vec::new();
    let mut used = 0usize;
    for (index, logical) in glyphs.iter().take(retained_count).enumerate() {
        if logical.atom_offset.0 < producer_atom_offset {
            continue;
        }
        if suffix_row_starts.is_empty() {
            suffix_row_starts.push(logical.atom_offset.0);
        }
        let width = usize::from(logical.glyph.width);
        let remaining = cols.saturating_sub(used);
        if index >= geometry_count && width > remaining {
            break;
        }
        if width > remaining {
            suffix_row_starts.push(logical.atom_offset.0);
            used = 0;
        }
        used += width;
    }
    if suffix_row_starts.is_empty() {
        return None;
    }
    Some(RejoinedLiveSuffix {
        producer_atom_offset,
        suffix_rows: suffix_row_starts.len(),
        suffix_row_starts,
    })
}

struct PackedLine {
    atoms: Vec<ReflowedAtom>,
    rejoined_live: Option<RejoinedLiveSuffix>,
    first_live_row: Option<usize>,
    atom_count: usize,
}

/// Returns a safe generation cutoff strictly after which retained rows are
#[inline]
fn is_ordinary_trimmable_space(cell: &Cell, state: CellState, default_cell: &Cell) -> bool {
    cell == default_cell && state.is_explicit()
}

#[inline]
fn is_live_geometry_glyph(
    cell: &Cell,
    generation: u64,
    top: u64,
    last_source_row: Option<u64>,
) -> bool {
    generation < top
        || last_source_row.is_some_and(|last| generation < last)
        || cell.ch != ' '
        || !cell.suffix().is_empty()
        || cell.protected
        || cell.hyperlink().is_some()
}

/// Computes `(geometry_count, retained_count)` for a logical line using the
/// shared trimming and live-boundary semantics of both row counting and packing.
fn line_extents(
    line: &LogicalLine<&Cell>,
    live_boundary: Option<u64>,
    cursor_floor: usize,
) -> (usize, usize) {
    let default_cell = Cell::default();
    let visible_end = line
        .glyphs
        .iter()
        .rposition(|logical| {
            !is_ordinary_trimmable_space(
                logical.glyph.cell,
                logical.glyph.cell_state,
                &default_cell,
            )
        })
        .map_or(0, |index| index + 1);
    let retained_count = visible_end.max(cursor_floor);
    // The full retained extent still owns the styles we can paint. ConPTY's
    // live geometry ends at text/cursors/already-wrapped prefixes, not styles.
    // History remains fully reflowed and the live-top split remains explicit.
    let geometry_count = live_boundary.map_or(retained_count, |top| {
        // An already soft-wrapped source prefix is producer geometry even if
        // its last cells are spaces. Only the FINAL source row has a trimmable
        // tail; erasing the prefix's footprint disagrees with ConPTY reflow.
        let last_source_row = line.generations.last().copied();
        let geometry_end = line
            .glyphs
            .iter()
            .rposition(|logical| {
                is_live_geometry_glyph(
                    logical.glyph.cell,
                    logical.source_span.generation,
                    top,
                    last_source_row,
                )
            })
            .map_or(0, |index| index + 1);
        geometry_end.max(cursor_floor)
    });
    // A wrapForced prefix can contain ordinary blanks which the generic
    // retention policy trims. Keep that producer footprint in live reflow too.
    (geometry_count, retained_count.max(geometry_count))
}

#[inline]
fn should_pre_evict(
    skip_until_gen: Option<u64>,
    last_generation: u64,
    record_line: bool,
    has_cursor: bool,
    has_producer_boundary: bool,
    touches_live: bool,
) -> bool {
    skip_until_gen.is_some_and(|cut| last_generation < cut)
        && !record_line
        && !has_cursor
        && !has_producer_boundary
        && !touches_live
}

enum AnchorTarget<'a> {
    EmptyLine {
        first_row: usize,
    },
    PreviousAtom {
        atom: &'a ReflowedAtom,
        position: ReflowPosition,
    },
    LineStart {
        first_row: usize,
    },
    Atom {
        atom: &'a ReflowedAtom,
        position: ReflowPosition,
        affinity: Affinity,
    },
    EndOfLine {
        atom: &'a ReflowedAtom,
        position: ReflowPosition,
        line_last_row: Option<usize>,
    },
}

/// guaranteed to fill the ADR 0075 row or byte budget, allowing earlier
/// complete untracked logical lines to skip packing into `FlatProjectedRows`.
fn compute_pre_eviction_cutoff(
    normal: &NormalBuf,
    active_count: usize,
    target_rows: usize,
    cols: usize,
    live_boundary: Option<u64>,
    limits: harbor_config::HistoryLimits,
) -> Option<u64> {
    if active_count == 0 {
        return None;
    }
    let default_cell = Cell::default();
    let budget = limits.max_rows.saturating_add(target_rows);
    let history_start = normal.history_start();
    let mut accumulated_rows = 0usize;
    let mut accumulated_history_bytes = 0usize;
    let mut next_wrapped = false;
    for offset in (0..active_count).rev() {
        let row = normal.retained_row(history_start + offset as u64)?;
        let generation = row.generation;
        let is_wrapped = row.metadata.soft_wrapped;
        if live_boundary.is_some_and(|top| generation >= top) {
            next_wrapped = is_wrapped;
            continue;
        }
        let in_soft_run =
            if !is_wrapped && !next_wrapped && logical_content::is_simple_ascii_row(row) {
                let ext = row.metadata.meaningful_extent.min(row.cells.len());
                let retained = if live_boundary.is_some() {
                    ext
                } else {
                    row.cells[..ext]
                        .iter()
                        .zip(&row.cell_state[..ext])
                        .rposition(|(cell, state)| {
                            !is_ordinary_trimmable_space(cell, *state, &default_cell)
                        })
                        .map_or(0, |index| index + 1)
                };
                let out_rows = retained.div_ceil(cols).max(1);
                if accumulated_rows >= target_rows {
                    accumulated_history_bytes = accumulated_history_bytes.saturating_add(retained);
                }
                accumulated_rows = accumulated_rows.saturating_add(out_rows);
                false
            } else if !is_wrapped {
                // Every logical line produces at least 1 output row.
                accumulated_rows = accumulated_rows.saturating_add(1);
                false
            } else {
                true
            };
        next_wrapped = is_wrapped;
        // Stop only at a complete logical-line boundary (after a non-wrapped row).
        let row_budget = if live_boundary.is_some() {
            limits.max_rows
        } else {
            budget
        };
        if !in_soft_run
            && (accumulated_rows >= row_budget || accumulated_history_bytes > limits.max_bytes)
        {
            return (offset > 0).then_some(generation);
        }
    }
    None
}

fn simple_ascii_retained_and_geometry(
    row: crate::normal_buf::RetainedRow<'_>,
    live_boundary: Option<u64>,
) -> (usize, usize, usize) {
    let ext = row.metadata.meaningful_extent.min(row.cells.len());
    let default_cell = Cell::default();
    let visible_end = row.cells[..ext]
        .iter()
        .zip(&row.cell_state[..ext])
        .rposition(|(cell, state)| !is_ordinary_trimmable_space(cell, *state, &default_cell))
        .map_or(0, |index| index + 1);
    let geometry_count = match live_boundary {
        None => visible_end,
        Some(top) if row.generation < top => ext,
        Some(_) => row.cells[..ext]
            .iter()
            .rposition(|cell| cell.ch != ' ')
            .map_or(0, |index| index + 1),
    };
    let retained_count = visible_end.max(geometry_count);
    (ext, geometry_count, retained_count)
}

fn count_simple_ascii_rows(
    row: crate::normal_buf::RetainedRow<'_>,
    cols: usize,
    live_boundary: Option<u64>,
) -> usize {
    let (_, geometry_count, retained_count) =
        simple_ascii_retained_and_geometry(row, live_boundary);
    if retained_count == 0 {
        return 1;
    }
    let mut rows = 0usize;
    let mut cursor = 0usize;
    while cursor < retained_count {
        rows += 1;
        cursor = (cursor + cols).min(retained_count);
        if cursor >= geometry_count {
            break;
        }
    }
    rows
}

fn count_line_rows(
    line: &LogicalLine<&Cell>,
    cols: usize,
    live_boundary: Option<u64>,
) -> Result<usize, PreparationError> {
    let (geometry_count, retained_count) = line_extents(line, live_boundary, 0);
    let mut rows = 1usize;
    let mut used = 0usize;
    for (atom_count, logical) in line.glyphs[..retained_count].iter().enumerate() {
        let expected_offset = line
            .atom_start
            .0
            .checked_add(atom_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        if logical.atom_offset.0 != expected_offset {
            return Err(PreparationError::Invariant(
                "non-monotonic logical atom offset",
            ));
        }
        validate_glyph(&logical.glyph)?;
        let width = usize::from(logical.glyph.width);
        let remaining = cols.saturating_sub(used);
        if atom_count >= geometry_count && width > remaining {
            break;
        }
        if width > remaining {
            rows = rows
                .checked_add(1)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            used = 0;
        }
        used = used
            .checked_add(width)
            .ok_or(PreparationError::ArithmeticOverflow)?;
    }
    Ok(rows)
}

/// Fast path for untracked, single-row, unwrapped simple ASCII lines.
/// Copies borrowed cell pointers directly into compact `FlatProjectedRows`
/// without constructing `LogicalLineGlyph` entries.
fn pack_simple_ascii_row<'a>(
    row: crate::normal_buf::RetainedRow<'a>,
    cols: usize,
    live_boundary: Option<u64>,
    output: &mut FlatProjectedRows<'a>,
) -> Result<Option<usize>, PreparationError> {
    let (_, geometry_count, retained_count) =
        simple_ascii_retained_and_geometry(row, live_boundary);
    let mut logical_start = row.metadata.logical_start;
    let mut logical_atom_start = row.metadata.logical_atom_start;
    let mut cur_row = output.push_blank(
        row.metadata.logical_line_id,
        logical_start,
        logical_atom_start,
        false,
        false,
    )?;
    if retained_count == 0 {
        return Ok(None);
    }
    output.try_reserve_cells(retained_count)?;
    let first_live_row = live_boundary
        .is_some_and(|top| row.generation >= top)
        .then_some(cur_row);
    let mut cursor = 0usize;
    while cursor < retained_count {
        let chunk_end = (cursor + cols).min(retained_count);
        let chunk_len = chunk_end - cursor;
        for cell in &row.cells[cursor..chunk_end] {
            output.cells.push(ProjectedCell::Source(cell));
        }
        output
            .cell_state
            .extend_from_slice(&row.cell_state[cursor..chunk_end]);
        output.metadata[cur_row].meaningful_extent = chunk_len;
        output.row_source_bytes[cur_row] = chunk_len;
        cursor = chunk_end;
        if cursor >= retained_count || cursor >= geometry_count {
            break;
        }
        logical_start = logical_start
            .checked_add(chunk_len)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        logical_atom_start = logical_atom_start
            .checked_add(chunk_len)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        cur_row = output.push_blank(
            row.metadata.logical_line_id,
            logical_start,
            logical_atom_start,
            true,
            false,
        )?;
    }
    Ok(first_live_row)
}

fn pack_line<'a>(
    line: &LogicalLine<&'a Cell>,
    cols: usize,
    live_boundary: Option<u64>,
    producer_boundary: Option<ProducerLiveBoundary>,
    retained_cursors: &[CursorRetention],
    record_atoms: bool,
    output: &mut FlatProjectedRows<'a>,
) -> Result<PackedLine, PreparationError> {
    let mut logical_start = line.cell_start;
    let mut cur_row = output.push_blank(
        line.line_id,
        logical_start,
        line.atom_start.0,
        line.head_truncated,
        line.head_truncated,
    )?;
    let mut atoms = Vec::new();
    let mut atom_count = 0usize;
    let mut last_atom_generation: Option<u64> = None;
    let mut first_live_row: Option<usize> = None;

    // Only explicit, undecorated spaces at the *logical* end are disposable.
    let cursor_floor = cursor_retained_glyph_count(line, retained_cursors);
    let (geometry_count, retained_count) = line_extents(line, live_boundary, cursor_floor);
    let producer_atom_offset = live_boundary
        .filter(|&top| cursor_floor == 0 && line.generations.contains(&top))
        .and_then(|top| {
            if let Some(boundary) = producer_boundary
                && boundary.logical_line_id == line.line_id
            {
                line.glyphs[..geometry_count]
                    .iter()
                    .any(|logical| logical.atom_offset.0 >= boundary.atom_offset)
                    .then_some(boundary.atom_offset)
            } else if line.generations.iter().any(|&generation| generation < top) {
                line.glyphs[..geometry_count]
                    .iter()
                    .find(|logical| logical.source_span.generation >= top)
                    .map(|logical| logical.atom_offset.0)
            } else {
                None
            }
        });
    let rejoined_live = producer_atom_offset.and_then(|offset| {
        analyze_rejoined_live_suffix(&line.glyphs, retained_count, geometry_count, offset, cols)
    });
    if record_atoms {
        atoms
            .try_reserve_exact(retained_count)
            .map_err(|_| PreparationError::AllocationFailed)?;
    }

    let slice = &line.glyphs[..retained_count];
    let mut cursor = 0usize;
    while cursor < slice.len() {
        let logical = &slice[cursor];
        let expected_offset = line
            .atom_start
            .0
            .checked_add(atom_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        if logical.atom_offset.0 != expected_offset {
            return Err(PreparationError::Invariant(
                "non-monotonic logical atom offset",
            ));
        }
        let glyph = &logical.glyph;
        validate_glyph(glyph)?;
        let width = usize::from(glyph.width);
        let used = output.metadata[cur_row].meaningful_extent;
        let remaining = cols
            .checked_sub(used)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let starts_live_viewport = rejoined_live.is_none()
            && live_boundary.is_some_and(|top| {
                logical.source_span.generation == top
                    && last_atom_generation.is_some_and(|prev| prev < top)
            });
        // Keep trailing styles only while they fit. Never wrap just to paint
        // a suffix ConPTY excludes from its cooked-input resize geometry.
        // A history/live boundary still starts a distinct producer row.
        if atom_count >= geometry_count && width > remaining && !starts_live_viewport {
            break;
        }
        if width > remaining || starts_live_viewport {
            logical_start = logical_start
                .checked_add(used)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            cur_row = output.push_blank(
                line.line_id,
                logical_start,
                logical.atom_offset.0,
                true,
                false,
            )?;
        }
        if first_live_row.is_none()
            && live_boundary.is_some_and(|top| logical.source_span.generation >= top)
        {
            first_live_row = Some(cur_row);
        }

        // Only ordinary single-column scalars participate. The run ends at a
        // source-row boundary (hence never crosses the ConPTY live boundary),
        // a target edge, or a complex glyph. Cursor-bearing lines stay scalar.
        if cursor_floor == 0 && is_simple_glyph(glyph) {
            let col = output.metadata[cur_row].meaningful_extent;
            let max_run = (cols - col).min(slice.len() - cursor);
            let mut run_len = 1usize;
            while run_len < max_run {
                let next = &slice[cursor + run_len];
                if next.source_span.generation != logical.source_span.generation
                    || !is_simple_glyph(&next.glyph)
                {
                    break;
                }
                run_len += 1;
            }
            // Prove the largest offset once before the unchecked inner additions.
            expected_offset
                .checked_add(run_len - 1)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            output.try_reserve_cells(run_len)?;
            for (index, next) in slice[cursor..cursor + run_len].iter().enumerate() {
                if next.atom_offset.0 != expected_offset + index {
                    return Err(PreparationError::Invariant(
                        "non-monotonic logical atom offset",
                    ));
                }
                output.cells.push(ProjectedCell::Source(next.glyph.cell));
                output.cell_state.push(next.glyph.cell_state);
                if record_atoms {
                    atoms.push(ReflowedAtom {
                        atom_offset: next.atom_offset,
                        source_span: next.source_span,
                        position: ReflowPosition {
                            row: cur_row,
                            col: col + index,
                        },
                        end_col: col + index,
                    });
                }
            }
            output.metadata[cur_row].meaningful_extent = col + run_len;
            output.row_source_bytes[cur_row] += run_len;
            atom_count += run_len;
            last_atom_generation = Some(logical.source_span.generation);
            cursor += run_len;
            continue;
        }

        let col = output.metadata[cur_row].meaningful_extent;
        output.try_reserve_cells(width)?;
        output.cells.push(ProjectedCell::Source(logical.glyph.cell));
        output.cell_state.push(glyph.cell_state);
        if width == 2 {
            output.cells.push(ProjectedCell::Continuation(glyph.cell));
            output.cell_state.push(
                glyph
                    .continuation_state
                    .ok_or(PreparationError::Invariant("wide glyph provenance missing"))?,
            );
        }
        output.metadata[cur_row].meaningful_extent = col
            .checked_add(width)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        output.row_source_bytes[cur_row] += glyph.cell.source_bytes();
        if record_atoms {
            atoms.push(ReflowedAtom {
                atom_offset: logical.atom_offset,
                source_span: logical.source_span,
                position: ReflowPosition { row: cur_row, col },
                end_col: col + width - 1,
            });
        }
        atom_count += 1;
        last_atom_generation = Some(logical.source_span.generation);
        cursor += 1;
    }

    Ok(PackedLine {
        atoms,
        rejoined_live,
        first_live_row,
        atom_count,
    })
}

/// ASCII gives a cheap, exact width proof; style is copied without reinterpreting
/// it. Complex text, protected cells and hyperlink identities stay on the scalar
/// path. Also retain the scalar validator's blank-provenance check.
fn is_simple_glyph<C: Borrow<Cell>>(glyph: &LogicalGlyph<C>) -> bool {
    let cell = glyph.cell.borrow();
    glyph.width == 1
        && cell.width == 1
        && cell.ch.is_ascii()
        && !cell.wide_continuation
        && !cell.isolated_mark
        && cell.suffix().is_empty()
        && !cell.protected
        && cell.hyperlink().is_none()
}

fn validate_glyph<C: Borrow<Cell>>(glyph: &LogicalGlyph<C>) -> Result<(), PreparationError> {
    let cell = glyph.cell.borrow();
    if !matches!(glyph.width, 1 | 2) {
        return Err(PreparationError::Invariant("unsupported glyph width"));
    }
    if glyph.width != cell.grid_width() {
        return Err(PreparationError::Invariant(
            "glyph width disagrees with payload",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparationError {
    Decode(DecodeError),
    ArithmeticOverflow,
    AllocationFailed,
    Invariant(&'static str),
    UnresolvedLiveCursor,
}

impl From<StorageError> for PreparationError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::ArithmeticOverflow => Self::ArithmeticOverflow,
            StorageError::AllocationFailed => Self::AllocationFailed,
            StorageError::Invariant(message) => Self::Invariant(message),
        }
    }
}

impl From<DecodeError> for PreparationError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl fmt::Display for PreparationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => error.fmt(formatter),
            Self::ArithmeticOverflow => {
                formatter.write_str("primary resize preparation arithmetic overflow")
            }
            Self::AllocationFailed => {
                formatter.write_str("primary resize preparation allocation failed")
            }
            Self::Invariant(message) => {
                write!(formatter, "primary resize preparation invariant: {message}")
            }
            Self::UnresolvedLiveCursor => formatter.write_str("live cursor anchor did not resolve"),
        }
    }
}

impl Error for PreparationError {}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod perf;

#[cfg(test)]
mod reference;

#[cfg(test)]
pub(crate) mod allocation_probe;

#[cfg(test)]
mod fast_path_tests;
