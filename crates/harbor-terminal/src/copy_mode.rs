//! Pure, GPU-independent Vi / Copy mode state machine for primary-screen scrollback
//! navigation, visual selection (`v` / `V` / `Ctrl+V`), and yank extraction.

use crate::model::{SelectionBounds, SelectionMode};
use crate::revision::{Revision, Revisioned};
use crate::screen::{Cell, Screen};
use crate::selection_model::GenPos;

/// Maximum numeric repeat count accepted by Copy-mode motions (`1..=99_999`).
pub const MAX_COPY_MODE_COUNT: u32 = 99_999;

/// Active visual selection sub-mode within Vi / Copy mode.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CopyModeVisualKind {
    /// Character-wise linear selection (`v`).
    Character,
    /// Line-wise linear selection (`V`).
    Line,
    /// Rectangular column/block selection (`Ctrl+V`).
    Block,
}

/// Multi-key operator waiting for its completing keystroke.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CopyModePendingOperator {
    /// Waiting for second `g` (`gg`).
    G,
    /// Waiting for second `y` (`yy`) when no visual selection is active.
    Y,
}

/// Typed modal key commands routed into [`Terminal::handle_copy_mode_key`](crate::Terminal::handle_copy_mode_key).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CopyModeKey {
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

/// Read-only projection of active Vi / Copy mode state sent alongside a terminal snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyModeProjection {
    pub visual: Option<CopyModeVisualKind>,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub pending_count: Option<u32>,
    pub pending_operator: Option<CopyModePendingOperator>,
    pub cursor_line_1based: usize,
    pub total_lines: usize,
}

/// Outcome returned after dispatching one modal key into Vi / Copy mode.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CopyModeOutcome {
    pub redraw: bool,
    pub exited: bool,
    pub clipboard_text: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ActiveCopyMode {
    cursor: GenPos,
    visual: Option<(CopyModeVisualKind, GenPos)>,
    pending_count: Option<u32>,
    pending_op: Option<CopyModePendingOperator>,
}

/// Server/engine-owned Vi / Copy mode state wrapped in mutation provenance.
#[derive(Debug)]
pub(crate) struct CopyModeState {
    inner: Revisioned<Option<ActiveCopyMode>>,
}

impl Default for CopyModeState {
    fn default() -> Self {
        Self {
            inner: Revisioned::from(None),
        }
    }
}

impl CopyModeState {
    pub(crate) fn is_active(&self) -> bool {
        self.inner.is_some()
    }

    pub(crate) fn stamp(&self) -> Revision {
        self.inner.stamp()
    }

    /// Enters Copy mode on the primary screen. Returns `false` if already in alternate
    /// screen or grid is empty.
    pub(crate) fn enter(&mut self, screen: &Screen) -> bool {
        if screen.is_alt() || screen.rows() == 0 || screen.cols() == 0 {
            return false;
        }
        let cursor = initial_cursor(screen);
        *self.inner = Some(ActiveCopyMode {
            cursor,
            visual: None,
            pending_count: None,
            pending_op: None,
        });
        true
    }

    /// Exits Copy mode, clearing any visual selection or pending prefixes.
    pub(crate) fn exit(&mut self) -> bool {
        if self.inner.is_none() {
            return false;
        }
        *self.inner = None;
        true
    }

    /// Returns the projected overlay state when Copy mode is active and valid on `screen`.
    pub(crate) fn projection(&self, screen: &Screen) -> Option<CopyModeProjection> {
        let active = (*self.inner)?;
        if screen.is_alt() || screen.rows() == 0 || screen.cols() == 0 {
            return None;
        }
        let cursor = clamp_pos(screen, active.cursor);
        let (oldest, _newest, total_lines) = generation_bounds(screen);
        let top = visible_top_gen(screen);
        let bottom = visible_bottom_gen(screen);
        let cursor_row = if cursor.generation < top {
            0
        } else if cursor.generation > bottom {
            screen.rows().saturating_sub(1)
        } else {
            (cursor.generation - top) as usize
        };
        let cursor_line_1based = cursor.generation.saturating_sub(oldest) as usize + 1;
        Some(CopyModeProjection {
            visual: active.visual.map(|(kind, _)| kind),
            cursor_col: cursor.col,
            cursor_row,
            pending_count: active.pending_count,
            pending_operator: active.pending_op,
            cursor_line_1based,
            total_lines,
        })
    }

