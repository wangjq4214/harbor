use crate::normal_buf::{CellState, LogicalLineId, RowMetadata};

use super::PreparationError;
use super::projection::ProjectedCell;

pub(super) struct FlatProjectedRows<'a> {
    pub(super) cells: Vec<ProjectedCell<'a>>,
    pub(super) cell_state: Vec<CellState>,
    pub(super) row_offsets: Vec<usize>,
    pub(super) metadata: Vec<RowMetadata>,
    pub(super) row_source_bytes: Vec<usize>,
}

impl<'a> FlatProjectedRows<'a> {
    pub(super) fn with_capacity_rows(
        cols: usize,
        est_rows: usize,
    ) -> Result<Self, PreparationError> {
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
    pub(super) fn len(&self) -> usize {
        self.metadata.len()
    }

    pub(super) fn try_reserve_rows(&mut self, additional: usize) -> Result<(), PreparationError> {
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

    pub(super) fn push_blank(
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
    pub(super) fn try_reserve_cells(&mut self, additional: usize) -> Result<(), PreparationError> {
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
