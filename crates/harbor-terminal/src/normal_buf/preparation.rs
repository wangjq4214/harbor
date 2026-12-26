//! Detached storage construction. Layout policy stays with primary reflow;
//! this module owns allocation, final cell materialization, and rectangular retention.
use super::{CellState, LogicalLineId, NormalBuf, PAGE_ROWS, Page, RowMetadata};
use crate::damage::DamageTracker;
use crate::screen::Cell;
use harbor_config::HistoryLimits;
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StorageError {
    ArithmeticOverflow,
    AllocationFailed,
    Invariant(&'static str),
}

pub(crate) struct HeightOnlyPrepared {
    pub(crate) normal: NormalBuf,
    pub(crate) dropped_rows: usize,
    pub(crate) generation_base: u64,
}

/// Final materialization contract: preparation may borrow payload, storage must own it.
pub(crate) trait CellSource {
    fn materialize(&self) -> Cell;
    fn source_bytes(&self) -> usize;
}

impl CellSource for Cell {
    fn materialize(&self) -> Cell {
        self.clone()
    }
    fn source_bytes(&self) -> usize {
        if self.wide_continuation {
            0
        } else {
            self.ch.len_utf8() + self.suffix().len()
        }
    }
}

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DetachedRow<C = Cell> {
    pub(crate) cells: Vec<C>,
    pub(crate) cell_state: Vec<CellState>,
    pub(crate) metadata: RowMetadata,
}

pub(crate) struct PreparedFlatBuffer<'a, C> {
    pub(crate) cells: &'a [C],
    pub(crate) cell_state: &'a [CellState],
    pub(crate) row_offsets: &'a [usize],
    pub(crate) metadata: &'a [RowMetadata],
    pub(crate) visible_rows: usize,
    pub(crate) cols: usize,
    pub(crate) limits: HistoryLimits,
    pub(crate) next_logical_line_id: u64,
    pub(crate) history_start: u64,
    pub(crate) view_offset: usize,
    pub(crate) precomputed_history_bytes: Option<usize>,
}

