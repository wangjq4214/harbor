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

impl NormalBuf {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_prepared_flat<C: CellSource>(
        cells: &[C],
        cell_state: &[CellState],
        metadata: &[RowMetadata],
        visible_rows: usize,
        cols: usize,
        limits: HistoryLimits,
        next_logical_line_id: u64,
        history_start: u64,
        view_offset: usize,
        precomputed_history_bytes: Option<usize>,
    ) -> Result<Self, StorageError> {
        let expected_cells = metadata
            .len()
            .checked_mul(cols)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if cells.len() != expected_cells || cell_state.len() != expected_cells {
            return Err(StorageError::Invariant("detached row width mismatch"));
        }
        let mut detached = Self::allocate_detached(
            metadata.len(),
            visible_rows,
            cols,
            limits,
            next_logical_line_id,
            history_start,
            view_offset,
        )?;
        for (offset, row_meta) in metadata.iter().enumerate() {
            let (page_idx, row_in_page) = Self::page_coords(offset);
            let page = &mut detached.pages[page_idx];
            let src_start = offset * cols;
            let dst_start = row_in_page * cols;
            // `allocate_detached` initializes every page with default cells and
            // cell states, so trailing padding beyond `meaningful_extent` stays default.
            let extent = row_meta.meaningful_extent.min(cols);
            for (target, source) in page.cells[dst_start..dst_start + extent]
                .iter_mut()
                .zip(&cells[src_start..src_start + extent])
            {
                *target = source.materialize();
            }
            page.cell_state[dst_start..dst_start + extent]
                .copy_from_slice(&cell_state[src_start..src_start + extent]);
            page.meta.row_metadata[row_in_page] = *row_meta;
        }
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
