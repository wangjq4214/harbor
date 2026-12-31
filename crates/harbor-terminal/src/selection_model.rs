//! Pure domain model for text selection state.
//!
//! Owns anchor/cursor tracking, granularity, click-chain detection, and
//! auto-scroll scheduling.  No GPU or window dependencies — testable without
//! a rendering context.

use crate::content_anchor::{Affinity, AnchorMutationBatch, ContentAnchor, ContentProjection};
use crate::model::{SelectionBounds, SelectionMode, TerminalSnapshot};
use crate::smart_selection::{find_smart_range, find_smart_token, is_cjk, snap_smart_cursor};
use std::time::{Duration, Instant};

/// Maximum time between consecutive clicks (in ms) for them to count as a
/// multi-click chain (double-click → word, triple-click+ → line).
const MULTI_CLICK_TIMEOUT_MS: u64 = 500;

const AUTO_SCROLL_MARGIN: usize = 3;
const AUTO_SCROLL_INTERVAL_MS: u64 = 16;

/// The semantic granularity of an active selection, determined by click count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionGranularity {
    /// Free character-level selection (single click + drag).
    #[default]
    Character,
    /// Word-level selection (double-click + word-wise drag).
    Word,
    /// Line-level selection (triple-click + line-wise drag).
    Line,
}

/// Direction of ongoing auto-scroll while dragging at viewport edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoScroll {
    Up,   // into scrollback history
    Down, // toward live content
}

/// Outcome of a [`SelectionModel`] state transition.
///
/// Informs the terminal interaction owner which side effects to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionOutcome {
    /// No state change.
    None,
    /// Drag started — set dirty + request redraw + suppress PTY scroll snap.
    DragActive,
    /// Drag ended — set dirty + request redraw + re-enable PTY scroll snap.
    DragEnded,
}

/// A stable cell coordinate in scrollback generation space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct GenPos {
    pub generation: u64,
    pub col: usize,
}

impl GenPos {
    pub const fn new(generation: u64, col: usize) -> Self {
        Self { generation, col }
    }
}

impl From<(u64, usize)> for GenPos {
    fn from((generation, col): (u64, usize)) -> Self {
        Self { generation, col }
    }
}

impl From<GenPos> for (u64, usize) {
    fn from(pos: GenPos) -> Self {
        (pos.generation, pos.col)
    }
}

/// Tracks the current text selection as a pair of grid coordinates.
/// `anchor` is where the drag started; `cursor` is the current drag endpoint.
/// Both use **generations** (stable scrollback coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionRange {
    pub anchor: GenPos,
    pub cursor: GenPos,
}

impl SelectionRange {
    pub fn new(anchor: impl Into<GenPos>, cursor: impl Into<GenPos>) -> Self {
        Self {
            anchor: anchor.into(),
            cursor: cursor.into(),
        }
    }

