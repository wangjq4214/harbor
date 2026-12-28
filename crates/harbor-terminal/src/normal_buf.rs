use crate::damage::{DamageTracker, DirtyRange};
use crate::screen::Cell;
use harbor_config::HistoryLimits;
use std::collections::VecDeque;
use std::ops::Range;

mod copy;
mod preparation;
#[cfg(test)]
pub(crate) use preparation::DetachedRow;
pub(crate) use preparation::{CellSource, PreparedFlatBuffer, StorageError};

pub(super) const PAGE_SHIFT: usize = 6;
pub(super) const PAGE_ROWS: usize = 1 << PAGE_SHIFT;
pub(super) const PAGE_MASK: usize = PAGE_ROWS - 1;

/// Stable identity of retained content belonging to one logical terminal line.
///
/// IDs are local to one `NormalBuf`; they are never derived from ring positions
/// and are never reused by that buffer.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LogicalLineId(pub u64);

/// Original ConPTY live-top split point when a non-cursor boundary line was
/// visually rejoined across history and live rows on widen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProducerLiveBoundary {
    pub(crate) logical_line_id: LogicalLineId,
    pub(crate) atom_offset: usize,
}

/// Metadata carried atomically with one physical ring row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RowMetadata {
    pub(crate) logical_line_id: LogicalLineId,
    /// Absolute cell offset of this physical row within its logical line.
    pub(crate) logical_start: usize,
    /// Absolute logical-atom offset of this physical row within its logical line.
    pub(crate) logical_atom_start: usize,
    pub(crate) meaningful_extent: usize,
    pub(crate) soft_wrapped: bool,
    pub(crate) head_truncated: bool,
}

/// Compact retained-content provenance for one cell.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct CellState(u8);

impl CellState {
    const EXPLICIT: u8 = 1 << 0;
    const STYLE_VISIBLE: u8 = 1 << 1;

    fn explicit(cell: &Cell) -> Self {
        Self(Self::EXPLICIT | Self::style_visible_bit(cell))
    }

    pub(crate) fn erase(cell: &Cell) -> Self {
        Self(Self::style_visible_bit(cell))
    }

    fn fresh_fill(cell: &Cell) -> Self {
        if cell.ch != ' ' || cell.wide_continuation || cell.hyperlink().is_some() {
            Self::explicit(cell)
        } else {
            Self::erase(cell)
        }
    }

    fn with_recomputed_style(self, cell: &Cell) -> Self {
        Self((self.0 & Self::EXPLICIT) | Self::style_visible_bit(cell))
    }

    fn style_visible_bit(cell: &Cell) -> u8 {
        if cell.is_visibly_meaningful_blank() {
            Self::STYLE_VISIBLE
        } else {
            0
        }
    }

    pub(crate) fn is_meaningful(self) -> bool {
        self.0 != 0
    }

    pub(crate) fn is_explicit(self) -> bool {
        self.0 & Self::EXPLICIT != 0
    }
}

/// Semantic view of one retained ring row in generation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RetainedRow<'a> {
    pub(crate) generation: u64,
    pub(crate) metadata: RowMetadata,
    pub(crate) cells: &'a [Cell],
    pub(crate) cell_state: &'a [CellState],
}

impl RowMetadata {
    const fn placeholder() -> Self {
        Self {
            logical_line_id: LogicalLineId(0),
            logical_start: 0,
            logical_atom_start: 0,
            meaningful_extent: 0,
            soft_wrapped: false,
            head_truncated: false,
        }
    }
}

/// Per-row metadata and versions boxed once per page so `Page` itself stays
/// compact in `VecDeque<Page>` with 1-hop access to `cells` and `cell_state`.
#[derive(Clone, Debug)]
pub(super) struct PageMeta {
    pub(super) row_metadata: [RowMetadata; PAGE_ROWS],
    pub(super) row_versions: [u64; PAGE_ROWS],
}

/// Fixed-height storage page (`PAGE_ROWS` rows) for `NormalBuf`.
#[derive(Clone, Debug)]
pub(super) struct Page {
    pub(super) cells: Vec<Cell>,
    pub(super) cell_state: Vec<CellState>,
    pub(super) meta: Box<PageMeta>,
}

impl Page {
    pub(super) fn try_new(cols: usize) -> Result<Self, StorageError> {
        let cell_count = PAGE_ROWS
            .checked_mul(cols)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(cell_count)
            .map_err(|_| StorageError::AllocationFailed)?;
        cells.resize(cell_count, Cell::default());

        let mut cell_state = Vec::new();
        cell_state
            .try_reserve_exact(cell_count)
            .map_err(|_| StorageError::AllocationFailed)?;
        cell_state.resize(cell_count, CellState::default());

        Ok(Self {
            cells,
            cell_state,
            meta: Box::new(PageMeta {
                row_metadata: [RowMetadata::placeholder(); PAGE_ROWS],
                row_versions: [0; PAGE_ROWS],
            }),
        })
    }

    pub(super) fn new(cols: usize) -> Self {
        Self::try_new(cols).expect("allocate terminal history page")
    }

    pub(super) fn clear_rows(&mut self, rows: Range<usize>, cols: usize) {
        if rows.is_empty() {
            return;
        }
        let cell_start = rows.start * cols;
        let cell_end = rows.end * cols;
        self.cells[cell_start..cell_end].fill(Cell::default());
        self.cell_state[cell_start..cell_end].fill(CellState::default());
        self.meta.row_versions[rows].fill(0);
    }
}

/// Paged ring-buffer backed scrollback buffer.
///
/// Storage is a `VecDeque<Page>` of fixed `PAGE_ROWS` (64-row) pages.
/// Retained rows start at `head_row` within `pages[0]`, followed contiguously by
/// `scroll_count` scrollback rows and `visible_rows` live rows. Advancing on
/// full-screen scroll is strictly O(1) without bulk reallocation or rotation.
#[derive(Clone, Debug)]
pub struct NormalBuf {
    /// Fixed-height storage pages (`PAGE_ROWS` rows each).
    pages: VecDeque<Page>,
    /// Row offset (`0..PAGE_ROWS`) of `history_start` within `pages[0]`.
    head_row: usize,
    /// Read-model generation and semantic revisions, independent of renderer damage.
    content_generation: u64,
    content_revision: u64,
    /// Visible projection cache; never uses or consumes damage as freshness.
    snapshot_cache: std::cell::RefCell<crate::snapshot::SnapshotCache>,
    /// Next never-before-issued logical line identity.
    next_logical_line_id: u64,
    /// Viewport height (visible row count).
    visible_rows: usize,
    /// Number of columns.
    cols: usize,
    /// Public ring coordinates are independent of backing storage growth.
    logical_visible_start: usize,
    /// Number of saved scrollback rows (0 ..= max_scrollback).
    scroll_count: usize,
    /// View offset from live bottom: 0 = bottom (live), >0 = scrolled back.
    view_offset: usize,
    /// Damage tracker.
    damage_tracker: DamageTracker,
    /// Maximum physical scrollback row count.
    max_scrollback: usize,
    max_history_bytes: usize,
    history_bytes: usize,
    /// Monotonically increasing scrollback generation base.
    /// Incremented when scrollback eviction drops old rows.
    history_start: u64,
    /// Producer's true live-top offset after rejoining a cross-boundary line.
    producer_live_boundary: Option<ProducerLiveBoundary>,
}