impl NormalBuf {
    pub(crate) fn from_prepared_flat<C: CellSource>(
        prepared: PreparedFlatBuffer<'_, C>,
    ) -> Result<Self, StorageError> {
        let PreparedFlatBuffer {
            cells,
            cell_state,
            row_offsets,
            metadata,
            visible_rows,
            cols,
            limits,
            next_logical_line_id,
            history_start,
            view_offset,
            precomputed_history_bytes,
        } = prepared;
        let retained_count = metadata.len();
        if row_offsets.len() != retained_count {
            return Err(StorageError::Invariant("detached row offset mismatch"));
        }
        let max_scrollback = limits.max_rows;
        let logical_rows = max_scrollback
            .checked_add(visible_rows)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if visible_rows == 0
            || cols == 0
            || retained_count < visible_rows
            || retained_count > logical_rows
        {
            return Err(StorageError::Invariant("invalid detached ring dimensions"));
        }
        logical_rows
            .checked_mul(cols)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let scroll_count = retained_count - visible_rows;
        let pages_needed = retained_count.div_ceil(PAGE_ROWS).max(1);
        let page_cell_cap = PAGE_ROWS
            .checked_mul(cols)
            .ok_or(StorageError::ArithmeticOverflow)?;
        // Reserve the same logical IDs as a fully allocated ring, even for absent slots.
        let next_logical_line_id = next_logical_line_id
            .checked_add((logical_rows - retained_count) as u64)
            .ok_or(StorageError::ArithmeticOverflow)?
            .checked_add(retained_count as u64)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let retained_generation_count =
            u64::try_from(retained_count).map_err(|_| StorageError::ArithmeticOverflow)?;
        history_start
            .checked_add(retained_generation_count)
            .ok_or(StorageError::ArithmeticOverflow)?;

        let mut page_vec = Vec::new();
        page_vec
            .try_reserve_exact(pages_needed)
            .map_err(|_| StorageError::AllocationFailed)?;

        // Populate each page directly without first default-filling `0..extent`.
        for page_idx in 0..pages_needed {
            let mut page_cells = Vec::new();
            page_cells
                .try_reserve_exact(page_cell_cap)
                .map_err(|_| StorageError::AllocationFailed)?;
            let mut page_state = Vec::new();
            page_state
                .try_reserve_exact(page_cell_cap)
                .map_err(|_| StorageError::AllocationFailed)?;
            let mut meta = Box::new(super::PageMeta {
                row_metadata: [RowMetadata::placeholder(); PAGE_ROWS],
                row_versions: [0; PAGE_ROWS],
            });
            let row_base = page_idx * PAGE_ROWS;
            let active_in_page = retained_count.saturating_sub(row_base).min(PAGE_ROWS);
            for (row_in_page, dst_meta) in meta
                .row_metadata
                .iter_mut()
                .enumerate()
                .take(active_in_page)
            {
                let offset = row_base + row_in_page;
                let row_meta = metadata[offset];
                let extent = row_meta.meaningful_extent.min(cols);
                let src_start = row_offsets[offset];
                let src_end = src_start
                    .checked_add(extent)
                    .ok_or(StorageError::ArithmeticOverflow)?;
                if src_end > cells.len() || src_end > cell_state.len() {
                    return Err(StorageError::Invariant("detached row extent out of bounds"));
                }
                page_cells.extend(
                    cells[src_start..src_end]
                        .iter()
                        .map(CellSource::materialize),
                );
                page_state.extend_from_slice(&cell_state[src_start..src_end]);
                let pad = cols - extent;
                if pad > 0 {
                    page_cells.resize(page_cells.len() + pad, Cell::default());
                    page_state.resize(page_state.len() + pad, CellState::default());
                }
                *dst_meta = row_meta;
            }
            let remaining_rows = PAGE_ROWS - active_in_page;
            if remaining_rows > 0 {
                let remaining_cells = remaining_rows * cols;
                page_cells.resize(page_cells.len() + remaining_cells, Cell::default());
                page_state.resize(page_state.len() + remaining_cells, CellState::default());
            }
            page_vec.push(Page {
                cells: page_cells,
                cell_state: page_state,
                meta,
            });
        }
        let mut detached = Self {
            pages: VecDeque::from(page_vec),
            head_row: 0,
            snapshot_cache: Default::default(),
            content_generation: crate::read_model::fresh_identity(),
            content_revision: 0,
            next_logical_line_id,
            visible_rows,
            cols,
            logical_visible_start: max_scrollback,
            scroll_count,
            view_offset: view_offset.min(scroll_count),
            damage_tracker: DamageTracker::new(visible_rows, cols),
            max_scrollback,
            max_history_bytes: limits.max_bytes,
            history_bytes: 0,
            history_start,
            producer_live_boundary: None,
        };
        detached.history_bytes = match precomputed_history_bytes {
            Some(bytes) => {
                #[cfg(any(debug_assertions, test))]
                {
                    let computed: usize = detached
                        .retained_rows()
                        .take(detached.scroll_count)
                        .map(|row| {
                            Self::row_source_bytes(row.cells, row.metadata.meaningful_extent)
                        })
                        .sum();
                    debug_assert_eq!(bytes, computed);
                }
                bytes
            }
            None => detached
                .retained_rows()
                .take(detached.scroll_count)
                .map(|row| Self::row_source_bytes(row.cells, row.metadata.meaningful_extent))
                .sum(),
        };
        Ok(detached)
    }

    #[cfg(test)]
    pub(crate) fn from_prepared_rows<C: CellSource>(
        retained: &[DetachedRow<C>],
        visible_rows: usize,
        cols: usize,
        limits: HistoryLimits,
        next_logical_line_id: u64,
        history_start: u64,
        view_offset: usize,
    ) -> Result<Self, StorageError> {
        let mut detached = Self::allocate_detached(
            retained.len(),
            visible_rows,
            cols,
            limits,
            next_logical_line_id,
            history_start,
            view_offset,
        )?;
        for (offset, row) in retained.iter().enumerate() {
            if row.cells.len() != cols || row.cell_state.len() != cols {
                return Err(StorageError::Invariant("detached row width mismatch"));
            }
            let (page_idx, row_in_page) = Self::page_coords(offset);
            let page = &mut detached.pages[page_idx];
            let start = row_in_page * cols;
            for (target, source) in page.cells[start..start + cols].iter_mut().zip(&row.cells) {
                *target = source.materialize();
            }
            page.cell_state[start..start + cols].copy_from_slice(&row.cell_state);
            page.meta.row_metadata[row_in_page] = row.metadata;
        }
        detached.history_bytes = detached
            .retained_rows()
            .take(detached.scroll_count)
            .map(|row| Self::row_source_bytes(row.cells, row.metadata.meaningful_extent))
            .sum();
        Ok(detached)
    }