    /// Returns `(start_pos, end_pos)` in row-major reading order.
    pub fn normalized_pos(&self) -> (GenPos, GenPos) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }

    /// Returns `(start_row, start_col, end_row, end_col)` in row-major reading order.
    /// Guarantees start ≤ end in row-major (generation-major).
    pub fn normalized(&self) -> (u64, usize, u64, usize) {
        let (start, end) = self.normalized_pos();
        (start.generation, start.col, end.generation, end.col)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AnchoredSelectionEndpoint {
    anchor: ContentAnchor,
    projection: GenPos,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AnchoredSelectionRange {
    anchor: AnchoredSelectionEndpoint,
    cursor: AnchoredSelectionEndpoint,
}

/// Pure domain model for text selection state.
///
/// Owns anchor/cursor tracking, granularity, click-chain detection, and
/// auto-scroll scheduling.  No GPU or window dependencies — testable without
/// a rendering context.
#[derive(Clone, Debug)]
pub struct SelectionModel {
    /// None = no active selection.
    range: Option<SelectionRange>,
    /// Canonical endpoints for terminal-owned selections; `range` is their current projection.
    anchored_range: Option<AnchoredSelectionRange>,
    /// True while left mouse button is held.
    dragging: bool,
    /// Active selection geometry/copy mode (Linear or rectangular Block).
    mode: SelectionMode,
    /// Current selection granularity (Character / Word / Line).
    granularity: SelectionGranularity,
    /// Timestamp of the most recent `MouseInput::Pressed` (for click-chain detection).
    last_click_at: Option<Instant>,
    /// Grid cell of the most recent click (gen, col).
    last_click_cell: Option<GenPos>,
    /// Consecutive click count (1 = single, 2 = double, 3+ = triple/line).
    click_count: u32,
    /// Auto-scroll direction while dragging at viewport edge (None = idle).
    auto_scroll: Option<AutoScroll>,
    /// True when a programmatic range selection intentionally covers a single cell (`anchor == cursor`).
    allow_single_cell: bool,
    /// True when the active selection was created programmatically by `CopyCommandOutput`.
    command_output_selection: bool,
    /// Initial semantic token bounds `(start, end)` established by a double-click,
    /// preserved as the anchor unit when dragging forward or backward.
    word_anchor_range: Option<(GenPos, GenPos)>,
    /// Deadline for the next auto-scroll tick (rate-limited to AUTO_SCROLL_INTERVAL_MS).
    next_auto_scroll_at: Option<Instant>,
}

impl Default for SelectionModel {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectionModel {
    pub fn new() -> Self {
        Self {
            range: None,
            dragging: false,
            mode: SelectionMode::Linear,
            granularity: SelectionGranularity::default(),
            anchored_range: None,
            last_click_at: None,
            last_click_cell: None,
            click_count: 0,
            auto_scroll: None,
            allow_single_cell: false,
            command_output_selection: false,
            word_anchor_range: None,
            next_auto_scroll_at: None,
        }
    }

    fn stop_auto_scroll(&mut self) {
        self.auto_scroll = None;
        self.next_auto_scroll_at = None;
    }

    /// Left-mouse-button press at `cell` using linear selection mode.
    ///
    /// Detects click chains (double/triple-click) and sets the selection range
    /// and granularity accordingly.
    #[cfg(test)]
    pub fn press(
        &mut self,
        cell: impl Into<GenPos>,
        now: Instant,
        screen: &TerminalSnapshot,
    ) -> SelectionOutcome {
        self.press_with_mode(cell, now, screen, SelectionMode::Linear)
    }

    /// Left-mouse-button press at `cell` with an explicit [`SelectionMode`].
    ///
    /// When `mode` is [`SelectionMode::Block`], click chains are bypassed and
    /// the selection latches at single-cell character granularity until release.
    pub fn press_with_mode(
        &mut self,
        cell: impl Into<GenPos>,
        now: Instant,
        screen: &TerminalSnapshot,
        mode: SelectionMode,
    ) -> SelectionOutcome {
        let cell: GenPos = cell.into();
        if mode == SelectionMode::Block {
            self.mode = SelectionMode::Block;
            self.click_count = 1;
            self.last_click_at = None;
            self.last_click_cell = None;
            self.granularity = SelectionGranularity::Character;
            self.word_anchor_range = None;
            self.range = Some(SelectionRange {
                anchor: cell,
                cursor: cell,
            });
            self.anchored_range = None;
            self.allow_single_cell = false;
            self.command_output_selection = false;
            self.dragging = true;
            return SelectionOutcome::DragActive;
        }
        self.mode = SelectionMode::Linear;
        // ── Click chain detection ──────────────────────────
        let in_timeout = self
            .last_click_at
            .is_some_and(|t| now.duration_since(t).as_millis() < MULTI_CLICK_TIMEOUT_MS as u128);
        let same_cell = self.last_click_cell == Some(cell);

        if in_timeout && same_cell {
            self.click_count = self.click_count.saturating_add(1);
        } else {
            self.click_count = 1;
        }
        self.last_click_at = Some(now);
        self.last_click_cell = Some(cell);

        // ── Set selection range by click count ─────────────
        let cols = screen.cols;
        let mut allow_single_cell = false;
        match self.click_count {
            1 => {
                self.granularity = SelectionGranularity::Character;
                self.word_anchor_range = None;
                self.range = Some(SelectionRange {
                    anchor: cell,
                    cursor: cell,
                });
            }
            2 => {
                self.granularity = SelectionGranularity::Word;
                if let Some((start, end)) = find_smart_token(screen, cell.generation, cell.col) {
                    let start: GenPos = start.into();
                    let end: GenPos = end.into();
                    self.word_anchor_range = Some((start, end));
                    allow_single_cell = start == end;
                    self.range = Some(SelectionRange {
                        anchor: start,
                        cursor: end,
                    });
                } else {
                    let (start, end) = Self::find_word_range(screen, cell.generation, cell.col);
                    self.word_anchor_range = None;
                    self.range = Some(SelectionRange {
                        anchor: start.into(),
                        cursor: end.into(),
                    });
                }
            }
            _ => {
                // Triple click and beyond → logical-line selection. The
                // snapshot contains visible soft-wrap markers, so this stays
                // bounded to retained rows available to the UI.
                self.granularity = SelectionGranularity::Line;
                self.word_anchor_range = None;
                let view_start = screen.view_start_generation();
                let view_end = view_start + screen.rows.saturating_sub(1) as u64;
                let mut start = cell.generation.clamp(view_start, view_end);
                while start > view_start && screen.is_wrapped_at_generation(start) {
                    start -= 1;
                }
                let mut end = start;
                while end < view_end && screen.is_wrapped_at_generation(end + 1) {
                    end += 1;
                }
                self.range = Some(SelectionRange {
                    anchor: GenPos::new(start, 0),
                    cursor: GenPos::new(end, cols.saturating_sub(1)),
                });
            }
        }

        self.anchored_range = None;
        self.allow_single_cell = allow_single_cell;
        self.command_output_selection = false;
        self.dragging = true;
        SelectionOutcome::DragActive
    }

    /// Mouse drag to `cell` during an active selection.
    /// Returns true if the cursor position changed.
    #[cfg(test)]
    pub fn drag_to(&mut self, cell: impl Into<GenPos>, screen: &TerminalSnapshot) -> bool {
        let cell: GenPos = cell.into();
        let Some(ref sel) = self.range else {
            return false;
        };
        let anchor = sel.anchor;
        let (new_anchor, new_cursor, preserve_single_cell) = match self.granularity {
            SelectionGranularity::Word => self.compute_word_drag_endpoints(cell, anchor, screen),
            SelectionGranularity::Line => (
                anchor,
                Self::snap_line_cursor(screen, cell.generation, cell.col, anchor.into()).into(),
                false,
            ),
            SelectionGranularity::Character => (anchor, cell, false),
        };
        self.apply_drag_cursor(
            cell,
            new_anchor,
            new_cursor,
            preserve_single_cell,
            screen.rows,
            screen.view_offset,
            screen.scroll_count,
            screen.history_start,
        )
    }

    /// Mouse drag helper that only materializes a full `TerminalSnapshot` for
    /// word/line expansion modes, skipping snapshot allocation for character drags.
    pub(crate) fn drag_to_with(
        &mut self,
        cell: impl Into<GenPos>,
        rows: usize,
        view_offset: usize,
        scroll_count: usize,
        history_start: u64,
        snapshot: impl FnOnce() -> TerminalSnapshot,
    ) -> bool {
        let cell: GenPos = cell.into();
        let Some(ref sel) = self.range else {
            return false;
        };
        let anchor = sel.anchor;
        let (new_anchor, new_cursor, preserve_single_cell) = match self.granularity {
            SelectionGranularity::Word => {
                let screen = snapshot();
                self.compute_word_drag_endpoints(cell, anchor, &screen)
            }
            SelectionGranularity::Line => {
                let screen = snapshot();
                (
                    anchor,
                    Self::snap_line_cursor(&screen, cell.generation, cell.col, anchor.into())
                        .into(),
                    false,
                )
            }
            SelectionGranularity::Character => (anchor, cell, false),
        };
        self.apply_drag_cursor(
            cell,
            new_anchor,
            new_cursor,
            preserve_single_cell,
            rows,
            view_offset,
            scroll_count,
            history_start,
        )
    }

    fn compute_word_drag_endpoints(
        &self,
        cell: GenPos,
        fallback_anchor: GenPos,
        screen: &TerminalSnapshot,
    ) -> (GenPos, GenPos, bool) {
        let Some((init_start, init_end)) = self.word_anchor_range else {
            let cursor =
                Self::snap_word_cursor(screen, cell.generation, cell.col, fallback_anchor.into())
                    .into();
            return (fallback_anchor, cursor, false);
        };

        if cell < init_start {
            let cursor =
                Self::snap_word_cursor(screen, cell.generation, cell.col, init_end.into()).into();
            (init_end, cursor, false)
        } else if cell > init_end
            || screen
                .cell_at_generation(init_start.generation, init_start.col)
                .is_some_and(|c| is_cjk(c.ch))
        {
            let cursor =
                Self::snap_word_cursor(screen, cell.generation, cell.col, init_start.into()).into();
            (init_start, cursor, false)
        } else {
            (init_start, init_end, init_start == init_end)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_drag_cursor(
        &mut self,
        cell: GenPos,
        new_anchor: GenPos,
        new_cursor: GenPos,
        preserve_single_cell: bool,
        rows: usize,
        view_offset: usize,
        scroll_count: usize,
        history_start: u64,
    ) -> bool {
        let Some(ref mut sel) = self.range else {
            return false;
        };
        let changed = sel.anchor != new_anchor || sel.cursor != new_cursor;
        sel.anchor = new_anchor;
        sel.cursor = new_cursor;
        self.anchored_range = None;
        self.allow_single_cell = preserve_single_cell;
        self.command_output_selection = false;

        // ── Auto-scroll direction detection ────────────────
        let display_row = (cell.generation.saturating_sub(history_start) as usize + view_offset)
            .saturating_sub(scroll_count)
            .min(rows.saturating_sub(1));
        let new_auto_scroll = if display_row < AUTO_SCROLL_MARGIN && view_offset < scroll_count {
            Some(AutoScroll::Up)
        } else if display_row >= rows.saturating_sub(AUTO_SCROLL_MARGIN) && view_offset > 0 {
            Some(AutoScroll::Down)
        } else {
            None
        };
        if new_auto_scroll != self.auto_scroll {
            self.auto_scroll = new_auto_scroll;
            self.next_auto_scroll_at = None;
        }

        changed
    }

    /// Left-mouse-button release.
    pub fn release(&mut self) -> SelectionOutcome {
        if !self.dragging {
            return SelectionOutcome::None;
        }
        self.dragging = false;
        self.stop_auto_scroll();

        // Click without drag → clear selection.
        if self.is_range_empty() {
            self.range = None;
            self.anchored_range = None;
        }
        SelectionOutcome::DragEnded
    }

    /// Cancel an in-progress drag (focus loss, alt screen, resize, keyboard).
    pub fn cancel(&mut self) -> SelectionOutcome {
        if !self.dragging {
            return SelectionOutcome::None;
        }
        self.dragging = false;
        self.stop_auto_scroll();
        SelectionOutcome::DragEnded
    }

    /// Clear all selection state (terminal resize).
    pub fn clear(&mut self) {
        self.range = None;
        self.anchored_range = None;
        self.mode = SelectionMode::Linear;
        self.allow_single_cell = false;
        self.command_output_selection = false;
        self.word_anchor_range = None;
        self.dragging = false;
        self.stop_auto_scroll();
        self.click_count = 0;
        self.last_click_at = None;
        self.last_click_cell = None;
    }

    /// Handle a non-modifier key press — always cancels selection.
    /// Returns true if selection was active (caller should redraw).
    pub fn on_key_press(&mut self) -> bool {
        let had_selection = self.range.is_some() || self.dragging;
        self.range = None;
        self.anchored_range = None;
        self.mode = SelectionMode::Linear;
        self.allow_single_cell = false;
        self.command_output_selection = false;
        self.word_anchor_range = None;
        self.dragging = false;
        self.stop_auto_scroll();
        self.click_count = 0;
        self.last_click_at = None;
        self.last_click_cell = None;
        had_selection
    }

    /// Sets a programmatic inclusive selection range and commits content anchors.
    pub(crate) fn set_anchored_range(
        &mut self,
        anchor: GenPos,
        cursor: GenPos,
        projection: &ContentProjection,
    ) -> bool {
        self.dragging = false;
        self.stop_auto_scroll();
        self.click_count = 0;
        self.last_click_at = None;
        self.last_click_cell = None;
        self.mode = SelectionMode::Linear;
        self.granularity = SelectionGranularity::Character;
        self.allow_single_cell = true;
        self.command_output_selection = true;
        self.word_anchor_range = None;
        self.range = Some(SelectionRange::new(anchor, cursor));
        self.commit_anchors(projection)
    }

    pub(crate) fn is_command_output_selection(&self) -> bool {
        self.command_output_selection && self.range.is_some()
    }

    /// Returns the active [`SelectionMode`].
    #[cfg(test)]
    pub fn mode(&self) -> SelectionMode {
        self.mode
    }

    /// Returns normalized [`SelectionBounds`] for the active selection, or `None`.
    pub fn bounds(&self) -> Option<SelectionBounds> {
        let sel = self.range?;
        match self.mode {
            SelectionMode::Linear => {
                let (start_row, start_col, end_row, end_col) = sel.normalized();
                Some(SelectionBounds::linear(
                    start_row, start_col, end_row, end_col,
                ))
            }
            SelectionMode::Block => Some(SelectionBounds::block(
                sel.anchor.generation.min(sel.cursor.generation),
                sel.anchor.col.min(sel.cursor.col),
                sel.anchor.generation.max(sel.cursor.generation),
                sel.anchor.col.max(sel.cursor.col),
            )),
        }
    }
    pub(crate) fn commit_anchors(&mut self, projection: &ContentProjection) -> bool {
        let Some(range) = self.range else {
            self.anchored_range = None;
            return true;
        };
        let (anchor_affinity, cursor_affinity) = if range.anchor == range.cursor {
            (Affinity::Before, Affinity::Before)
        } else if range.anchor < range.cursor {
            (Affinity::Before, Affinity::After)
        } else {
            (Affinity::After, Affinity::Before)
        };
        let Some(anchor) = projection.to_anchor(range.anchor, anchor_affinity) else {
            self.clear();
            return false;
        };
        let Some(cursor) = projection.to_anchor(range.cursor, cursor_affinity) else {
            self.clear();
            return false;
        };
        self.anchored_range = Some(AnchoredSelectionRange {
            anchor: AnchoredSelectionEndpoint {
                anchor,
                projection: range.anchor,
            },
            cursor: AnchoredSelectionEndpoint {
                anchor: cursor,
                projection: range.cursor,
            },
        });
        true
    }

    pub(crate) fn reconcile_anchors(
        &mut self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) -> bool {
        if self.mode == SelectionMode::Block {
            let Some(range) = self.range else {
                return false;
            };
            let Some(mut anchored) = self.anchored_range else {
                self.clear();
                return true;
            };
            let Some(anchor) = mutations.apply(anchored.anchor.anchor) else {
                self.clear();
                return true;
            };
            let Some(cursor) = mutations.apply(anchored.cursor.anchor) else {
                self.clear();
                return true;
            };
            let history_start = projection.history_start();
            if range.anchor.generation < history_start || range.cursor.generation < history_start {
                self.clear();
                return true;
            }
            anchored.anchor.anchor = anchor;
            anchored.cursor.anchor = cursor;
            self.anchored_range = Some(anchored);
            return false;
        }
        let Some(mut anchored) = self.anchored_range else {
            if self.range.is_some() {
                self.clear();
                return true;
            }
            return false;
        };
        let previous = self.range;
        let Some(anchor) = mutations.apply(anchored.anchor.anchor) else {
            self.clear();
            return true;
        };
        let Some(cursor) = mutations.apply(anchored.cursor.anchor) else {
            self.clear();
            return true;
        };
        let project_endpoint = |adjusted: ContentAnchor, old: AnchoredSelectionEndpoint| {
            if adjusted == old.anchor && !mutations.affects_line(adjusted.line_id) {
                if projection.contains_generation(adjusted.line_id, old.projection.generation) {
                    Some(old.projection)
                } else {
                    projection
                        .resolve_selection(adjusted)
                        .map(|position| GenPos::new(position.generation, old.projection.col))
                }
            } else {
                projection.resolve_selection(adjusted)
            }
        };
        let anchor_projection = project_endpoint(anchor, anchored.anchor);
        let cursor_projection = project_endpoint(cursor, anchored.cursor);
        let (Some(anchor_projection), Some(cursor_projection)) =
            (anchor_projection, cursor_projection)
        else {
            self.clear();
            return true;
        };
        anchored.anchor = AnchoredSelectionEndpoint {
            anchor,
            projection: anchor_projection,
        };
        anchored.cursor = AnchoredSelectionEndpoint {
            anchor: cursor,
            projection: cursor_projection,
        };
        self.range = Some(SelectionRange::new(anchor_projection, cursor_projection));
        self.anchored_range = Some(anchored);
        self.range != previous
    }

    pub(crate) fn prepared_against(
        &self,
        project: impl Fn(ContentAnchor) -> Option<(GenPos, ContentAnchor)>,
    ) -> (Self, bool) {
        let mut prepared = self.clone();
        if prepared.mode == SelectionMode::Block {
            let invalidated = prepared.range.is_some();
            prepared.clear();
            return (prepared, invalidated);
        }
        let Some(mut anchored) = prepared.anchored_range else {
            let invalidated = prepared.range.is_some();
            if invalidated {
                prepared.clear();
            }
            return (prepared, invalidated);
        };
        let Some((anchor_projection, anchor)) = project(anchored.anchor.anchor) else {
            prepared.clear();
            return (prepared, true);
        };
        let Some((cursor_projection, cursor)) = project(anchored.cursor.anchor) else {
            prepared.clear();
            return (prepared, true);
        };
        anchored.anchor = AnchoredSelectionEndpoint {
            anchor,
            projection: anchor_projection,
        };
        anchored.cursor = AnchoredSelectionEndpoint {
            anchor: cursor,
            projection: cursor_projection,
        };
        prepared.range = Some(SelectionRange::new(anchor_projection, cursor_projection));
        prepared.anchored_range = Some(anchored);
        (prepared, false)
    }

    /// Whether the current selection range is zero-width (anchor == cursor).
    pub fn is_range_empty(&self) -> bool {
        self.range
            .is_some_and(|sel| sel.anchor == sel.cursor && !self.allow_single_cell)
    }

    /// Whether a selection is active.
    pub fn has_selection(&self) -> bool {
        self.range.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn auto_scroll_direction(&self) -> Option<AutoScroll> {
        self.auto_scroll
    }

    pub fn auto_scroll_deadline(&self) -> Option<Instant> {
        self.next_auto_scroll_at
    }

    /// Computes one auto-scroll tick from the current viewport scroll bounds
    /// without requiring a full grid snapshot.
    pub(crate) fn compute_auto_scroll_cursor_for_scroll(
        &mut self,
        now: Instant,
        view_offset: usize,
        scroll_count: usize,
    ) -> Option<(AutoScroll, (u64, usize))> {
        let scroll = self.auto_scroll?;
        if !self.dragging {
            self.auto_scroll = None;
            self.next_auto_scroll_at = None;
            return None;
        }
        // Rate limit.
        if let Some(deadline) = self.next_auto_scroll_at
            && deadline > now
        {
            return None;
        }

        let can_scroll_up = view_offset < scroll_count;
        let can_scroll_down = view_offset > 0;

        let (direction, new_gen) = match scroll {
            AutoScroll::Up if can_scroll_up => (
                AutoScroll::Up,
                self.range?.cursor.generation.saturating_sub(1),
            ),
            AutoScroll::Down if can_scroll_down => (
                AutoScroll::Down,
                self.range?.cursor.generation.saturating_add(1),
            ),
            _ => {
                // Can't scroll in this direction — stop.
                self.stop_auto_scroll();
                return None;
            }
        };

        let cur_col = self.range?.cursor.col;
        let deadline = now + Duration::from_millis(AUTO_SCROLL_INTERVAL_MS);
        self.next_auto_scroll_at = Some(deadline);

        Some((direction, (new_gen, cur_col)))
    }

    // ── Word / line boundary helpers ─────────────────────────

    /// Returns `((start_gen, start_col), (end_gen, end_col))` of the semantic token
    /// at `(generation, col)`. When the clicked cell is a separator, the word
    /// range is zero-width (just that cell).
    pub fn find_word_range(
        screen: &TerminalSnapshot,
        generation: u64,
        col: usize,
    ) -> ((u64, usize), (u64, usize)) {
        find_smart_range(screen, generation, col)
    }

    pub fn snap_word_cursor(
        screen: &TerminalSnapshot,
        generation: u64,
        col: usize,
        anchor: (u64, usize),
    ) -> (u64, usize) {
        snap_smart_cursor(screen, generation, col, anchor)
    }

    /// Snap cursor column for line-wise drag.
    pub fn snap_line_cursor(
        screen: &TerminalSnapshot,
        generation: u64,
        col: usize,
        anchor: (u64, usize),
    ) -> (u64, usize) {
        let last_col = screen.cols.saturating_sub(1);
        if (generation, col) >= anchor {
            (generation, last_col)
        } else {
            (generation, 0)
        }
    }
}

#[cfg(test)]
mod tests;
