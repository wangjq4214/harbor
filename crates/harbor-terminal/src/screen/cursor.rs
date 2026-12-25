//! Cursor engine: position, scrolling region, margins, and terminal modes.
//!
//! Owns cursor state and mode flags. Methods that need read access to the
//! visible grid take `&NormalBuf`; methods that also modify the grid or call
//! into the edit engine live on `Screen` (the coordinator).

use crate::content_anchor::ContentAnchor;
use crate::input::InputModes;
use crate::model::{CursorShape, IMPLEMENTED_KITTY_KEYBOARD_FLAGS, KITTY_KEYBOARD_FLAGS_MASK};
use crate::normal_buf::NormalBuf;

use super::edit::Rect;

/// Saved terminal state for cursor save/restore (DECSC/DECRC). Captures the cursor position
/// and mode flags so the screen can be restored after a screen-altering operation.
///
/// Pen attributes (colors + cell attrs) are saved/restored separately by `PenState`.
#[derive(Debug, Clone)]
pub(crate) struct SavedCursor {
    pub(crate) cursor_x: usize,
    pub(crate) anchor: Option<ContentAnchor>,
    pub(crate) cursor_y: usize,
    pub(crate) origin_mode: bool,
    pub(crate) autowrap: bool,
    pub(crate) pending_wrap: bool,
}

/// Cursor position, appearance, and saved-state (DECSC/DECRC).
///
/// All coordinates are 0-based. The saved cursor snapshot persists until
/// overwritten by a subsequent DECSC, a reset, or alt-screen entry.
#[derive(Debug, Clone)]
pub(crate) struct CursorState {
    /// 0-based column.
    pub(crate) x: usize,
    /// 0-based row.
    pub(crate) y: usize,
    /// Effective cursor shape (DECSCUSR override or configured baseline).
    pub(crate) shape: CursorShape,
    /// Effective cursor blink state (DECSCUSR override or configured baseline).
    pub(crate) blink: bool,
    /// Configured default cursor shape restored by DECSCUSR 0 / omitted / RIS.
    pub(crate) default_shape: CursorShape,
    /// Configured default cursor blink restored by DECSCUSR 0 / omitted / RIS.
    pub(crate) default_blink: bool,
    /// Whether an application set an explicit DECSCUSR 1..=6 override.
    pub(crate) explicit_style_override: bool,
    /// Whether the cursor is visible (DECTCEM).
    pub(crate) visible: bool,
    /// Saved cursor snapshot from DECSC, or `None` before any save.
    pub(crate) saved: Option<SavedCursor>,
}

impl CursorState {
    pub(crate) fn with_default(shape: CursorShape, blink: bool) -> Self {
        Self {
            x: 0,
            y: 0,
            shape,
            blink,
            default_shape: shape,
            default_blink: blink,
            explicit_style_override: false,
            visible: true,
            saved: None,
        }
    }
}

/// Vertical scrolling region (DECSTBM).  Both boundaries are 0-based and
/// inclusive: `top=0, bottom=rows-1` covers the full screen.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScrollRegion {
    /// Top boundary of the scrolling region, inclusive.
    pub(crate) top: usize,
    /// Bottom boundary of the scrolling region, inclusive.
    pub(crate) bottom: usize,
}

impl ScrollRegion {
    pub(crate) fn full(rows: usize) -> Self {
        Self {
            top: 0,
            bottom: rows.saturating_sub(1),
        }
    }
}

/// Horizontal left/right margins (DECLRMM, private mode 69).
/// Both boundaries are 0-based and inclusive.  Only active when `enabled`
/// is true.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Margins {
    /// Whether DECLRMM is active.
    pub(crate) enabled: bool,
    /// Left margin column, inclusive.
    pub(crate) left: usize,
    /// Right margin column, inclusive.
    pub(crate) right: usize,
}