// Compare retained content in generation order, not spare capacity or physical
// offsets: identical scrolls can grow the ring differently when batched.
impl PartialEq for NormalBuf {
    fn eq(&self, other: &Self) -> bool {
        self.next_logical_line_id == other.next_logical_line_id
            && self.visible_rows == other.visible_rows
            && self.cols == other.cols
            && self.logical_visible_start == other.logical_visible_start
            && self.scroll_count == other.scroll_count
            && self.view_offset == other.view_offset
            && self.damage_tracker == other.damage_tracker
            && self.max_scrollback == other.max_scrollback
            && self.max_history_bytes == other.max_history_bytes
            && self.history_bytes == other.history_bytes
            && self.history_start == other.history_start
            && self.producer_live_boundary == other.producer_live_boundary
            && self.retained_rows().eq(other.retained_rows())
    }
}
impl Eq for NormalBuf {}
impl NormalBuf {
    #[inline]
    pub(super) fn page_coords(idx: usize) -> (usize, usize) {
        (idx >> PAGE_SHIFT, idx & PAGE_MASK)
    }

    #[inline]
    pub(super) fn live_row_idx(&self, display_row: usize) -> usize {
        debug_assert!(display_row < self.visible_rows);
        self.head_row + self.scroll_count + display_row
    }

    #[inline]
    fn viewport_row_idx(&self, display_row: usize) -> usize {
        debug_assert!(display_row < self.visible_rows);
        self.head_row + self.scroll_count - self.view_offset + display_row
    }

    #[inline]
    fn generation_row_idx(&self, generation: u64) -> Option<usize> {
        if generation < self.history_start {
            return None;
        }
        let offset = (generation - self.history_start) as usize;
        if offset >= self.scroll_count + self.visible_rows {
            return None;
        }
        Some(self.head_row + offset)
    }

    #[inline]
    fn row_metadata_at(&self, idx: usize) -> RowMetadata {
        let (page_idx, row_in_page) = Self::page_coords(idx);
        self.pages[page_idx].meta.row_metadata[row_in_page]
    }

    #[inline]
    fn row_metadata_mut(&mut self, idx: usize) -> &mut RowMetadata {
        let (page_idx, row_in_page) = Self::page_coords(idx);
        &mut self.pages[page_idx].meta.row_metadata[row_in_page]
    }

    #[inline]
    fn row_slices(&self, idx: usize) -> (&[Cell], &[CellState], &RowMetadata) {
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let page = &self.pages[page_idx];
        let start = row_in_page * self.cols;
        (
            &page.cells[start..start + self.cols],
            &page.cell_state[start..start + self.cols],
            &page.meta.row_metadata[row_in_page],
        )
    }

    pub(crate) fn snapshot_cells(&self) -> crate::snapshot::SnapshotCells {
        self.snapshot_cache.borrow_mut().project(self)
    }

    #[inline]
    fn touch_row_idx(&mut self, idx: usize) {
        if let Some(boundary) = self.producer_live_boundary
            && (idx == self.head_row + self.scroll_count
                || self.row_metadata_at(idx).logical_line_id == boundary.logical_line_id)
        {
            self.producer_live_boundary = None;
        }
        self.content_revision = self
            .content_revision
            .checked_add(1)
            .expect("terminal content revision exhausted");
        let (page_idx, row_in_page) = Self::page_coords(idx);
        self.pages[page_idx].meta.row_versions[row_in_page] = self.content_revision;
    }

    pub(crate) fn producer_live_boundary(&self) -> Option<ProducerLiveBoundary> {
        self.producer_live_boundary
    }

    pub(crate) fn set_producer_live_boundary(&mut self, boundary: Option<ProducerLiveBoundary>) {
        self.producer_live_boundary = boundary;
    }

    pub(crate) fn content_generation(&self) -> u64 {
        self.content_generation
    }
    pub(crate) fn content_revision(&self) -> u64 {
        self.content_revision
    }