    /// Copies only retained rows into final storage, after selecting row/byte eviction.
    pub(crate) fn prepare_history_limits(
        &self,
        limits: HistoryLimits,
    ) -> Result<Self, StorageError> {
        let mut dropped = self.scroll_count.saturating_sub(limits.max_rows);
        let mut bytes: usize = self
            .retained_rows()
            .skip(dropped)
            .take(self.scroll_count - dropped)
            .map(|row| Self::row_source_bytes(row.cells, row.metadata.meaningful_extent))
            .sum();
        for row in self
            .retained_rows()
            .skip(dropped)
            .take(self.scroll_count - dropped)
        {
            if bytes <= limits.max_bytes {
                break;
            }
            bytes -= Self::row_source_bytes(row.cells, row.metadata.meaningful_extent);
            dropped += 1;
        }
        let count = self.scroll_count + self.visible_rows - dropped;
        let history_start = self
            .history_start
            .checked_add(dropped as u64)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let mut detached = Self::allocate_detached(
            count,
            self.visible_rows,
            self.cols,
            limits,
            self.next_logical_line_id,
            history_start,
            self.view_offset,
        )?;
        let preceding = dropped
            .checked_sub(1)
            .and_then(|offset| self.retained_rows().nth(offset));
        for (offset, row) in self.retained_rows().skip(dropped).enumerate() {
            let (page_idx, row_in_page) = Self::page_coords(offset);
            let page = &mut detached.pages[page_idx];
            let start = row_in_page * self.cols;
            page.cells[start..start + self.cols].clone_from_slice(row.cells);
            page.cell_state[start..start + self.cols].copy_from_slice(row.cell_state);
            let mut metadata = row.metadata;
            if offset == 0
                && preceding
                    .is_some_and(|prior| prior.metadata.logical_line_id == metadata.logical_line_id)
            {
                metadata.head_truncated = true;
            }
            page.meta.row_metadata[row_in_page] = metadata;
        }
        detached.history_bytes = bytes;
        detached.producer_live_boundary = self.producer_live_boundary;
        Ok(detached)
    }

    /// Same-column height-only detached resize bypassing full logical decoding
    /// and repacking. Returns `Ok(None)` when the buffer contains soft-wrap gaps,
    /// blank trailing continuations, malformed cells, or a rejoined ConPTY
    /// boundary that require the full reflow path for exact equivalence.
    pub(crate) fn prepare_height_only_resize(
        &self,
        requested_rows: usize,
        active_count: usize,
        preserve_live_top: bool,
        limits: HistoryLimits,
        cursor_floors: &[(usize, usize)],
    ) -> Result<Option<HeightOnlyPrepared>, StorageError> {
        let target_rows = requested_rows.max(1);
        let cols = self.cols;
        let total_retained = self.scroll_count + self.visible_rows;
        let active_count = active_count.min(total_retained);
        if active_count == 0 {
            return Ok(None);
        }
        let source_live_top = self.scroll_count;
        let live_top = if preserve_live_top {
            source_live_top
        } else {
            0
        };
        let blank_count = target_rows.saturating_sub(active_count.saturating_sub(live_top));
        let total_rows = active_count
            .checked_add(blank_count)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let budget = limits
            .max_rows
            .checked_add(target_rows)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if preserve_live_top
            && self.producer_live_boundary.is_some()
            && total_rows.saturating_sub(target_rows) > live_top
        {
            return Ok(None);
        }

        let default_cell = Cell::default();
        // Compute effective (possibly trailing-space-trimmed) extent for the final
        // row of a logical line. Intermediate soft-wrapped rows keep all cells.
        let effective_extent = |idx: usize, row: super::RetainedRow<'_>, is_line_end: bool| {
            let ext = row.metadata.meaningful_extent.min(cols);
            // Under PreserveLiveTop, `pack_line` retains the full footprint of
            // history rows (`idx < source_live_top`) without trimming tail spaces.
            if !is_line_end || (preserve_live_top && idx < source_live_top) {
                return ext;
            }
            let cursor_floor = cursor_floors
                .iter()
                .filter(|&&(r, _)| r == idx)
                .map(|&(_, c)| (c + 1).min(ext))
                .max()
                .unwrap_or(0);
            let mut end = ext;
            while end > cursor_floor {
                let c = end - 1;
                if row.cells[c] == default_cell && row.cell_state[c].is_explicit() {
                    end -= 1;
                } else {
                    break;
                }
            }
            end
        };