impl Margins {
    pub(crate) fn full(cols: usize) -> Self {
        Self {
            enabled: false,
            left: 0,
            right: cols.saturating_sub(1),
        }
    }

    /// Clamps both margin boundaries into `[0, cols-1]` without reordering.
    pub(crate) fn clamp(&mut self, cols: usize) {
        let rightmost = cols.saturating_sub(1);
        self.left = self.left.min(rightmost);
        self.right = self.right.min(rightmost);
    }

    /// Active inclusive `(left, right)` bounds (`(0, cols.saturating_sub(1))` when disabled).
    #[inline]
    pub(crate) fn active_bounds(&self, cols: usize) -> (usize, usize) {
        if self.enabled {
            (self.left, self.right)
        } else {
            (0, cols.saturating_sub(1))
        }
    }

    /// Whether `col` lies within active horizontal margins (always true when disabled).
    #[inline]
    pub(crate) fn contains(&self, col: usize) -> bool {
        !self.enabled || (col >= self.left && col <= self.right)
    }
}

/// Bounded per-buffer capacity for Kitty keyboard protocol push/pop stacks.
pub(crate) const KITTY_KEYBOARD_STACK_CAPACITY: usize = 64;

/// Bounded Kitty keyboard progressive-enhancement stack owned by a single screen buffer.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) struct KittyKeyboardStack {
    entries: [u8; KITTY_KEYBOARD_STACK_CAPACITY],
    len: u8,
}

impl Default for KittyKeyboardStack {
    fn default() -> Self {
        Self {
            entries: [0; KITTY_KEYBOARD_STACK_CAPACITY],
            len: 0,
        }
    }
}

impl KittyKeyboardStack {
    /// Returns the unmasked top-of-stack flags (or `0` when empty).
    pub(crate) fn active_raw(&self) -> u8 {
        if self.len == 0 {
            0
        } else {
            self.entries[usize::from(self.len) - 1]
        }
    }

    /// Returns active flags strictly masked to `IMPLEMENTED_KITTY_KEYBOARD_FLAGS`.
    pub(crate) fn active_effective(&self) -> u8 {
        self.active_raw() & IMPLEMENTED_KITTY_KEYBOARD_FLAGS
    }

    /// Pushes `flags` (masked to defined bits `1..=31`), evicting the oldest entry at capacity.
    pub(crate) fn push(&mut self, flags: usize) {
        let masked = (flags & usize::from(KITTY_KEYBOARD_FLAGS_MASK)) as u8;
        if usize::from(self.len) == KITTY_KEYBOARD_STACK_CAPACITY {
            self.entries.copy_within(1.., 0);
            self.entries[KITTY_KEYBOARD_STACK_CAPACITY - 1] = masked;
        } else {
            self.entries[usize::from(self.len)] = masked;
            self.len += 1;
        }
    }

    /// Pops `count` entries (clamped to empty; `0` pops `1` per Kitty spec).
    pub(crate) fn pop(&mut self, count: usize) {
        let n = count.max(1).min(usize::from(u8::MAX)) as u8;
        self.len = self.len.saturating_sub(n);
    }