    /// Computes normalized [`SelectionBounds`] for rendering and yanking when visual mode is active.
    pub(crate) fn selection_bounds(&self, screen: &Screen) -> Option<SelectionBounds> {
        let active = (*self.inner)?;
        let (kind, anchor) = active.visual?;
        if screen.is_alt() || screen.rows() == 0 || screen.cols() == 0 {
            return None;
        }
        let anchor = clamp_pos(screen, anchor);
        let cursor = clamp_pos(screen, active.cursor);
        Some(compute_selection_bounds(
            kind,
            anchor,
            cursor,
            screen.cols(),
        ))
    }

    /// Handles one typed modal key against `screen`, scrolling the viewport as needed.
    pub(crate) fn handle_key(&mut self, screen: &mut Screen, key: CopyModeKey) -> CopyModeOutcome {
        if screen.is_alt() || screen.rows() == 0 || screen.cols() == 0 {
            let exited = self.exit();
            return CopyModeOutcome {
                redraw: exited,
                exited,
                clipboard_text: None,
            };
        }
        let Some(mut state) = *self.inner else {
            return CopyModeOutcome::default();
        };

        // Clamp against any scrollback eviction before interpreting the key.
        state.cursor = clamp_pos(screen, state.cursor);
        if let Some((kind, anchor)) = state.visual {
            state.visual = Some((kind, clamp_pos(screen, anchor)));
        }

        let before = state;
        let before_offset = screen.view_offset();
        let mut outcome = CopyModeOutcome::default();

        match key {
            CopyModeKey::Exit => {
                *self.inner = None;
                return CopyModeOutcome {
                    redraw: true,
                    exited: true,
                    clipboard_text: None,
                };
            }
            CopyModeKey::Escape => {
                if state.visual.is_some()
                    || state.pending_count.is_some()
                    || state.pending_op.is_some()
                {
                    state.visual = None;
                    state.pending_count = None;
                    state.pending_op = None;
                    *self.inner = Some(state);
                    outcome.redraw = true;
                } else {
                    *self.inner = None;
                    outcome.redraw = true;
                    outcome.exited = true;
                }
                return outcome;
            }
            CopyModeKey::Digit(d) if d <= 9 => {
                state.pending_op = None;
                if d == 0 && state.pending_count.is_none() {
                    state.cursor.col = 0;
                    ensure_cursor_visible(screen, state.cursor.generation);
                } else {
                    let current = state.pending_count.unwrap_or(0);
                    let next = current
                        .saturating_mul(10)
                        .saturating_add(u32::from(d))
                        .min(MAX_COPY_MODE_COUNT);
                    state.pending_count = Some(next);
                }
            }
            CopyModeKey::PendingG => {
                if state.pending_op == Some(CopyModePendingOperator::G) {
                    let count = state.pending_count.take();
                    state.pending_op = None;
                    let (oldest, newest, _) = generation_bounds(screen);
                    let target_gen = match count {
                        Some(n) => oldest.saturating_add(u64::from(n.max(1) - 1)).min(newest),
                        None => oldest,
                    };
                    let col = first_non_blank_col(screen, target_gen);
                    state.cursor = GenPos::new(target_gen, col);
                    ensure_cursor_visible(screen, state.cursor.generation);
                } else {
                    state.pending_op = Some(CopyModePendingOperator::G);
                }
            }
            CopyModeKey::Yank => {
                if let Some((kind, anchor)) = state.visual {
                    let bounds =
                        compute_selection_bounds(kind, anchor, state.cursor, screen.cols());
                    let text = screen.selected_text(bounds);
                    *self.inner = None;
                    return CopyModeOutcome {
                        redraw: true,
                        exited: true,
                        clipboard_text: Some(text),
                    };
                } else if state.pending_op == Some(CopyModePendingOperator::Y) {
                    let bounds = SelectionBounds {
                        start_row: state.cursor.generation,
                        start_col: 0,
                        end_row: state.cursor.generation,
                        end_col: screen.cols().saturating_sub(1),
                        mode: SelectionMode::Linear,
                    };
                    let text = screen.selected_text(bounds);
                    *self.inner = None;
                    return CopyModeOutcome {
                        redraw: true,
                        exited: true,
                        clipboard_text: Some(text),
                    };
                } else {
                    state.pending_count = None;
                    state.pending_op = Some(CopyModePendingOperator::Y);
                }
            }
            CopyModeKey::ConfirmYank => {
                let clipboard_text = state.visual.map(|(kind, anchor)| {
                    let bounds =
                        compute_selection_bounds(kind, anchor, state.cursor, screen.cols());
                    screen.selected_text(bounds)
                });
                *self.inner = None;
                return CopyModeOutcome {
                    redraw: true,
                    exited: true,
                    clipboard_text,
                };
            }
            CopyModeKey::ToggleVisualChar
            | CopyModeKey::ToggleVisualLine
            | CopyModeKey::ToggleVisualBlock => {
                state.pending_count = None;
                state.pending_op = None;
                let requested = match key {
                    CopyModeKey::ToggleVisualChar => CopyModeVisualKind::Character,
                    CopyModeKey::ToggleVisualLine => CopyModeVisualKind::Line,
                    CopyModeKey::ToggleVisualBlock => CopyModeVisualKind::Block,
                    _ => unreachable!(),
                };
                state.visual = match state.visual {
                    Some((current, _)) if current == requested => None,
                    Some((_, anchor)) => Some((requested, anchor)),
                    None => Some((requested, state.cursor)),
                };
            }
            CopyModeKey::SwapAnchor => {
                state.pending_count = None;
                state.pending_op = None;
                if let Some((kind, anchor)) = state.visual {
                    let old_cursor = state.cursor;
                    state.cursor = clamp_pos(screen, anchor);
                    state.visual = Some((kind, old_cursor));
                    ensure_cursor_visible(screen, state.cursor.generation);
                }
            }
            other => {
                let count = state.pending_count.take().unwrap_or(1).max(1) as usize;
                state.pending_op = None;
                apply_motion(
                    screen,
                    &mut state.cursor,
                    other,
                    count,
                    before.pending_count.is_some(),
                );
                state.cursor = clamp_pos(screen, state.cursor);
                ensure_cursor_visible(screen, state.cursor.generation);
            }
        }

        let changed = state != before || screen.view_offset() != before_offset;
        if changed {
            *self.inner = Some(state);
        }
        CopyModeOutcome {
            redraw: changed,
            exited: false,
            clipboard_text: None,
        }
    }
}