        // Pass 1: metadata-only eligibility check (soft-wrap geometry and blank
        // trailing continuations). Only inspects cells on soft-wrapped rows.
        let mut prev_meta: Option<RowMetadata> = None;
        for (idx, row) in self.retained_rows_bounded(active_count).enumerate() {
            let meta = row.metadata;
            if let Some(prior) = prev_meta {
                if meta.soft_wrapped {
                    let expected_start = prior.logical_start.checked_add(prior.meaningful_extent);
                    if meta.logical_line_id != prior.logical_line_id
                        || expected_start != Some(meta.logical_start)
                    {
                        return Ok(None);
                    }
                    let ext = meta.meaningful_extent.min(cols);
                    if ext == 0 {
                        return Ok(None);
                    }
                    let first_width = usize::from(row.cells[0].grid_width().max(1));
                    if cols.saturating_sub(prior.meaningful_extent.min(cols)) >= first_width {
                        return Ok(None);
                    }
                    let cursor_floor = cursor_floors
                        .iter()
                        .filter(|&&(r, _)| r == idx)
                        .map(|&(_, c)| c + 1)
                        .max()
                        .unwrap_or(0);
                    let has_retained_tail = cursor_floor > 0
                        || (0..ext).rev().any(|c| {
                            row.cells[c] != default_cell || !row.cell_state[c].is_explicit()
                        });
                    if !has_retained_tail {
                        return Ok(None);
                    }
                }
            } else if meta.soft_wrapped && !meta.head_truncated {
                return Ok(None);
            }
            prev_meta = Some(meta);
        }

        let history_end = total_rows.saturating_sub(target_rows);
        debug_assert!(history_end <= active_count);
        let generation_base = self
            .newest_generation_exclusive()
            .ok_or(StorageError::ArithmeticOverflow)?;
        let next_logical_line_id = self
            .next_logical_line_id
            .checked_add(u64::try_from(blank_count).map_err(|_| StorageError::ArithmeticOverflow)?)
            .ok_or(StorageError::ArithmeticOverflow)?;

        // Check row-budget-dropped prefix for malformed wide cells / atom counts.
        let mut dropped = total_rows.saturating_sub(budget);
        let mut prefix_prev_meta: Option<RowMetadata> = None;
        let mut prefix_prev_atoms = 0usize;
        for row in self.retained_rows_bounded(dropped) {
            let Some(atoms) =
                validate_height_only_row(row, cols, prefix_prev_meta, prefix_prev_atoms)
            else {
                return Ok(None);
            };
            prefix_prev_meta = Some(row.metadata);
            prefix_prev_atoms = atoms;
        }

        // Pass 2: allocate, copy, validate wide cells/atoms, and sum history bytes in one pass.
        let build_detached = |drop_count: usize,
                              mut prev_m: Option<RowMetadata>,
                              mut prev_a: usize|
         -> Result<Option<(NormalBuf, usize)>, StorageError> {
            let retained_count = total_rows - drop_count;
            generation_base
                .checked_add(
                    u64::try_from(retained_count).map_err(|_| StorageError::ArithmeticOverflow)?,
                )
                .ok_or(StorageError::ArithmeticOverflow)?;
            let mut detached = Self::allocate_detached(
                retained_count,
                target_rows,
                cols,
                limits,
                next_logical_line_id,
                generation_base,
                0,
            )?;
            let preceding_line_id = prev_m.map(|m| m.logical_line_id);
            let mut iter = self
                .retained_rows_bounded(active_count)
                .enumerate()
                .skip(drop_count)
                .peekable();
            let mut copied = 0usize;
            let mut history_bytes = 0usize;
            while let Some((src_idx, row)) = iter.next() {
                let Some(atoms) = validate_height_only_row(row, cols, prev_m, prev_a) else {
                    return Ok(None);
                };
                prev_m = Some(row.metadata);
                prev_a = atoms;
                let is_line_end = !iter
                    .peek()
                    .is_some_and(|(_, next)| next.metadata.soft_wrapped);
                let ext = effective_extent(src_idx, row, is_line_end);
                if src_idx < history_end {
                    history_bytes = history_bytes
                        .checked_add(Self::row_source_bytes(row.cells, ext))
                        .ok_or(StorageError::ArithmeticOverflow)?;
                }
                let (page_idx, row_in_page) = Self::page_coords(copied);
                let page = &mut detached.pages[page_idx];
                let dst_start = row_in_page * cols;
                page.cells[dst_start..dst_start + ext].clone_from_slice(&row.cells[..ext]);
                page.cell_state[dst_start..dst_start + ext].copy_from_slice(&row.cell_state[..ext]);
                let mut metadata = row.metadata;
                metadata.meaningful_extent = ext;
                if copied == 0 && preceding_line_id == Some(metadata.logical_line_id) {
                    metadata.head_truncated = true;
                }
                page.meta.row_metadata[row_in_page] = metadata;
                copied += 1;
            }
            for blank_idx in 0..blank_count {
                let offset = copied + blank_idx;
                let (page_idx, row_in_page) = Self::page_coords(offset);
                detached.pages[page_idx].meta.row_metadata[row_in_page] = RowMetadata {
                    logical_line_id: LogicalLineId(self.next_logical_line_id + blank_idx as u64),
                    logical_start: 0,
                    logical_atom_start: 0,
                    meaningful_extent: 0,
                    soft_wrapped: false,
                    head_truncated: false,
                };
            }
            Ok(Some((detached, history_bytes)))
        };