    /// Updates top-of-stack flags using Kitty set mode (`1` replace, `2` OR, `3` AND-NOT).
    pub(crate) fn set(&mut self, flags: usize, mode: usize) {
        if !matches!(mode, 1..=3) {
            return;
        }
        let masked = (flags & usize::from(KITTY_KEYBOARD_FLAGS_MASK)) as u8;
        if self.len == 0 {
            self.entries[0] = 0;
            self.len = 1;
        }
        let top = &mut self.entries[usize::from(self.len) - 1];
        match mode {
            1 => *top = masked,
            2 => *top |= masked,
            3 => *top &= !masked,
            _ => unreachable!("mode validated to 1..=3"),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        usize::from(self.len)
    }
}

/// Set of binary terminal modes — each maps to a DEC private or standard
/// mode whose state is stored directly in the screen.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TerminalModes {
    /// DECAWM: autowrap at the right margin.
    pub(crate) autowrap: bool,
    /// Internal flag: true when the cursor reached the right margin and the
    /// next printable character should wrap before printing.
    pub(crate) pending_wrap: bool,
    /// DECOM: cursor positioning is relative to the scrolling region.
    pub(crate) origin: bool,
    /// IRM (standard mode 4): insert characters instead of overwriting.
    pub(crate) insert: bool,
    /// LNM (standard mode 20): line feed also performs a carriage return.
    pub(crate) line_feed: bool,
    /// DECCKM: application cursor keys send SS3-style sequences.
    pub(crate) application_cursor: bool,
    /// DECKPAM: application keypad sends SS3-style sequences.
    pub(crate) application_keypad: bool,
    /// Bracketed paste mode (DECSET ?2004).
    pub(crate) bracketed_paste: bool,
    /// Normal mouse tracking (DECSET ?1000).
    pub(crate) mouse_button_tracking: bool,
    /// Button-event mouse tracking (DECSET ?1002).
    pub(crate) mouse_button_motion_tracking: bool,
    /// Any-event mouse tracking (DECSET ?1003).
    pub(crate) mouse_any_motion_tracking: bool,
    /// SGR extended mouse coordinate encoding (DECSET ?1006).
    pub(crate) mouse_sgr: bool,
    /// UTF-8 mouse encoding (DECSET ?1005).
    pub(crate) mouse_utf8: bool,
    /// urxvt decimal mouse encoding (DECSET ?1015).
    pub(crate) mouse_urxvt: bool,
    /// SGR physical-pixel mouse encoding (DECSET ?1016).
    pub(crate) mouse_sgr_pixel: bool,
    /// Buffer-local Kitty keyboard progressive-enhancement stack.
    pub(crate) kitty_keyboard: KittyKeyboardStack,
    /// Buffer-local xterm `modifyOtherKeys` level (`0`, `1`, or `2`).
    pub(crate) modify_other_keys: u8,
}

impl TerminalModes {
    pub(crate) fn default() -> Self {
        Self {
            autowrap: true,
            pending_wrap: false,
            origin: false,
            insert: false,
            line_feed: false,
            application_cursor: false,
            application_keypad: false,
            bracketed_paste: false,
            mouse_button_tracking: false,
            mouse_button_motion_tracking: false,
            mouse_any_motion_tracking: false,
            mouse_sgr: false,
            mouse_utf8: false,
            mouse_urxvt: false,
            mouse_sgr_pixel: false,
            kitty_keyboard: KittyKeyboardStack::default(),
            modify_other_keys: 0,
        }
    }

    fn effective_mouse_tracking(&self) -> crate::model::MouseTrackingMode {
        if self.mouse_any_motion_tracking {
            crate::model::MouseTrackingMode::AnyMotion
        } else if self.mouse_button_motion_tracking {
            crate::model::MouseTrackingMode::ButtonMotion
        } else if self.mouse_button_tracking {
            crate::model::MouseTrackingMode::Button
        } else {
            crate::model::MouseTrackingMode::Disabled
        }
    }
}

/// Owns cursor position, scroll region, margins, and terminal modes.
#[derive(Debug, Clone)]
pub(crate) struct CursorEngine {
    pub(crate) cursor: CursorState,
    pub(crate) scroll_region: ScrollRegion,
    pub(crate) margins: Margins,
    pub(crate) modes: TerminalModes,
    /// A base was just printed at the clamped right margin with autowrap off.
    pub(crate) last_clamped_write: bool,
}

impl CursorEngine {
    pub(crate) fn with_default_cursor(
        rows: usize,
        cols: usize,
        default_shape: CursorShape,
        default_blink: bool,
    ) -> Self {
        Self {
            cursor: CursorState::with_default(default_shape, default_blink),
            scroll_region: ScrollRegion::full(rows),
            margins: Margins::full(cols),
            modes: TerminalModes::default(),
            last_clamped_write: false,
        }
    }