    /// Constant-time retained row access; no preceding row decoding or allocation.
    #[inline]
    pub(crate) fn retained_row(&self, generation: u64) -> Option<RetainedRow<'_>> {
        let idx = self.generation_row_idx(generation)?;
        let (cells, cell_state, metadata) = self.row_slices(idx);
        Some(RetainedRow {
            generation,
            metadata: *metadata,
            cells,
            cell_state,
        })
    }

    #[inline]
    pub(crate) fn row_version(&self, generation: u64) -> Option<u64> {
        let idx = self.generation_row_idx(generation)?;
        let (page_idx, row_in_page) = Self::page_coords(idx);
        Some(self.pages[page_idx].meta.row_versions[row_in_page])
    }

    #[cfg(test)]
    pub fn new(rows: usize, cols: usize) -> Self {
        Self::with_history_limits(rows, cols, HistoryLimits::default())
    }

    pub fn with_history_limits(rows: usize, cols: usize, limits: HistoryLimits) -> Self {
        assert!(limits.is_valid(), "invalid history limits");
        let rows = rows.max(1);
        let cols = cols.max(1);
        let logical_rows = limits
            .max_rows
            .checked_add(rows)
            .expect("terminal row count overflow");
        logical_rows
            .checked_mul(cols)
            .expect("terminal cell count overflow");
        Self::allocate_detached(rows, rows, cols, limits, 0, 0, 0)
            .expect("allocate initial terminal ring")
    }

    #[cfg(test)]
    fn with_max_scrollback(rows: usize, cols: usize, max_scrollback: usize) -> Self {
        Self::with_history_limits(
            rows,
            cols,
            HistoryLimits {
                max_rows: max_scrollback,
                ..HistoryLimits::default()
            },
        )
    }
    #[cfg(test)]
    pub(crate) fn new_for_test(rows: usize, cols: usize, max_scrollback: usize) -> Self {
        Self::with_max_scrollback(rows, cols, max_scrollback)
    }

    // ── read-only accessors ─────────────────────────────────────────

    pub fn rows(&self) -> usize {
        self.visible_rows
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    pub fn scroll_count(&self) -> usize {
        self.scroll_count
    }

    #[cfg(test)]
    pub(crate) fn allocated_cell_capacity(&self) -> usize {
        self.pages.iter().map(|page| page.cells.capacity()).sum()
    }

    #[cfg(test)]
    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn history_start(&self) -> u64 {
        self.history_start
    }
    #[cfg(test)]
    pub(crate) fn max_scrollback(&self) -> usize {
        self.max_scrollback
    }
    pub fn history_limits(&self) -> HistoryLimits {
        HistoryLimits {
            max_rows: self.max_scrollback,
            max_bytes: self.max_history_bytes,
        }
    }

    pub fn history_content_bytes(&self) -> usize {
        self.history_bytes
    }

    /// Only retained source cells count: unwritten tail padding and wide continuation
    /// slots have no source bytes. Interior and explicit/styled spaces do count.
    pub(crate) fn row_source_bytes<C: CellSource>(cells: &[C], extent: usize) -> usize {
        cells[..extent].iter().map(CellSource::source_bytes).sum()
    }

    #[inline]
    fn row_source_bytes_at(&self, idx: usize) -> usize {
        let (cells, _, metadata) = self.row_slices(idx);
        Self::row_source_bytes(cells, metadata.meaningful_extent)
    }

    fn evict_oldest_history_row(&mut self, recycled: &mut Option<Page>) {
        debug_assert!(self.scroll_count > 0);
        let oldest_idx = self.head_row;
        let next_idx = self.head_row + 1;
        self.history_bytes -= self.row_source_bytes_at(oldest_idx);
        if (next_idx >> PAGE_SHIFT) < self.pages.len()
            && self.row_metadata_at(oldest_idx).logical_line_id
                == self.row_metadata_at(next_idx).logical_line_id
            && self.row_metadata_at(next_idx).soft_wrapped
        {
            self.row_metadata_mut(next_idx).head_truncated = true;
            self.touch_row_idx(next_idx);
        }
        // Release evicted suffix allocations as well as removing their identity.
        let (page_idx, row_in_page) = Self::page_coords(oldest_idx);
        let start = row_in_page * self.cols;
        let page = &mut self.pages[page_idx];
        page.cells[start..start + self.cols].fill(Cell::default());
        page.cell_state[start..start + self.cols].fill(CellState::default());
        // Even deleting independent hard lines changes the retained read/search scope.
        self.touch_row_idx(oldest_idx);
        self.scroll_count -= 1;
        self.history_start += 1;
        self.head_row += 1;
        if self.head_row == PAGE_ROWS {
            self.head_row = 0;
            if let Some(page) = self.pages.pop_front() {
                *recycled = Some(page);
            }
        }
    }

    fn enforce_history_limits_with_recycle(&mut self, recycled: &mut Option<Page>) {
        while self.scroll_count > 0
            && (self.scroll_count > self.max_scrollback
                || self.history_bytes > self.max_history_bytes)
        {
            self.evict_oldest_history_row(recycled);
        }
        self.view_offset = self.view_offset.min(self.scroll_count);
    }

    #[cfg(test)]
    fn enforce_history_limits(&mut self) {
        let mut none = None;
        self.enforce_history_limits_with_recycle(&mut none);
    }

    /// Erases saved rows without moving or replacing the live grid or its identities.
    pub(crate) fn clear_scrollback(&mut self) {
        if self.scroll_count == 0 {
            self.view_offset = 0;
            return;
        }
        let last_hist_idx = self.head_row + self.scroll_count - 1;
        let live_top_idx = self.head_row + self.scroll_count;
        if self.row_metadata_at(last_hist_idx).logical_line_id
            == self.row_metadata_at(live_top_idx).logical_line_id
            && self.row_metadata_at(live_top_idx).soft_wrapped
        {
            self.row_metadata_mut(live_top_idx).head_truncated = true;
            self.touch_row_idx(live_top_idx);
        }
        // Advancing revision invalidates retained read/search scope across cleared history.
        self.touch_row_idx(last_hist_idx);

        self.history_start += self.scroll_count as u64;
        self.history_bytes = 0;
        self.view_offset = 0;

        let new_head = self.head_row + self.scroll_count;
        let drop_front = new_head >> PAGE_SHIFT;
        for _ in 0..drop_front {
            self.pages.pop_front();
        }
        self.head_row = new_head & PAGE_MASK;
        self.scroll_count = 0;
        self.pages[0].clear_rows(0..self.head_row, self.cols);
        let needed_pages = ((self.head_row + self.visible_rows - 1) >> PAGE_SHIFT) + 1;
        while self.pages.len() > needed_pages {
            self.pages.pop_back();
        }
        self.mark_all_dirty();
    }

    pub(crate) fn fill_is_meaningful(cell: Cell) -> bool {
        CellState::fresh_fill(&cell).is_meaningful()
    }

    // ── row/col accessors (for write_char, avoiding manual index math) ──

    fn allocate_logical_line_id(&mut self) -> LogicalLineId {
        let id = LogicalLineId(self.next_logical_line_id);
        self.next_logical_line_id = self
            .next_logical_line_id
            .checked_add(1)
            .expect("logical line ID space exhausted");
        id
    }

    fn fresh_metadata(&mut self) -> RowMetadata {
        RowMetadata {
            logical_line_id: self.allocate_logical_line_id(),
            logical_start: 0,
            logical_atom_start: 0,
            meaningful_extent: 0,
            soft_wrapped: false,
            head_truncated: false,
        }
    }

    fn normalize_wide_row(cells: &mut [Cell], states: &mut [CellState]) {
        let mut col = 0;
        while col < cells.len() {
            if cells[col].wide_continuation {
                cells[col] = Cell::default();
                states[col] = CellState::default();
                col += 1;
            } else if cells[col].grid_width() == 2 {
                if col + 1 < cells.len() && cells[col + 1].wide_continuation {
                    col += 2;
                } else {
                    cells[col] = Cell::default();
                    states[col] = CellState::default();
                    col += 1;
                }
            } else {
                col += 1;
            }
        }
    }

    #[inline]
    fn recompute_row_extent_at(&mut self, idx: usize) {
        self.touch_row_idx(idx);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let start = row_in_page * self.cols;
        let page = &mut self.pages[page_idx];
        let extent = page.cell_state[start..start + self.cols]
            .iter()
            .rposition(|state| state.is_meaningful())
            .map_or(0, |col| col + 1);
        page.meta.row_metadata[row_in_page].meaningful_extent = extent;
    }

    fn logical_atom_count(&self, idx: usize) -> usize {
        let (cells, _, metadata) = self.row_slices(idx);
        let extent = metadata.meaningful_extent.min(self.cols);
        cells[..extent]
            .iter()
            .filter(|cell| !cell.wide_continuation)
            .count()
    }

    pub(crate) fn live_row_logical_atom_count(&self, display_row: usize) -> usize {
        self.logical_atom_count(self.live_row_idx(display_row))
    }

    pub(crate) fn recompute_row_extent(&mut self, display_row: usize) {
        let idx = self.live_row_idx(display_row);
        self.recompute_row_extent_at(idx);
    }

    /// Metadata for a displayed row, including the current scrollback offset.
    pub(crate) fn row_metadata(&self, display_row: usize) -> RowMetadata {
        debug_assert!(display_row < self.visible_rows);
        self.row_metadata_at(self.viewport_row_idx(display_row))
    }

    /// Metadata for the live writable row, independent of the displayed scrollback offset.
    pub(crate) fn live_row_metadata(&self, display_row: usize) -> RowMetadata {
        debug_assert!(display_row < self.visible_rows);
        self.row_metadata_at(self.live_row_idx(display_row))
    }

    #[cfg(test)]
    pub(crate) fn cell_state(&self, display_row: usize, col: usize) -> CellState {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        let idx = self.viewport_row_idx(display_row);
        let (_, cell_state, _) = self.row_slices(idx);
        cell_state[col]
    }

    pub(crate) fn live_cell_state(&self, display_row: usize, col: usize) -> CellState {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        let idx = self.live_row_idx(display_row);
        let (_, cell_state, _) = self.row_slices(idx);
        cell_state[col]
    }

    #[cfg(test)]
    pub(crate) fn cell_is_meaningful(&self, display_row: usize, col: usize) -> bool {
        self.cell_state(display_row, col).is_meaningful()
    }

    /// Restores identity and offsets for a contiguous live soft-wrapped chain.
    /// The replaced row remains a hard boundary while continuations are rebased
    /// onto its new identity.
    pub(crate) fn repair_following_soft_chain(&mut self, display_row: usize) {
        let mut next_row = display_row + 1;
        if next_row >= self.visible_rows {
            return;
        }

        let mut source = self.live_row_metadata(display_row);
        while next_row < self.visible_rows && self.live_row_metadata(next_row).soft_wrapped {
            let idx = self.live_row_idx(next_row);
            let logical_start = source
                .logical_start
                .checked_add(source.meaningful_extent)
                .expect("logical line cell offset overflow");
            let logical_atom_start = source
                .logical_atom_start
                .checked_add(self.logical_atom_count(self.live_row_idx(next_row - 1)))
                .expect("logical line atom offset overflow");
            self.touch_row_idx(idx);
            let metadata = self.row_metadata_mut(idx);
            metadata.logical_line_id = source.logical_line_id;
            metadata.logical_start = logical_start;
            metadata.logical_atom_start = logical_atom_start;
            metadata.soft_wrapped = true;
            metadata.head_truncated = false;
            source = *metadata;
            next_row += 1;
        }
    }

    /// Gives an actually-entered row an independent hard-line identity.
    pub(crate) fn begin_hard_line(&mut self, display_row: usize) {
        let idx = self.live_row_idx(display_row);
        let extent = self.row_metadata_at(idx).meaningful_extent;
        let mut metadata = self.fresh_metadata();
        metadata.meaningful_extent = extent;
        *self.row_metadata_mut(idx) = metadata;
        self.touch_row_idx(idx);
        self.repair_following_soft_chain(display_row);
    }

    /// Severs a continuation whose predecessor did not move with it.
    /// Existing hard-line identities remain stable for content anchors.
    pub(crate) fn sever_soft_wrap(&mut self, display_row: usize) {
        if self.live_row_metadata(display_row).soft_wrapped {
            self.begin_hard_line(display_row);
        }
    }

    /// Severs the unchanged row after a region whose last row was replaced.
    pub(crate) fn sever_soft_wrap_after(&mut self, display_row: usize) {
        if let Some(next_row) = display_row
            .checked_add(1)
            .filter(|row| *row < self.visible_rows)
        {
            self.sever_soft_wrap(next_row);
        }
    }

    /// Binds an actually-entered row to the source logical line after autowrap.
    pub(crate) fn continue_logical_line(
        &mut self,
        display_row: usize,
        source: RowMetadata,
        source_atom_count: usize,
    ) {
        let idx = self.live_row_idx(display_row);
        self.touch_row_idx(idx);
        let metadata = self.row_metadata_mut(idx);
        *metadata = RowMetadata {
            logical_line_id: source.logical_line_id,
            logical_start: source
                .logical_start
                .checked_add(source.meaningful_extent)
                .expect("logical line offset overflow"),
            logical_atom_start: source
                .logical_atom_start
                .checked_add(source_atom_count)
                .expect("logical line atom offset overflow"),
            meaningful_extent: metadata.meaningful_extent,
            soft_wrapped: true,
            head_truncated: false,
        };
        self.repair_following_soft_chain(display_row);
    }

    #[inline]
    pub(crate) fn write_cell(
        &mut self,
        display_row: usize,
        col: usize,
        cell: Cell,
        state: CellState,
    ) {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        let idx = self.live_row_idx(display_row);
        let live_top_idx = self.head_row + self.scroll_count;
        let cols = self.cols;
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let cell_index = row_in_page * cols + col;
        self.content_revision = self
            .content_revision
            .checked_add(1)
            .expect("terminal content revision exhausted");
        let revision = self.content_revision;
        let page = &mut self.pages[page_idx];
        page.cells[cell_index] = cell;
        page.cell_state[cell_index] = state;
        page.meta.row_versions[row_in_page] = revision;
        let meta = &mut page.meta.row_metadata[row_in_page];
        if let Some(boundary) = self.producer_live_boundary
            && (idx == live_top_idx || meta.logical_line_id == boundary.logical_line_id)
        {
            self.producer_live_boundary = None;
        }
        if state.is_meaningful() {
            if col + 1 > meta.meaningful_extent {
                meta.meaningful_extent = col + 1;
            }
        } else if col + 1 >= meta.meaningful_extent {
            let row_start = row_in_page * cols;
            meta.meaningful_extent = page.cell_state[row_start..row_start + cols]
                .iter()
                .rposition(|s| s.is_meaningful())
                .map_or(0, |c| c + 1);
        }
        self.mark_range_dirty(display_row, col, col + 1);
    }

    #[inline]
    pub(crate) fn write_meaningful_cell(&mut self, display_row: usize, col: usize, cell: Cell) {
        let state = CellState::explicit(&cell);
        self.write_cell(display_row, col, cell, state);
    }

    /// Writes a contiguous prefix of printable ASCII bytes onto `display_row`
    /// starting at `start_col` within `start_col..=right_limit`, stopping before
    /// any existing non-ASCII or wide/continuation cell. Returns the number of
    /// cells written (`0` if the leading target cell requires wide cleanup).
    #[inline]
    pub(crate) fn write_ascii_run(
        &mut self,
        display_row: usize,
        start_col: usize,
        bytes: &[u8],
        template: &Cell,
        right_limit: usize,
    ) -> usize {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(start_col <= right_limit && right_limit < self.cols);
        debug_assert!(!bytes.is_empty());

        let max_len = bytes.len().min(right_limit - start_col + 1);
        let idx = self.live_row_idx(display_row);
        let live_top_idx = self.head_row + self.scroll_count;
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let cell_start = row_in_page * self.cols + start_col;

        let page = &mut self.pages[page_idx];
        let clean_len = page.cells[cell_start..cell_start + max_len]
            .iter()
            .take_while(|c| !c.wide_continuation && c.width <= 1 && c.ch.is_ascii())
            .count();
        if clean_len == 0 {
            return 0;
        }

        let non_space_state = CellState::explicit(template);
        let space_cell = Cell {
            ch: ' ',
            bg: template.bg,
            attrs: template.attrs,
            ..Cell::default()
        };
        let space_state = CellState::explicit(&space_cell);

        let dst_cells = &mut page.cells[cell_start..cell_start + clean_len];
        let src_bytes = &bytes[..clean_len];
        if template.extra.is_none() {
            for (dst, &b) in dst_cells.iter_mut().zip(src_bytes) {
                *dst = Cell {
                    ch: b as char,
                    width: 1,
                    isolated_mark: false,
                    wide_continuation: false,
                    fg: template.fg,
                    bg: template.bg,
                    attrs: template.attrs,
                    protected: template.protected,
                    extra: None,
                };
            }
        } else {
            for (dst, &b) in dst_cells.iter_mut().zip(src_bytes) {
                *dst = Cell {
                    ch: b as char,
                    width: 1,
                    isolated_mark: false,
                    wide_continuation: false,
                    fg: template.fg,
                    bg: template.bg,
                    attrs: template.attrs,
                    protected: template.protected,
                    extra: template.extra.clone(),
                };
            }
        }

        let dst_state = &mut page.cell_state[cell_start..cell_start + clean_len];
        if space_state == non_space_state {
            dst_state.fill(non_space_state);
        } else {
            for (dst, &b) in dst_state.iter_mut().zip(src_bytes) {
                *dst = if b == b' ' {
                    space_state
                } else {
                    non_space_state
                };
            }
        }

        self.content_revision = self
            .content_revision
            .checked_add(1)
            .expect("terminal content revision exhausted");
        page.meta.row_versions[row_in_page] = self.content_revision;
        let meta = &mut page.meta.row_metadata[row_in_page];
        meta.meaningful_extent = meta.meaningful_extent.max(start_col + clean_len);
        if let Some(boundary) = self.producer_live_boundary
            && (idx == live_top_idx || meta.logical_line_id == boundary.logical_line_id)
        {
            self.producer_live_boundary = None;
        }
        self.mark_range_dirty(
            display_row,
            start_col,
            (start_col + clean_len + 1).min(right_limit + 1),
        );
        clean_len
    }

    #[inline]
    pub(crate) fn erase_cell(&mut self, display_row: usize, col: usize, cell: Cell) {
        let state = CellState::erase(&cell);
        self.write_cell(display_row, col, cell, state);
    }

    pub(crate) fn copy_cell(
        &mut self,
        src_row: usize,
        src_col: usize,
        dst_row: usize,
        dst_col: usize,
    ) {
        let src_idx = self.live_row_idx(src_row);
        let (cells, cell_state, _) = self.row_slices(src_idx);
        let cell = cells[src_col].clone();
        let state = cell_state[src_col];
        self.write_cell(dst_row, dst_col, cell, state);
    }

    pub(crate) fn mutate_cell_semantics(
        &mut self,
        display_row: usize,
        col: usize,
        mutate: impl FnOnce(&mut Cell),
    ) {
        let idx = self.live_row_idx(display_row);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let cell_index = row_in_page * self.cols + col;
        {
            let page = &mut self.pages[page_idx];
            mutate(&mut page.cells[cell_index]);
            page.cell_state[cell_index] =
                page.cell_state[cell_index].with_recomputed_style(&page.cells[cell_index]);
        }
        self.recompute_row_extent_at(idx);
        self.mark_range_dirty(display_row, col, col + 1);
    }

    /// Fills a column range within a live display row with erase-state content and provenance.
    pub(crate) fn fill_row_cols(
        &mut self,
        display_row: usize,
        cols_range: Range<usize>,
        cell: Cell,
    ) {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(cols_range.start <= cols_range.end && cols_range.end <= self.cols);
        if cols_range.is_empty() {
            return;
        }
        let idx = self.live_row_idx(display_row);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let base = row_in_page * self.cols;
        let start = base + cols_range.start;
        let end = base + cols_range.end;
        let page = &mut self.pages[page_idx];
        page.cell_state[start..end].fill(CellState::erase(&cell));
        page.cells[start..end].fill(cell);
        self.recompute_row_extent_at(idx);
    }

    /// Copies a column range within a live display row, preserving provenance.
    pub(crate) fn copy_row_cols(
        &mut self,
        display_row: usize,
        src_cols: Range<usize>,
        dst_col: usize,
    ) {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(src_cols.start <= src_cols.end && src_cols.end <= self.cols);
        let len = src_cols.end - src_cols.start;
        debug_assert!(dst_col + len <= self.cols);
        if len == 0 {
            return;
        }
        let idx = self.live_row_idx(display_row);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        let base = row_in_page * self.cols;
        let page = &mut self.pages[page_idx];
        copy::clone_within(
            &mut page.cells,
            (base + src_cols.start)..(base + src_cols.end),
            base + dst_col,
        );
        page.cell_state.copy_within(
            (base + src_cols.start)..(base + src_cols.end),
            base + dst_col,
        );
        self.recompute_row_extent_at(idx);
    }

    fn two_pages_mut(pages: &mut VecDeque<Page>, a: usize, b: usize) -> (&mut Page, &mut Page) {
        debug_assert_ne!(a, b);
        let (front, back) = pages.as_mut_slices();
        let flen = front.len();
        match (a < flen, b < flen) {
            (true, true) => {
                if a < b {
                    let (left, right) = front.split_at_mut(b);
                    (&mut left[a], &mut right[0])
                } else {
                    let (left, right) = front.split_at_mut(a);
                    (&mut right[0], &mut left[b])
                }
            }
            (false, false) => {
                let (ai, bi) = (a - flen, b - flen);
                if ai < bi {
                    let (left, right) = back.split_at_mut(bi);
                    (&mut left[ai], &mut right[0])
                } else {
                    let (left, right) = back.split_at_mut(ai);
                    (&mut right[0], &mut left[bi])
                }
            }
            (true, false) => (&mut front[a], &mut back[b - flen]),
            (false, true) => (&mut back[a - flen], &mut front[b]),
        }
    }

    fn copy_row_at_idx(&mut self, from_idx: usize, to_idx: usize) {
        if from_idx == to_idx {
            return;
        }
        let (sp, sr) = Self::page_coords(from_idx);
        let (dp, dr) = Self::page_coords(to_idx);
        let s = sr * self.cols;
        let d = dr * self.cols;
        if sp == dp {
            let page = &mut self.pages[sp];
            copy::clone_within(&mut page.cells, s..(s + self.cols), d);
            page.cell_state.copy_within(s..(s + self.cols), d);
            page.meta.row_metadata[dr] = page.meta.row_metadata[sr];
        } else {
            let (src_page, dst_page) = Self::two_pages_mut(&mut self.pages, sp, dp);
            dst_page.cells[d..d + self.cols].clone_from_slice(&src_page.cells[s..s + self.cols]);
            dst_page.cell_state[d..d + self.cols]
                .copy_from_slice(&src_page.cell_state[s..s + self.cols]);
            dst_page.meta.row_metadata[dr] = src_page.meta.row_metadata[sr];
        }
    }

    /// Moves complete live display rows atomically (cells, provenance, and metadata),
    /// handling overlapping upward or downward shifts across page boundaries.
    pub(crate) fn copy_live_rows(&mut self, src_row: usize, count: usize, dst_row: usize) {
        debug_assert!(src_row + count <= self.visible_rows);
        debug_assert!(dst_row + count <= self.visible_rows);
        if count == 0 || src_row == dst_row {
            return;
        }
        if dst_row < src_row {
            for offset in 0..count {
                let from_idx = self.live_row_idx(src_row + offset);
                let to_idx = self.live_row_idx(dst_row + offset);
                self.copy_row_at_idx(from_idx, to_idx);
            }
        } else {
            for offset in (0..count).rev() {
                let from_idx = self.live_row_idx(src_row + offset);
                let to_idx = self.live_row_idx(dst_row + offset);
                self.copy_row_at_idx(from_idx, to_idx);
            }
        }
        // Keep mutation revisions in destination order, independently of copy direction.
        for offset in 0..count {
            let idx = self.live_row_idx(dst_row + offset);
            self.touch_row_idx(idx);
        }
    }

    /// Returns the text content of a display row as a string.
    pub fn row_text(&self, row: usize) -> String {
        assert!(row < self.visible_rows, "terminal row out of bounds");
        let idx = self.viewport_row_idx(row);
        let (cells, _, _) = self.row_slices(idx);
        cells.iter().map(|cell| cell.ch).collect()
    }

    #[inline]
    pub(crate) fn view_start_generation(&self) -> u64 {
        self.history_start + self.scroll_count.saturating_sub(self.view_offset) as u64
    }

    #[inline]
    pub(crate) fn live_top_generation(&self) -> u64 {
        self.history_start + self.scroll_count as u64
    }

    /// Maps a live display row to its logical ring index at the configured
    /// history limit, independent of physical allocation and scrollback view.
    #[inline]
    #[cfg(test)]
    pub fn display_to_ring(&self, display_row: usize) -> usize {
        (self.logical_visible_start + display_row) % (self.max_scrollback + self.visible_rows)
    }

    /// Returns a reference to the cell at `(display_row, col)`.
    #[inline]
    pub fn cell(&self, display_row: usize, col: usize) -> &Cell {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        let idx = self.viewport_row_idx(display_row);
        let (cells, _, _) = self.row_slices(idx);
        &cells[col]
    }

    /// Returns a reference to the live writable cell at `(display_row, col)`,
    /// independent of the displayed scrollback offset.
    #[inline]
    pub(crate) fn live_cell(&self, display_row: usize, col: usize) -> &Cell {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        let idx = self.live_row_idx(display_row);
        let (cells, _, _) = self.row_slices(idx);
        &cells[col]
    }

    #[inline]
    pub(crate) fn live_row_cells(&self, display_row: usize) -> &[Cell] {
        debug_assert!(display_row < self.visible_rows);
        let idx = self.live_row_idx(display_row);
        self.row_slices(idx).0
    }

    /// Updates bounded input-tail bookkeeping without changing source content,
    /// row versions or damage. Dropped extensions cannot affect content readers.
    pub(crate) fn discard_text_extension(&mut self, row: usize, col: usize, ch: char) {
        let idx = self.live_row_idx(row);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        self.pages[page_idx].cells[row_in_page * self.cols + col].discard_text_extension(ch);
        // Refresh this projected Cell without invalidating semantic content readers.
        let generation = self.history_start + self.scroll_count as u64 + row as u64;
        self.snapshot_cache.get_mut().invalidate_row(generation);
    }

    /// Returns a mutable reference to the cell at `(display_row, col)`.
    ///
    /// Safe to call only when `view_offset == 0` (writing to live view).
    #[inline]
    #[cfg(test)]
    pub fn cell_mut(&mut self, display_row: usize, col: usize) -> &mut Cell {
        debug_assert!(display_row < self.visible_rows);
        debug_assert!(col < self.cols);
        self.mark_range_dirty(display_row, col, col + 1);
        let idx = self.live_row_idx(display_row);
        self.touch_row_idx(idx);
        let (page_idx, row_in_page) = Self::page_coords(idx);
        &mut self.pages[page_idx].cells[row_in_page * self.cols + col]
    }

    /// Iterates every retained cell across scrollback and live rows.
    pub(crate) fn retained_cells(&self) -> impl Iterator<Item = &Cell> {
        self.retained_rows().flat_map(|row| row.cells.iter())
    }

    pub(crate) fn display_row_has_meaningful_content(&self, row: usize) -> bool {
        if row >= self.visible_rows {
            return false;
        }
        let meta = self.live_row_metadata(row);
        meta.meaningful_extent > 0 || meta.soft_wrapped
    }

    pub(crate) fn last_meaningful_display_row(&self) -> Option<usize> {
        (0..self.visible_rows)
            .rev()
            .find(|&row| self.display_row_has_meaningful_content(row))
    }

    pub(crate) fn active_retained_row_count(&self, cursor_floor: Option<usize>) -> usize {
        let last_meaningful = self.last_meaningful_display_row();
        let active_visible = match (cursor_floor, last_meaningful) {
            (Some(c), Some(m)) => c.max(m) + 1,
            (Some(c), None) => c + 1,
            (None, Some(m)) => m + 1,
            (None, None) => self.visible_rows,
        };
        self.scroll_count + active_visible.min(self.visible_rows)
    }

    pub(crate) fn retained_rows_bounded(
        &self,
        count: usize,
    ) -> impl ExactSizeIterator<Item = RetainedRow<'_>> {
        let retained_count = count.min(self.scroll_count + self.visible_rows);
        (0..retained_count).map(move |offset| {
            let idx = self.head_row + offset;
            let (cells, cell_state, metadata) = self.row_slices(idx);
            RetainedRow {
                generation: self.history_start + offset as u64,
                metadata: *metadata,
                cells,
                cell_state,
            }
        })
    }

    /// Iterates all retained rows, oldest to newest, without exposing ring coordinates.
    pub(crate) fn retained_rows(&self) -> impl ExactSizeIterator<Item = RetainedRow<'_>> {
        self.retained_rows_bounded(self.scroll_count + self.visible_rows)
    }

    pub(crate) fn next_logical_line_id(&self) -> u64 {
        self.next_logical_line_id
    }

    pub(crate) fn display_row_metadata(&self, display_row: usize) -> RowMetadata {
        self.live_row_metadata(display_row.min(self.visible_rows.saturating_sub(1)))
    }

    pub(crate) fn contains_logical_line(&self, line_id: LogicalLineId) -> bool {
        self.retained_rows()
            .any(|row| row.metadata.logical_line_id == line_id)
    }

    /// Resolves `(line_id, logical_col)` to viewport-relative `(row, col)` across scrollback and reflow.
    pub(crate) fn resolve_logical_anchor(
        &self,
        line_id: LogicalLineId,
        logical_col: usize,
    ) -> Option<(i32, i32)> {
        let view_start = self.view_start_generation();
        let mut last_match: Option<(u64, usize)> = None;
        for row in self.retained_rows() {
            if row.metadata.logical_line_id != line_id {
                continue;
            }
            let start = row.metadata.logical_start;
            last_match = Some((row.generation, start));
            if logical_col >= start && logical_col < start.saturating_add(self.cols) {
                let v_row = (row.generation as i64 - view_start as i64) as i32;
                let v_col = (logical_col - start) as i32;
                return Some((v_row, v_col));
            }
        }
        last_match.map(|(generation, start)| {
            let v_row = (generation as i64 - view_start as i64) as i32;
            let v_col = (logical_col.saturating_sub(start)) as i32;
            (v_row, v_col)
        })
    }

    pub(crate) fn newest_generation_exclusive(&self) -> Option<u64> {
        let retained = self.scroll_count.checked_add(self.visible_rows)?;
        self.history_start
            .checked_add(u64::try_from(retained).ok()?)
    }

    /// Returns an iterator over all visible cells as `(display_row, col, ch)`.
    pub fn cells(&self) -> CellsIter<'_> {
        CellsIter {
            buf: self,
            row: 0,
            col: 0,
        }
    }

    /// Returns dirty display-row indices.
    ///
    /// When `view_offset > 0` (scrolled back), every visible row is
    /// considered dirty.
    pub fn dirty_rows(&self) -> Vec<usize> {
        let mut rows: Vec<usize> = self.dirty_ranges().into_iter().map(|r| r.row).collect();
        rows.dedup();
        rows
    }

    pub fn dirty_ranges(&self) -> Vec<DirtyRange> {
        let mut ranges = Vec::new();
        self.dirty_ranges_into(&mut ranges);
        ranges
    }

    pub(crate) fn dirty_ranges_into(&self, ranges: &mut Vec<DirtyRange>) {
        if self.view_offset > 0 {
            ranges.clear();
            ranges.extend((0..self.visible_rows).map(|row| DirtyRange {
                row,
                start_col: 0,
                end_col: self.cols,
            }));
        } else {
            self.damage_tracker.dirty_ranges_into(ranges);
        }
    }

    /// Resets all dirty flags to false.
    pub fn clear_dirty(&mut self) {
        self.damage_tracker.clear();
    }

    pub fn mark_row_dirty(&mut self, display_row: usize) {
        self.damage_tracker.mark_row_dirty(display_row);
    }

    pub fn mark_rows_dirty(&mut self, start_row: usize, end_row: usize) {
        self.damage_tracker.mark_rows_dirty(start_row, end_row);
    }

    pub fn mark_range_dirty(&mut self, display_row: usize, start_col: usize, end_col: usize) {
        self.damage_tracker
            .mark_range_dirty(display_row, start_col, end_col);
    }

    pub fn mark_all_dirty(&mut self) {
        self.damage_tracker.mark_all_dirty();
    }

    /// Read a cell by stable generation coordinate.
    /// Returns `None` when the generation has been evicted from the ring buffer.
    pub fn cell_at_generation(&self, generation: u64, col: usize) -> Option<&Cell> {
        debug_assert!(col < self.cols);
        let idx = self.generation_row_idx(generation)?;
        let (cells, _, _) = self.row_slices(idx);
        Some(&cells[col])
    }

    pub fn is_wrapped_at_generation(&self, generation: u64) -> Option<bool> {
        let idx = self.generation_row_idx(generation)?;
        Some(self.row_metadata_at(idx).soft_wrapped)
    }

    /// Returns whether the given display row is a soft-wrapped continuation
    /// of the logical line from the row above.
    pub fn is_wrapped(&self, display_row: usize) -> bool {
        self.row_metadata(display_row).soft_wrapped
    }

    #[cfg(test)]
    pub(crate) fn set_head_truncated(&mut self, display_row: usize, head_truncated: bool) {
        debug_assert!(display_row < self.visible_rows);
        let idx = self.live_row_idx(display_row);
        self.row_metadata_mut(idx).head_truncated = head_truncated;
        self.touch_row_idx(idx);
    }

    #[cfg(test)]
    pub(crate) fn set_logical_starts(
        &mut self,
        display_row: usize,
        logical_start: usize,
        logical_atom_start: usize,
    ) {
        let idx = self.live_row_idx(display_row);
        let metadata = self.row_metadata_mut(idx);
        metadata.logical_start = logical_start;
        metadata.logical_atom_start = logical_atom_start;
        self.touch_row_idx(idx);
    }

    #[cfg(test)]
    pub(crate) fn set_history_start_for_test(&mut self, history_start: u64) {
        self.history_start = history_start;
    }

    /// Compatibility projection used by existing callers that only sever wraps.
    #[cfg(test)]
    pub(crate) fn set_wrapped(&mut self, display_row: usize, wrapped: bool) {
        debug_assert!(display_row < self.visible_rows);
        let idx = self.live_row_idx(display_row);
        self.touch_row_idx(idx);
        let metadata = self.row_metadata_mut(idx);
        metadata.soft_wrapped = wrapped;
        if !wrapped {
            metadata.logical_start = 0;
            metadata.logical_atom_start = 0;
            metadata.head_truncated = false;
        }
    }

    // ── viewport scroll (user scrolling through history) ────────────

    /// Scroll the viewport up by `n` rows (toward older history).
    pub fn scroll_up(&mut self, n: usize) {
        self.view_offset = (self.view_offset + n).min(self.scroll_count);
        self.mark_all_dirty();
    }

    /// Scroll the viewport down by `n` rows (toward live content).
    pub fn scroll_down(&mut self, n: usize) {
        self.view_offset = self.view_offset.saturating_sub(n);
        self.mark_all_dirty();
    }

    /// Snap the viewport back to the live bottom.
    pub fn scroll_to_bottom(&mut self) {
        // A live viewport has not moved: retain any existing local damage.
        if self.view_offset != 0 {
            self.view_offset = 0;
            self.mark_all_dirty();
        }
    }
    pub(crate) fn set_view_offset(&mut self, offset: usize) {
        self.view_offset = offset.min(self.scroll_count);
        self.mark_all_dirty();
    }

    // ── full-screen scroll (strict O(1) paged queue advance) ────────

    /// Advance the ring by `n` rows when full-screen scrolling.
    pub fn scroll_up_full_screen(&mut self, n: usize, cell: Cell) {
        tracing::debug!(
            n,
            head_row = self.head_row,
            page_count = self.pages.len(),
            scroll_count = self.scroll_count,
            view_offset = self.view_offset,
            "scroll_up_full_screen: advancing ring"
        );

        let n = n.min(self.visible_rows);
        if n > 0 {
            self.logical_visible_start =
                (self.logical_visible_start + n) % (self.max_scrollback + self.visible_rows);
            self.producer_live_boundary = None;
        }
        let reviewing = self.view_offset > 0;
        let mut recycled: Option<Page> = None;
        for _ in 0..n {
            let old_live_top = self.head_row + self.scroll_count;
            self.history_bytes += self.row_source_bytes_at(old_live_top);
            self.scroll_count += 1;
            self.enforce_history_limits_with_recycle(&mut recycled);
            let new_bottom_idx = self.head_row + self.scroll_count + self.visible_rows - 1;
            let needed_pages = (new_bottom_idx >> PAGE_SHIFT) + 1;
            while self.pages.len() < needed_pages {
                let page = match recycled.take() {
                    Some(mut page) => {
                        page.meta.row_versions.fill(0);
                        page
                    }
                    None => Page::new(self.cols),
                };
                self.pages.push_back(page);
            }
            // Blank the newly exposed row after eviction, before its slot is reused.
            self.fill_row_with(self.visible_rows - 1, cell.clone());
        }
        if reviewing {
            self.view_offset = (self.view_offset + n).min(self.scroll_count);
        }
        // TODO: row remapping would reduce this to O(n)
        self.mark_all_dirty();

        tracing::debug!(
            n,
            head_row = self.head_row,
            page_count = self.pages.len(),
            scroll_count = self.scroll_count,
            view_offset = self.view_offset,
            "scroll_up_full_screen: ring advanced"
        );
    }
    // ── resize ──────────────────────────────────────────────────────

    /// Rebuilds the paged buffer for a new viewport size while retaining available scrollback.
    ///
    /// Rows are copied without reflow. Cells, meaning, and row metadata move together.
    #[cfg(test)]
    pub fn resize(&mut self, rows: usize, cols: usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if self.visible_rows == rows && self.cols == cols {
            return;
        }

        tracing::debug!(
            old_rows = self.visible_rows,
            old_cols = self.cols,
            new_rows = rows,
            new_cols = cols,
            head_row = self.head_row,
            page_count = self.pages.len(),
            scroll_count = self.scroll_count,
            "resize: rebuilding paged buffer"
        );

        let retained_count = self.scroll_count + rows;
        let copied_cols = self.cols.min(cols);
        let logical_rows = self
            .max_scrollback
            .checked_add(rows)
            .expect("terminal row count overflow");
        logical_rows
            .checked_mul(cols)
            .expect("terminal cell count overflow");
        let pages_needed = retained_count.div_ceil(PAGE_ROWS).max(1);
        let mut new_pages: VecDeque<Page> = (0..pages_needed).map(|_| Page::new(cols)).collect();

        // Preserve the original ID sequence for unallocated history slots and new live rows.
        self.skip_unallocated_ids(retained_count, logical_rows);
        // History and the top-left live rectangle are contiguous in generation order.
        let mut written = 0;
        for source in self.retained_rows_bounded(retained_count) {
            let (page_idx, row_in_page) = Self::page_coords(written);
            let page = &mut new_pages[page_idx];
            let start = row_in_page * cols;
            let cells = &mut page.cells[start..start + cols];
            let states = &mut page.cell_state[start..start + cols];
            cells[..copied_cols].clone_from_slice(&source.cells[..copied_cols]);
            states[..copied_cols].copy_from_slice(&source.cell_state[..copied_cols]);
            Self::normalize_wide_row(cells, states);
            let mut metadata = source.metadata;
            metadata.meaningful_extent = states
                .iter()
                .rposition(|state| state.is_meaningful())
                .map_or(0, |col| col + 1);
            page.meta.row_metadata[row_in_page] = metadata;
            written += 1;
        }
        for offset in written..retained_count {
            let (page_idx, row_in_page) = Self::page_coords(offset);
            new_pages[page_idx].meta.row_metadata[row_in_page] = self.fresh_metadata();
        }

        self.pages = new_pages;
        self.head_row = 0;
        self.visible_rows = rows;
        self.cols = cols;
        self.logical_visible_start = self.max_scrollback;
        self.damage_tracker.resize(rows, cols);
        self.content_generation = crate::read_model::fresh_identity();
        self.content_revision = 0;
        self.producer_live_boundary = None;
        self.history_bytes = self
            .retained_rows()
            .take(self.scroll_count)
            .map(|row| Self::row_source_bytes(row.cells, row.metadata.meaningful_extent))
            .sum();
        self.enforce_history_limits();

        tracing::debug!(
            new_head_row = self.head_row,
            new_page_count = self.pages.len(),
            scroll_count = self.scroll_count,
            view_offset = self.view_offset,
            history_start = self.history_start,
            "resize: done"
        );
    }

    // ── bulk helpers for Screen's mutation methods ──

    /// Replaces a display row and assigns a fresh independent identity.
    #[inline]
    pub fn fill_row_with(&mut self, display_row: usize, cell: Cell) {
        let idx = self.live_row_idx(display_row);
        let live_top_idx = self.head_row + self.scroll_count;
        let (page_idx, row_in_page) = Self::page_coords(idx);

        tracing::debug!(
            display_row,
            page_idx,
            row_in_page,
            cols = self.cols,
            "fill_row_with: replacing row"
        );

        let cols = self.cols;
        let start = row_in_page * cols;
        let state = CellState::fresh_fill(&cell);
        let mut metadata = self.fresh_metadata();
        metadata.meaningful_extent = if state.is_meaningful() { cols } else { 0 };
        self.content_revision = self
            .content_revision
            .checked_add(1)
            .expect("terminal content revision exhausted");
        let revision = self.content_revision;
        {
            let page = &mut self.pages[page_idx];
            page.cells[start..start + cols].fill(cell);
            page.cell_state[start..start + cols].fill(state);
            page.meta.row_metadata[row_in_page] = metadata;
            page.meta.row_versions[row_in_page] = revision;
        }
        if let Some(boundary) = self.producer_live_boundary
            && (idx == live_top_idx || metadata.logical_line_id == boundary.logical_line_id)
        {
            self.producer_live_boundary = None;
        }
        self.repair_following_soft_chain(display_row);
    }

    /// Replaces every visible row with fresh independent metadata.
    pub fn fill_all_with(&mut self, cell: Cell) {
        tracing::debug!(
            visible_rows = self.visible_rows,
            "fill_all_with: replacing all visible rows"
        );

        self.producer_live_boundary = None;
        for display_row in 0..self.visible_rows {
            self.fill_row_with(display_row, cell.clone());
        }
    }

    fn skip_unallocated_ids(&mut self, physical: usize, logical: usize) {
        self.next_logical_line_id = self
            .next_logical_line_id
            .checked_add((logical - physical) as u64)
            .expect("logical line ID space exhausted");
    }

    /// RIS replacement of every retained slot without keeping excess scrollback pages.
    pub(crate) fn reset_all_retained(&mut self) {
        let pages_needed = self.visible_rows.div_ceil(PAGE_ROWS).max(1);
        self.pages.truncate(pages_needed);
        while self.pages.len() < pages_needed {
            self.pages.push_back(Page::new(self.cols));
        }
        for page in &mut self.pages {
            page.clear_rows(0..PAGE_ROWS, self.cols);
        }
        self.head_row = 0;
        self.content_generation = crate::read_model::fresh_identity();
        self.content_revision = 0;
        self.producer_live_boundary = None;
        self.skip_unallocated_ids(self.visible_rows, self.max_scrollback + self.visible_rows);
        for idx in 0..self.visible_rows {
            let metadata = self.fresh_metadata();
            *self.row_metadata_mut(idx) = metadata;
        }
        self.logical_visible_start = self.max_scrollback;
        self.scroll_count = 0;
        self.history_bytes = 0;
        self.view_offset = 0;
        self.history_start = 0;
    }
}

/// Iterator over visible cells in a `NormalBuf`.
///
/// Yields `(display_row, col, ch)` tuples in row-major order.
pub struct CellsIter<'a> {
    buf: &'a NormalBuf,
    row: usize, // current display row (0 .. visible_rows)
    col: usize, // current column (0 .. cols)
}

impl<'a> Iterator for CellsIter<'a> {
    type Item = (usize, usize, char);

    fn next(&mut self) -> Option<Self::Item> {
        while self.row < self.buf.visible_rows {
            if self.col < self.buf.cols {
                let idx = self.buf.viewport_row_idx(self.row);
                let (cells, _, _) = self.buf.row_slices(idx);
                let ch = cells[self.col].ch;
                let item = (self.row, self.col, ch);
                self.col += 1;
                if self.col == self.buf.cols {
                    self.col = 0;
                    self.row += 1;
                }
                return Some(item);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = (self.buf.visible_rows - self.row) * self.buf.cols - self.col;
        (remaining, Some(remaining))
    }
}

impl<'a> ExactSizeIterator for CellsIter<'a> {}

// Non-shipping capacity/storage probes; no production history settings are exposed.
#[cfg(test)]
#[path = "history_calibration.rs"]
mod calibration;

#[cfg(test)]
mod tests;