        let Some((mut detached, mut history_bytes)) =
            build_detached(dropped, prefix_prev_meta, prefix_prev_atoms)?
        else {
            return Ok(None);
        };
        if history_bytes > limits.max_bytes {
            let mut extra = 0usize;
            for row in detached.retained_rows().take(history_end - dropped) {
                if history_bytes <= limits.max_bytes {
                    break;
                }
                history_bytes -= Self::row_source_bytes(row.cells, row.metadata.meaningful_extent);
                extra += 1;
            }
            for row in self.retained_rows_bounded(dropped + extra).skip(dropped) {
                let Some(atoms) =
                    validate_height_only_row(row, cols, prefix_prev_meta, prefix_prev_atoms)
                else {
                    return Ok(None);
                };
                prefix_prev_meta = Some(row.metadata);
                prefix_prev_atoms = atoms;
            }
            dropped += extra;
            let Some((rebuilt, rebuilt_bytes)) =
                build_detached(dropped, prefix_prev_meta, prefix_prev_atoms)?
            else {
                return Ok(None);
            };
            detached = rebuilt;
            history_bytes = rebuilt_bytes;
        }
        #[cfg(any(debug_assertions, test))]
        {
            let computed: usize = detached
                .retained_rows()
                .take(detached.scroll_count)
                .map(|row| Self::row_source_bytes(row.cells, row.metadata.meaningful_extent))
                .sum();
            debug_assert_eq!(history_bytes, computed);
        }
        detached.history_bytes = history_bytes;
        detached.producer_live_boundary = if preserve_live_top {
            self.producer_live_boundary
        } else {
            None
        };
        Ok(Some(HeightOnlyPrepared {
            normal: detached,
            dropped_rows: dropped,
            generation_base,
        }))
    }

    /// Rectangular policy writes directly into the final detached ring; no owned rows in between.
    pub(crate) fn prepare_rectangular_resize(
        &self,
        requested_rows: usize,
        requested_cols: usize,
    ) -> Result<Self, StorageError> {
        let rows = requested_rows.max(1);
        let cols = requested_cols.max(2);
        let copy_rows = self.visible_rows.min(rows);
        let copy_cols = self.cols.min(cols);
        let next = self
            .next_logical_line_id
            .checked_add((rows - copy_rows) as u64)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let history_start = self
            .newest_generation_exclusive()
            .ok_or(StorageError::ArithmeticOverflow)?;
        let mut detached = Self::allocate_detached(
            rows,
            rows,
            cols,
            HistoryLimits {
                max_rows: 0,
                max_bytes: 0,
            },
            next,
            history_start,
            0,
        )?;
        for (index, source) in self
            .retained_rows()
            .skip(self.scroll_count)
            .take(copy_rows)
            .enumerate()
        {
            let (page_idx, row_in_page) = Self::page_coords(index);
            let page = &mut detached.pages[page_idx];
            let start = row_in_page * cols;
            let cells = &mut page.cells[start..start + cols];
            let states = &mut page.cell_state[start..start + cols];
            cells[..copy_cols].clone_from_slice(&source.cells[..copy_cols]);
            states[..copy_cols].copy_from_slice(&source.cell_state[..copy_cols]);
            Self::normalize_wide_row(cells, states);
            let mut metadata = source.metadata;
            metadata.meaningful_extent = states
                .iter()
                .rposition(|s| s.is_meaningful())
                .map_or(0, |col| col + 1);
            page.meta.row_metadata[row_in_page] = metadata;
        }
        for index in copy_rows..rows {
            detached.row_metadata_mut(index).logical_line_id =
                LogicalLineId(self.next_logical_line_id + (index - copy_rows) as u64);
        }
        let mut previous: Option<(RowMetadata, usize)> = None;
        for index in 0..rows {
            let (page_idx, row_in_page) = Self::page_coords(index);
            let page = &mut detached.pages[page_idx];
            let row = &mut page.meta.row_metadata[row_in_page];
            let start = row_in_page * cols;
            let atom_count = page.cells[start..start + row.meaningful_extent]
                .iter()
                .filter(|cell| !cell.wide_continuation)
                .count();
            if row.soft_wrapped {
                if let Some((prior, count)) = previous
                    && row.logical_line_id == prior.logical_line_id
                {
                    row.logical_start = prior
                        .logical_start
                        .checked_add(prior.meaningful_extent)
                        .ok_or(StorageError::ArithmeticOverflow)?;
                    row.logical_atom_start = prior
                        .logical_atom_start
                        .checked_add(count)
                        .ok_or(StorageError::ArithmeticOverflow)?;
                } else {
                    row.head_truncated = true;
                }
            }
            previous = Some((*row, atom_count));
        }
        detached.mark_all_dirty();
        Ok(detached)
    }

    pub(super) fn allocate_detached(
        retained_count: usize,
        visible_rows: usize,
        cols: usize,
        limits: HistoryLimits,
        mut next_logical_line_id: u64,
        history_start: u64,
        view_offset: usize,
    ) -> Result<Self, StorageError> {
        let max_scrollback = limits.max_rows;

        let logical_rows = max_scrollback
            .checked_add(visible_rows)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if visible_rows == 0
            || cols == 0
            || retained_count < visible_rows
            || retained_count > logical_rows
        {
            return Err(StorageError::Invariant("invalid detached ring dimensions"));
        }
        logical_rows
            .checked_mul(cols)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let scroll_count = retained_count - visible_rows;
        let pages_needed = retained_count.div_ceil(PAGE_ROWS).max(1);
        // Reserve the same logical IDs as a fully allocated ring, even for absent slots.
        next_logical_line_id = next_logical_line_id
            .checked_add((logical_rows - retained_count) as u64)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let retained_generation_count =
            u64::try_from(retained_count).map_err(|_| StorageError::ArithmeticOverflow)?;
        history_start
            .checked_add(retained_generation_count)
            .ok_or(StorageError::ArithmeticOverflow)?;

        let mut page_vec = Vec::new();
        page_vec
            .try_reserve_exact(pages_needed)
            .map_err(|_| StorageError::AllocationFailed)?;
        for _ in 0..pages_needed {
            page_vec.push(Page::try_new(cols)?);
        }
        for idx in 0..retained_count {
            let id = LogicalLineId(next_logical_line_id);
            next_logical_line_id = next_logical_line_id
                .checked_add(1)
                .ok_or(StorageError::ArithmeticOverflow)?;
            let (page_idx, row_in_page) = Self::page_coords(idx);
            page_vec[page_idx].meta.row_metadata[row_in_page].logical_line_id = id;
        }
        let pages = VecDeque::from(page_vec);

        Ok(Self {
            pages,
            head_row: 0,
            snapshot_cache: Default::default(),
            content_generation: crate::read_model::fresh_identity(),
            content_revision: 0,
            next_logical_line_id,
            visible_rows,
            cols,
            logical_visible_start: max_scrollback,
            scroll_count,
            view_offset: view_offset.min(scroll_count),
            damage_tracker: DamageTracker::new(visible_rows, cols),
            max_scrollback,
            max_history_bytes: limits.max_bytes,
            history_bytes: 0,
            history_start,
            producer_live_boundary: None,
        })
    }
}

fn validate_height_only_row(
    row: super::RetainedRow<'_>,
    cols: usize,
    prev_meta: Option<RowMetadata>,
    prev_atoms: usize,
) -> Option<usize> {
    if let Some(prior) = prev_meta
        && row.metadata.soft_wrapped
        && row.metadata.logical_atom_start != prior.logical_atom_start.checked_add(prev_atoms)?
    {
        return None;
    }
    let ext = row.metadata.meaningful_extent.min(cols);
    let mut col = 0usize;
    let mut atom_count = 0usize;
    while col < ext {
        let cell = &row.cells[col];
        if cell.wide_continuation {
            return None;
        }
        let width = cell.grid_width();
        if width == 2 {
            if col + 1 >= ext || !row.cells[col + 1].wide_continuation {
                return None;
            }
            col += 2;
        } else {
            col += 1;
        }
        atom_count += 1;
    }
    Some(atom_count)
}