    // ── resize / clamp ────────────────────────────────────────────

    /// Clears the deferred autowrap transition without changing cursor position.
    pub(crate) fn clear_pending_wrap(&mut self) {
        self.modes.pending_wrap = false;
        self.last_clamped_write = false;
    }

    /// Clamps cursor position, margins, and scroll region into the new grid
    /// dimensions. Also clamps any saved cursor snapshot (DECSC).
    pub(crate) fn clamp_to_grid(&mut self, rows: usize, cols: usize) {
        self.clear_pending_wrap();
        self.cursor.y = self.cursor.y.min(rows.saturating_sub(1));
        self.cursor.x = self.cursor.x.min(cols.saturating_sub(1));
        self.margins.clamp(cols);
        self.scroll_region = ScrollRegion::full(rows);
        if let Some(ref mut saved) = self.cursor.saved {
            let clamped_x = saved.cursor_x.min(cols.saturating_sub(1));
            let clamped_y = saved.cursor_y.min(rows.saturating_sub(1));
            if clamped_x != saved.cursor_x || clamped_y != saved.cursor_y {
                saved.pending_wrap = false;
            }
            saved.cursor_x = clamped_x;
            saved.cursor_y = clamped_y;
        }
    }

    // ── read-only cursor queries ──────────────────────────────────

    pub(crate) fn cursor_x(&self) -> usize {
        self.cursor.x
    }

    pub(crate) fn cursor_y(&self, normal: &NormalBuf) -> usize {
        if normal.view_offset() > 0 {
            normal.rows()
        } else {
            self.cursor.y
        }
    }

    pub(crate) fn live_cursor_y(&self) -> usize {
        self.cursor.y
    }

    pub(crate) fn cursor_shape(&self) -> CursorShape {
        self.cursor.shape
    }

    pub(crate) fn cursor_blink(&self) -> bool {
        self.cursor.blink
    }

    pub(crate) fn cursor_visible(&self) -> bool {
        self.cursor.visible
    }

    pub(crate) fn write_cursor_state(&self) -> (usize, usize, bool) {
        (self.cursor.x, self.cursor.y, self.modes.pending_wrap)
    }

    /// 1-based inclusive DECSTBM top/bottom bounds.
    pub(crate) fn scroll_region(&self) -> (usize, usize) {
        (self.scroll_region.top + 1, self.scroll_region.bottom + 1)
    }

    /// 1-based inclusive saved DECSLRM left/right bounds.
    pub(crate) fn left_right_margins(&self) -> (usize, usize) {
        (self.margins.left + 1, self.margins.right + 1)
    }

    /// Canonical DECSCUSR style derived from current shape and blink.
    pub(crate) fn cursor_style(&self) -> crate::model::CursorStyleArg {
        match (self.cursor.shape, self.cursor.blink) {
            (CursorShape::Block, true) => crate::model::CursorStyleArg::BlinkingBlock,
            (CursorShape::Block, false) => crate::model::CursorStyleArg::SteadyBlock,
            (CursorShape::Underline, true) => crate::model::CursorStyleArg::BlinkingUnderline,
            (CursorShape::Underline, false) => crate::model::CursorStyleArg::SteadyUnderline,
            (CursorShape::Bar, true) => crate::model::CursorStyleArg::BlinkingBar,
            (CursorShape::Bar, false) => crate::model::CursorStyleArg::SteadyBar,
        }
    }

    /// Returns the 1-based (row, col) coordinates relative to origin/margins if DECOM is enabled.
    pub(crate) fn cpr_coordinates(&self) -> (usize, usize) {
        let row = if self.modes.origin {
            self.live_cursor_y().saturating_sub(self.scroll_region.top) + 1
        } else {
            self.live_cursor_y() + 1
        };
        let col = if self.modes.origin && self.margins.enabled {
            self.cursor_x().saturating_sub(self.margins.left) + 1
        } else {
            self.cursor_x() + 1
        };
        (row, col)
    }