fn compute_selection_bounds(
    kind: CopyModeVisualKind,
    anchor: GenPos,
    cursor: GenPos,
    cols: usize,
) -> SelectionBounds {
    let last_col = cols.saturating_sub(1);
    match kind {
        CopyModeVisualKind::Character => {
            let (start, end) = if anchor <= cursor {
                (anchor, cursor)
            } else {
                (cursor, anchor)
            };
            SelectionBounds {
                start_row: start.generation,
                start_col: start.col,
                end_row: end.generation,
                end_col: end.col,
                mode: SelectionMode::Linear,
            }
        }
        CopyModeVisualKind::Line => {
            let (start_row, end_row) = if anchor.generation <= cursor.generation {
                (anchor.generation, cursor.generation)
            } else {
                (cursor.generation, anchor.generation)
            };
            SelectionBounds {
                start_row,
                start_col: 0,
                end_row,
                end_col: last_col,
                mode: SelectionMode::Linear,
            }
        }
        CopyModeVisualKind::Block => SelectionBounds {
            start_row: anchor.generation.min(cursor.generation),
            start_col: anchor.col.min(cursor.col),
            end_row: anchor.generation.max(cursor.generation),
            end_col: anchor.col.max(cursor.col),
            mode: SelectionMode::Block,
        },
    }
}