    pub(crate) fn set_cursor_style(&mut self, arg: crate::model::CursorStyleArg) {
        let (shape, blink) = match arg {
            crate::model::CursorStyleArg::BlinkingBlock => (CursorShape::Block, true),
            crate::model::CursorStyleArg::SteadyBlock => (CursorShape::Block, false),
            crate::model::CursorStyleArg::BlinkingUnderline => (CursorShape::Underline, true),
            crate::model::CursorStyleArg::SteadyUnderline => (CursorShape::Underline, false),
            crate::model::CursorStyleArg::BlinkingBar => (CursorShape::Bar, true),
            crate::model::CursorStyleArg::SteadyBar => (CursorShape::Bar, false),
        };
        self.cursor.shape = shape;
        self.cursor.blink = blink;
        self.cursor.explicit_style_override = true;
    }

    /// Restores the configured default cursor style and clears any DECSCUSR override.
    pub(crate) fn reset_cursor_style(&mut self) {
        self.cursor.shape = self.cursor.default_shape;
        self.cursor.blink = self.cursor.default_blink;
        self.cursor.explicit_style_override = false;
    }

    /// Updates the configured default cursor baseline; returns true when the effective style changed.
    pub(crate) fn set_default_cursor_style(&mut self, shape: CursorShape, blink: bool) -> bool {
        self.cursor.default_shape = shape;
        self.cursor.default_blink = blink;
        if self.cursor.explicit_style_override {
            return false;
        }
        let changed = self.cursor.shape != shape || self.cursor.blink != blink;
        self.cursor.shape = shape;
        self.cursor.blink = blink;
        changed
    }

    pub(crate) fn input_modes(&self, win32_input_mode: bool) -> InputModes {
        InputModes {
            application_cursor: self.modes.application_cursor,
            application_keypad: self.modes.application_keypad,
            bracketed_paste: self.modes.bracketed_paste,
            mouse_tracking: self.modes.effective_mouse_tracking(),
            mouse_sgr: self.modes.mouse_sgr,
            mouse_utf8: self.modes.mouse_utf8,
            mouse_urxvt: self.modes.mouse_urxvt,
            mouse_sgr_pixel: self.modes.mouse_sgr_pixel,
            kitty_keyboard_flags: self.modes.kitty_keyboard.active_effective(),
            modify_other_keys: self.modes.modify_other_keys,
            win32_input_mode,
        }
    }

    pub(crate) fn margin_mode(&self) -> bool {
        self.margins.enabled
    }

    // ── cursor movement ───────────────────────────────────────────

    pub(crate) fn cursor_up(&mut self, n: usize) {
        self.clear_pending_wrap();
        let limit = if self.modes.origin
            || (self.cursor.y >= self.scroll_region.top
                && self.cursor.y <= self.scroll_region.bottom)
        {
            self.scroll_region.top
        } else {
            0
        };
        self.cursor.y = self.cursor.y.saturating_sub(n).max(limit);
    }

    pub(crate) fn cursor_down(&mut self, normal: &NormalBuf, n: usize) {
        self.clear_pending_wrap();
        let limit = if self.modes.origin
            || (self.cursor.y >= self.scroll_region.top
                && self.cursor.y <= self.scroll_region.bottom)
        {
            self.scroll_region.bottom
        } else {
            normal.rows() - 1
        };
        self.cursor.y = self.cursor.y.saturating_add(n).min(limit);
    }

    pub(crate) fn cursor_left(&mut self, n: usize) {
        self.clear_pending_wrap();
        let limit = if self.margins.enabled && self.margins.contains(self.cursor.x) {
            self.margins.left
        } else {
            0
        };
        self.cursor.x = self.cursor.x.saturating_sub(n).max(limit);
    }

    pub(crate) fn cursor_right(&mut self, normal: &NormalBuf, n: usize) {
        self.clear_pending_wrap();
        let limit = if self.margins.enabled && self.margins.contains(self.cursor.x) {
            self.margins.right
        } else {
            normal.cols().saturating_sub(1)
        };
        self.cursor.x = self.cursor.x.saturating_add(n).min(limit);
    }

    /// Positions the cursor from 1-based ANSI coordinates, clamped to the visible grid.
    pub(crate) fn set_cursor_position(
        &mut self,
        normal: &NormalBuf,
        row_1_based: usize,
        col_1_based: usize,
    ) {
        self.set_cursor_row(normal, row_1_based);
        self.set_cursor_col(normal, col_1_based);
    }

    pub(crate) fn set_cursor_col(&mut self, normal: &NormalBuf, col_1_based: usize) {
        self.clear_pending_wrap();
        if self.modes.origin {
            let relative_col = col_1_based.saturating_sub(1);
            if self.margins.enabled {
                let absolute_col = self.margins.left.saturating_add(relative_col);
                self.cursor.x = absolute_col.clamp(self.margins.left, self.margins.right);
            } else {
                self.cursor.x = relative_col.min(normal.cols().saturating_sub(1));
            }
        } else {
            self.cursor.x = col_1_based.saturating_sub(1).min(normal.cols() - 1);
        }
    }

    pub(crate) fn set_cursor_row(&mut self, normal: &NormalBuf, row_1_based: usize) {
        self.clear_pending_wrap();
        if self.modes.origin {
            let relative_row = row_1_based.saturating_sub(1);
            let absolute_row = self.scroll_region.top.saturating_add(relative_row);
            self.cursor.y = absolute_row.clamp(self.scroll_region.top, self.scroll_region.bottom);
        } else {
            self.cursor.y = row_1_based.saturating_sub(1).min(normal.rows() - 1);
        }
    }

    pub(crate) fn home_cursor(&mut self) {
        if self.modes.origin {
            self.cursor.y = self.scroll_region.top;
            self.cursor.x = if self.margins.enabled {
                self.margins.left
            } else {
                0
            };
        } else {
            self.cursor.y = 0;
            self.cursor.x = 0;
        }
        self.clear_pending_wrap();
    }

    /// Homes the cursor to the physical top-left for DECALN.
    pub(crate) fn alignment_home(&mut self) {
        self.cursor.x = 0;
        self.cursor.y = 0;
        self.clear_pending_wrap();
    }

    /// Resets `cursor_x`, implementing the carriage-return (`\r`) semantics.
    pub(crate) fn carriage_return(&mut self) {
        self.clear_pending_wrap();
        self.cursor.x = if self.margins.enabled {
            self.margins.left
        } else {
            0
        };
    }

    /// VT non-destructive backspace: move cursor left by one column.
    pub(crate) fn backspace(&mut self) {
        self.clear_pending_wrap();
        let limit = if self.margins.enabled && self.margins.contains(self.cursor.x) {
            self.margins.left
        } else {
            0
        };
        self.cursor.x = self.cursor.x.saturating_sub(1).max(limit);
    }

    // ── scroll region / margins ───────────────────────────────────

    pub(crate) fn set_scroll_region(&mut self, normal: &NormalBuf, top: usize, bottom: usize) {
        let top = if top == 0 { 1 } else { top };
        let bottom = if bottom == 0 { normal.rows() } else { bottom };
        let top = top.max(1).min(normal.rows());
        let bottom = bottom.min(normal.rows());
        if top >= bottom {
            return;
        }
        self.scroll_region.top = top - 1;
        self.scroll_region.bottom = bottom - 1;
        self.home_cursor();
    }