fn apply_motion(
    screen: &Screen,
    cursor: &mut GenPos,
    key: CopyModeKey,
    count: usize,
    has_explicit_count: bool,
) {
    let (oldest, newest, _) = generation_bounds(screen);
    let rows = screen.rows().max(1);
    let half_page = (rows / 2).max(1);
    match key {
        CopyModeKey::Left => {
            for _ in 0..count {
                if cursor.col == 0 {
                    break;
                }
                cursor.col -= 1;
                cursor.col = normalize_col(screen, cursor.generation, cursor.col);
            }
        }
        CopyModeKey::Right => {
            let cols = screen.cols();
            for _ in 0..count {
                let step = screen
                    .cell_at_generation(cursor.generation, cursor.col)
                    .map_or(1, |c| if c.grid_width() >= 2 { 2 } else { 1 });
                let next = cursor.col + step;
                if next >= cols {
                    break;
                }
                cursor.col = normalize_col(screen, cursor.generation, next);
            }
        }
        CopyModeKey::Up => {
            cursor.generation = cursor.generation.saturating_sub(count as u64).max(oldest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::Down => {
            cursor.generation = cursor.generation.saturating_add(count as u64).min(newest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::LineStart => {
            cursor.col = 0;
        }
        CopyModeKey::FirstNonBlank => {
            cursor.col = first_non_blank_col(screen, cursor.generation);
        }
        CopyModeKey::LineEnd => {
            cursor.col = last_non_blank_col(screen, cursor.generation);
        }
        CopyModeKey::ViewportTop => {
            let top = visible_top_gen(screen);
            let bottom = visible_bottom_gen(screen);
            cursor.generation = top
                .saturating_add(count.saturating_sub(1) as u64)
                .min(bottom);
            cursor.col = first_non_blank_col(screen, cursor.generation);
        }
        CopyModeKey::ViewportMiddle => {
            let top = visible_top_gen(screen);
            let mid = top.saturating_add((rows / 2) as u64).min(newest);
            cursor.generation = mid;
            cursor.col = first_non_blank_col(screen, cursor.generation);
        }
        CopyModeKey::ViewportBottom => {
            let top = visible_top_gen(screen);
            let bottom = visible_bottom_gen(screen);
            cursor.generation = bottom
                .saturating_sub(count.saturating_sub(1) as u64)
                .max(top);
            cursor.col = first_non_blank_col(screen, cursor.generation);
        }
        CopyModeKey::BottomOrLine => {
            let target_gen = if has_explicit_count {
                oldest
                    .saturating_add(count.saturating_sub(1) as u64)
                    .min(newest)
            } else {
                newest
            };
            cursor.generation = target_gen;
            cursor.col = first_non_blank_col(screen, target_gen);
        }
        CopyModeKey::HalfPageUp => {
            let delta = half_page.saturating_mul(count) as u64;
            cursor.generation = cursor.generation.saturating_sub(delta).max(oldest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::HalfPageDown => {
            let delta = half_page.saturating_mul(count) as u64;
            cursor.generation = cursor.generation.saturating_add(delta).min(newest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::PageUp => {
            let delta = rows.saturating_mul(count) as u64;
            cursor.generation = cursor.generation.saturating_sub(delta).max(oldest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::PageDown => {
            let delta = rows.saturating_mul(count) as u64;
            cursor.generation = cursor.generation.saturating_add(delta).min(newest);
            cursor.col = normalize_col(screen, cursor.generation, cursor.col);
        }
        CopyModeKey::WordForward => {
            for _ in 0..count {
                *cursor = move_word_forward(screen, *cursor, false);
            }
        }
        CopyModeKey::BigWordForward => {
            for _ in 0..count {
                *cursor = move_word_forward(screen, *cursor, true);
            }
        }
        CopyModeKey::WordBackward => {
            for _ in 0..count {
                *cursor = move_word_backward(screen, *cursor, false);
            }
        }
        CopyModeKey::BigWordBackward => {
            for _ in 0..count {
                *cursor = move_word_backward(screen, *cursor, true);
            }
        }
        CopyModeKey::WordEnd => {
            for _ in 0..count {
                *cursor = move_word_end(screen, *cursor, false);
            }
        }
        CopyModeKey::BigWordEnd => {
            for _ in 0..count {
                *cursor = move_word_end(screen, *cursor, true);
            }
        }
        CopyModeKey::Digit(_)
        | CopyModeKey::PendingG
        | CopyModeKey::ToggleVisualChar
        | CopyModeKey::ToggleVisualLine
        | CopyModeKey::ToggleVisualBlock
        | CopyModeKey::SwapAnchor
        | CopyModeKey::Yank
        | CopyModeKey::ConfirmYank
        | CopyModeKey::Escape
        | CopyModeKey::Exit => {}
    }
}

fn generation_bounds(screen: &Screen) -> (u64, u64, usize) {
    let oldest = screen.history_start();
    let total_lines = screen.scroll_count().saturating_add(screen.rows());
    let newest = oldest.saturating_add(total_lines.saturating_sub(1) as u64);
    (oldest, newest, total_lines)
}

fn visible_top_gen(screen: &Screen) -> u64 {
    screen
        .history_start()
        .saturating_add(screen.scroll_count().saturating_sub(screen.view_offset()) as u64)
}

fn visible_bottom_gen(screen: &Screen) -> u64 {
    visible_top_gen(screen).saturating_add(screen.rows().saturating_sub(1) as u64)
}

fn initial_cursor(screen: &Screen) -> GenPos {
    if screen.view_offset() == 0 {
        let generation = visible_top_gen(screen).saturating_add(screen.cursor_y() as u64);
        clamp_pos(screen, GenPos::new(generation, screen.cursor_x()))
    } else {
        let generation = visible_bottom_gen(screen);
        clamp_pos(screen, GenPos::new(generation, 0))
    }
}

fn clamp_pos(screen: &Screen, pos: GenPos) -> GenPos {
    let (oldest, newest, _) = generation_bounds(screen);
    let generation = pos.generation.clamp(oldest, newest);
    let col = normalize_col(screen, generation, pos.col);
    GenPos::new(generation, col)
}

fn normalize_col(screen: &Screen, generation: u64, col: usize) -> usize {
    let cols = screen.cols();
    if cols == 0 {
        return 0;
    }
    let col = col.min(cols - 1);
    if col > 0
        && screen
            .cell_at_generation(generation, col)
            .is_some_and(|cell| cell.wide_continuation)
    {
        col - 1
    } else {
        col
    }
}

fn ensure_cursor_visible(screen: &mut Screen, target_gen: u64) {
    let top = visible_top_gen(screen);
    let bottom = visible_bottom_gen(screen);
    if target_gen < top {
        screen.scroll_up((top - target_gen) as usize);
    } else if target_gen > bottom {
        screen.scroll_down((target_gen - bottom) as usize);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CharClass {
    Whitespace,
    Word,
    Punct,
}

fn cell_is_blank(cell: &Cell) -> bool {
    cell.ch.is_whitespace() && cell.suffix().is_empty()
}

fn char_class(cell: &Cell, big_word: bool) -> CharClass {
    if cell_is_blank(cell) {
        CharClass::Whitespace
    } else if big_word || cell.ch.is_alphanumeric() || cell.ch == '_' || !cell.suffix().is_empty() {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn class_at(screen: &Screen, pos: GenPos, big_word: bool) -> CharClass {
    screen
        .cell_at_generation(pos.generation, pos.col)
        .map_or(CharClass::Whitespace, |cell| char_class(cell, big_word))
}

fn first_non_blank_col(screen: &Screen, generation: u64) -> usize {
    for col in 0..screen.cols() {
        if let Some(cell) = screen.cell_at_generation(generation, col) {
            if cell.wide_continuation {
                continue;
            }
            if !cell_is_blank(cell) {
                return col;
            }
        }
    }
    0
}

fn last_non_blank_col(screen: &Screen, generation: u64) -> usize {
    for col in (0..screen.cols()).rev() {
        if let Some(cell) = screen.cell_at_generation(generation, col) {
            if cell.wide_continuation {
                continue;
            }
            if !cell_is_blank(cell) {
                return col;
            }
        }
    }
    0
}

fn next_lead_pos(screen: &Screen, pos: GenPos) -> Option<GenPos> {
    let (_, newest, _) = generation_bounds(screen);
    let cols = screen.cols();
    if cols == 0 {
        return None;
    }
    let mut generation = pos.generation;
    let mut col = pos.col + 1;
    loop {
        while col < cols {
            if let Some(cell) = screen.cell_at_generation(generation, col)
                && !cell.wide_continuation
            {
                return Some(GenPos::new(generation, col));
            }
            col += 1;
        }
        if generation >= newest {
            return None;
        }
        generation += 1;
        col = 0;
    }
}

fn prev_lead_pos(screen: &Screen, pos: GenPos) -> Option<GenPos> {
    let (oldest, _, _) = generation_bounds(screen);
    let cols = screen.cols();
    if cols == 0 {
        return None;
    }
    let mut generation = pos.generation;
    let mut col_opt = pos.col.checked_sub(1);
    loop {
        while let Some(col) = col_opt {
            if let Some(cell) = screen.cell_at_generation(generation, col)
                && !cell.wide_continuation
            {
                return Some(GenPos::new(generation, col));
            }
            col_opt = col.checked_sub(1);
        }
        if generation <= oldest {
            return None;
        }
        generation -= 1;
        col_opt = Some(cols - 1);
    }
}

fn move_word_forward(screen: &Screen, start: GenPos, big_word: bool) -> GenPos {
    let mut pos = start;
    let start_class = class_at(screen, pos, big_word);
    if start_class != CharClass::Whitespace {
        loop {
            let Some(next) = next_lead_pos(screen, pos) else {
                return pos;
            };
            if class_at(screen, next, big_word) != start_class {
                pos = next;
                break;
            }
            pos = next;
        }
    }
    while class_at(screen, pos, big_word) == CharClass::Whitespace {
        let Some(next) = next_lead_pos(screen, pos) else {
            return pos;
        };
        pos = next;
    }
    pos
}

fn move_word_backward(screen: &Screen, start: GenPos, big_word: bool) -> GenPos {
    let Some(mut pos) = prev_lead_pos(screen, start) else {
        return start;
    };
    while class_at(screen, pos, big_word) == CharClass::Whitespace {
        let Some(prev) = prev_lead_pos(screen, pos) else {
            return pos;
        };
        pos = prev;
    }
    let target_class = class_at(screen, pos, big_word);
    while let Some(prev) = prev_lead_pos(screen, pos) {
        if class_at(screen, prev, big_word) != target_class {
            break;
        }
        pos = prev;
    }
    pos
}

fn move_word_end(screen: &Screen, start: GenPos, big_word: bool) -> GenPos {
    let Some(mut pos) = next_lead_pos(screen, start) else {
        return start;
    };
    while class_at(screen, pos, big_word) == CharClass::Whitespace {
        let Some(next) = next_lead_pos(screen, pos) else {
            return pos;
        };
        pos = next;
    }
    let target_class = class_at(screen, pos, big_word);
    while let Some(next) = next_lead_pos(screen, pos) {
        if class_at(screen, next, big_word) != target_class {
            break;
        }
        pos = next;
    }
    pos
}

#[cfg(test)]
mod tests;