    pub(crate) fn set_left_right_margins(&mut self, normal: &NormalBuf, left: usize, right: usize) {
        let left = if left == 0 { 1 } else { left };
        let right = if right == 0 { normal.cols() } else { right };
        let left = left.max(1).min(normal.cols());
        let right = right.min(normal.cols());
        if left < right {
            self.margins.left = left - 1;
            self.margins.right = right - 1;
        }
        self.home_cursor();
    }

    // ── private / standard modes ──────────────────────────────────

    /// Sets a DEC private mode. Returns `true` if the mode was handled,
    /// `false` if it should be handled by the caller (e.g. alt-screen).
    pub(crate) fn set_private_mode(&mut self, param: usize, enabled: bool) -> bool {
        match param {
            1 => self.modes.application_cursor = enabled,
            66 => self.modes.application_keypad = enabled,
            1000 => self.modes.mouse_button_tracking = enabled,
            1002 => self.modes.mouse_button_motion_tracking = enabled,
            1003 => self.modes.mouse_any_motion_tracking = enabled,
            1006 => self.modes.mouse_sgr = enabled,
            1005 => self.modes.mouse_utf8 = enabled,
            1015 => self.modes.mouse_urxvt = enabled,
            1016 => self.modes.mouse_sgr_pixel = enabled,
            2004 => self.modes.bracketed_paste = enabled,
            6 => {
                self.modes.origin = enabled;
                self.home_cursor();
            }
            7 => {
                self.modes.autowrap = enabled;
                self.last_clamped_write = false;
            }
            25 => self.cursor.visible = enabled,
            69 => {
                self.margins.enabled = enabled;
                self.home_cursor();
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn set_standard_mode(&mut self, param: usize, enabled: bool) -> bool {
        match param {
            4 => self.modes.insert = enabled,
            20 => self.modes.line_feed = enabled,
            _ => return false,
        }
        true
    }

    pub(crate) fn private_mode_enabled(&self, param: usize) -> Option<bool> {
        match param {
            1 => Some(self.modes.application_cursor),
            6 => Some(self.modes.origin),
            7 => Some(self.modes.autowrap),
            25 => Some(self.cursor.visible),
            66 => Some(self.modes.application_keypad),
            69 => Some(self.margins.enabled),
            1000 => Some(self.modes.mouse_button_tracking),
            1002 => Some(self.modes.mouse_button_motion_tracking),
            1003 => Some(self.modes.mouse_any_motion_tracking),
            1006 => Some(self.modes.mouse_sgr),
            1005 => Some(self.modes.mouse_utf8),
            1015 => Some(self.modes.mouse_urxvt),
            1016 => Some(self.modes.mouse_sgr_pixel),
            2004 => Some(self.modes.bracketed_paste),
            _ => None,
        }
    }

    pub(crate) fn standard_mode_enabled(&self, param: usize) -> Option<bool> {
        match param {
            4 => Some(self.modes.insert),
            20 => Some(self.modes.line_feed),
            _ => None,
        }
    }

    pub(crate) fn set_application_keypad(&mut self, enabled: bool) {
        self.modes.application_keypad = enabled;
    }

    // ── cursor save / restore ─────────────────────────────────────

    /// Saves cursor position and mode flags (DECSC).
    /// Pen attributes are saved separately via `PenState::save_pen()`.
    pub(crate) fn save_cursor_position(&mut self, anchor: Option<ContentAnchor>) {
        self.cursor.saved = Some(SavedCursor {
            anchor,
            cursor_x: self.cursor.x,
            cursor_y: self.cursor.y,
            origin_mode: self.modes.origin,
            autowrap: self.modes.autowrap,
            pending_wrap: self.modes.pending_wrap,
        });
    }

    /// Restores cursor position and mode flags (DECRC).
    /// Pen attributes are restored separately via `PenState::restore_pen()`.
    pub(crate) fn restore_cursor_position(&mut self) {
        self.last_clamped_write = false;
        if let Some(saved) = &self.cursor.saved {
            self.cursor.x = saved.cursor_x;
            self.cursor.y = saved.cursor_y;
            self.modes.origin = saved.origin_mode;
            self.modes.autowrap = saved.autowrap;
            self.modes.pending_wrap = saved.pending_wrap;
        }
    }

    // ── reset ────────────────────────────────────────────────────

    /// Resets cursor position, scroll region, margins, and terminal modes
    /// to defaults for the given grid dimensions.
    pub(crate) fn reset(&mut self, rows: usize, cols: usize) {
        self.cursor.x = 0;
        self.cursor.y = 0;
        self.cursor.visible = true;
        self.cursor.saved = None;
        self.scroll_region = ScrollRegion::full(rows);
        self.margins = Margins::full(cols);
        self.modes = TerminalModes::default();
        self.last_clamped_write = false;
    }

    // ── helpers for cross-engine methods ──────────────────────────

    /// Returns true when the cursor is at the bottom of the scrolling region
    /// and a line-feed should trigger a scroll-up.
    pub(crate) fn index_needs_scroll(&self) -> bool {
        self.cursor.y == self.scroll_region.bottom
            && self.cursor.y >= self.scroll_region.top
            && self.cursor.y <= self.scroll_region.bottom
    }

    /// Advances the cursor down one row for VT Index, without scrolling.
    /// Only call when `index_needs_scroll` returned `false`.
    pub(crate) fn index_advance(&mut self, normal: &NormalBuf) {
        if self.cursor.y >= self.scroll_region.top && self.cursor.y <= self.scroll_region.bottom {
            if self.cursor.y < self.scroll_region.bottom {
                self.cursor.y += 1;
            }
        } else if self.cursor.y + 1 < normal.rows() {
            self.cursor.y += 1;
        }
        self.clear_pending_wrap();
    }

    /// Active `(top, bottom, left, right)` bounds honoring DECOM (`origin`) and DECLRMM.
    pub(crate) fn origin_bounds(&self, normal: &NormalBuf) -> (usize, usize, usize, usize) {
        if self.modes.origin {
            let (left, right) = self.margins.active_bounds(normal.cols());
            (
                self.scroll_region.top,
                self.scroll_region.bottom,
                left,
                right,
            )
        } else {
            (
                0,
                normal.rows().saturating_sub(1),
                0,
                normal.cols().saturating_sub(1),
            )
        }
    }

    /// Resolves a DEC rectangle (DECERA, DECSERA, DECFRA, DECCRA, DECCARA, DECRARA).
    /// All four coordinates are 1-based; 0 means "use the boundary value".
    pub(crate) fn resolve_rect(
        &self,
        normal: &NormalBuf,
        top: usize,
        left: usize,
        bottom: usize,
        right: usize,
    ) -> Option<Rect> {
        let (top_bound, bottom_bound, left_bound, right_bound) = self.origin_bounds(normal);

        let row_origin = if self.modes.origin { top_bound } else { 0 };
        let col_origin = if self.modes.origin { left_bound } else { 0 };
        let default_bottom = bottom_bound - row_origin + 1;
        let default_right = right_bound - col_origin + 1;

        let top = if top == 0 { 1 } else { top };
        let left = if left == 0 { 1 } else { left };
        let bottom = if bottom == 0 { default_bottom } else { bottom };
        let right = if right == 0 { default_right } else { right };

        let top = row_origin.saturating_add(top - 1);
        let left = col_origin.saturating_add(left - 1);
        let bottom = row_origin.saturating_add(bottom - 1);
        let right = col_origin.saturating_add(right - 1);

        if top > bottom || left > right {
            return None;
        }

        Some(Rect {
            top: top.clamp(top_bound, bottom_bound),
            left: left.clamp(left_bound, right_bound),
            bottom: bottom.clamp(top_bound, bottom_bound),
            right: right.clamp(left_bound, right_bound),
        })
    }
}
