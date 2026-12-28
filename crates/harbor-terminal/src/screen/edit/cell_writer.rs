//! Character writing: maps a decoded char onto the grid using the current
//! pen state and cursor position.  Handles autowrap, margin clamping,
//! insert-mode shifts, and wide-glyph pairing.
//!
//! `CellWriter` is a stateless namespace — all methods are associated
//! functions that take `&mut PenState`, `&mut NormalBuf`, and
//! `&mut CursorEngine`.

use crate::normal_buf::NormalBuf;
use unicode_width::UnicodeWidthChar;

use super::super::cursor::CursorEngine;
use super::cell_ops::CellOps;
use super::pen_state::{PenState, SingleShift, map_dec_graphics};

/// Stateless namespace for writing characters to the grid.
pub(crate) struct CellWriter;

pub(crate) struct WriteOutcome {
    pub(crate) changed: bool,
    pub(crate) width: usize,
    pub(crate) promotion: Option<(usize, usize)>,
}

impl CellWriter {
    // ── write_char ────────────────────────────────────────────────

    /// Decodes one parser-delivered printable character, writes it at the
    /// cursor, and advances by its terminal cell width.
    pub(crate) fn write_char(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        ch: char,
    ) -> WriteOutcome {
        if (0x20..=0x7e).contains(&(ch as u32)) && pen_state.charsets.single_shift.is_none() {
            let active_set = if pen_state.charsets.active == 0 {
                pen_state.charsets.g0
            } else {
                pen_state.charsets.g1
            };
            if active_set != b'0' {
                let (left_limit, right_limit) = cursor.margins.active_bounds(normal.cols());
                let changed =
                    Self::prepare_position(normal, cursor, pen_state, 1, (left_limit, right_limit));
                if changed {
                    Self::commit_cell(pen_state, normal, cursor, ch, 1, (left_limit, right_limit));
                    Self::advance_cursor(cursor, 1, right_limit);
                    pen_state.charsets.last_char = Some(ch);
                }
                return WriteOutcome {
                    changed,
                    width: 1,
                    promotion: None,
                };
            }
        }
        // Decode even suppressed input so single-shift invocation stays correct.
        let (ch, width) = Self::decode_char(pen_state, ch);
        let (_, right_limit) = cursor.margins.active_bounds(normal.cols());
        let promotion =
            Self::promotion_base(normal, cursor, ch).filter(|&(_, col)| col < right_limit);
        let effective_width = Self::effective_width(normal, cursor, ch, width);
        let changed = Self::write_decoded_char(pen_state, normal, cursor, ch, width);
        if changed {
            pen_state.charsets.last_char = Some(ch);
        }
        WriteOutcome {
            changed,
            width: effective_width,
            promotion,
        }
    }

    pub(crate) fn effective_input_width(
        normal: &NormalBuf,
        cursor: &CursorEngine,
        ch: char,
    ) -> usize {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0).min(2);
        Self::effective_width(normal, cursor, ch, width)
    }

    fn effective_width(
        normal: &NormalBuf,
        cursor: &CursorEngine,
        ch: char,
        decoded_width: usize,
    ) -> usize {
        if Self::continuation_base(normal, cursor, ch).is_some() {
            0 // An existing logical atom, even if promotion moves its projection.
        } else if (Self::is_combining_mark(ch) || Self::is_selector(ch) || ch == '\u{200d}')
            && Self::combining_base(normal, cursor).is_none()
        {
            1 // An isolated zero-width scalar writes a new atom.
        } else {
            decoded_width
        }
    }

    /// Writes a character produced by an internal screen operation.
    ///
    /// Internal writes, such as tab-fill cells and REP output, are already
    /// resolved display characters. They must not consume a pending SS2/SS3
    /// invocation or replace the last parser-delivered graphic character.
    pub(crate) fn write_internal_char(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        ch: char,
    ) {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0).min(2);
        Self::write_decoded_char(pen_state, normal, cursor, ch, width);
    }
    pub(crate) fn is_combining_mark(ch: char) -> bool {
        use icu_properties::CodePointMapData;
        use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
        UnicodeWidthChar::width(ch) == Some(0)
            && !Self::is_selector(ch)
            && GeneralCategoryGroup::Mark
                .contains(CodePointMapData::<GeneralCategory>::new().get(ch))
    }

    pub(crate) const fn is_selector(ch: char) -> bool {
        crate::model::is_selector(ch)
    }

    pub(crate) fn continuation_base(
        normal: &NormalBuf,
        cursor: &CursorEngine,
        ch: char,
    ) -> Option<(usize, usize)> {
        let base = Self::combining_base(normal, cursor)?;
        (Self::is_combining_mark(ch)
            || Self::is_selector(ch)
            || ch == '\u{200d}'
            || (normal.live_cell(base.0, base.1).input_ends_with_zwj() && Self::is_emoji(ch)))
        .then_some(base)
    }

    fn is_emoji(ch: char) -> bool {
        use icu_properties::{CodePointSetData, props::ExtendedPictographic};
        CodePointSetData::new::<ExtendedPictographic>().contains(ch)
    }

    pub(crate) fn promotion_base(
        normal: &NormalBuf,
        cursor: &CursorEngine,
        ch: char,
    ) -> Option<(usize, usize)> {
        let (row, col) = Self::continuation_base(normal, cursor, ch)?;
        let base = normal.live_cell(row, col);
        if !base.can_extend_text(ch) {
            return None;
        }
        Self::promotes_width(base, ch).then_some((row, col))
    }

    fn promotes_width(base: &crate::snapshot::Cell, ch: char) -> bool {
        base.grid_width() == 1
            && ((ch == '\u{fe0f}' && Self::is_emoji(base.ch))
                || (base.suffix().ends_with('\u{200d}') && Self::is_emoji(ch)))
    }

    /// The lead cell a mark or sequence member can extend at the insertion boundary.
    pub(crate) fn combining_base(
        normal: &NormalBuf,
        cursor: &CursorEngine,
    ) -> Option<(usize, usize)> {
        let row = cursor.cursor.y;
        let col = if cursor.modes.pending_wrap || cursor.last_clamped_write {
            Some(cursor.cursor.x)
        } else {
            cursor.cursor.x.checked_sub(1)
        }?;
        let base = if normal.live_cell(row, col).wide_continuation {
            col.checked_sub(1)?
        } else {
            col
        };
        (normal.live_cell_state(row, base).is_explicit()
            && !normal.live_cell(row, base).wide_continuation)
            .then_some((row, base))
    }
    fn write_decoded_char(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        ch: char,
        width: usize,
    ) -> bool {
        if let Some((row, base_col)) = Self::continuation_base(normal, cursor, ch) {
            if !normal.live_cell(row, base_col).can_extend_text(ch) {
                normal.discard_text_extension(row, base_col, ch);
                return false;
            }
            if Self::promotes_width(normal.live_cell(row, base_col), ch) {
                if !Self::promote_unit(pen_state, normal, cursor, row, base_col) {
                    // Preserve source text when active margins prevent a valid pair.
                    normal.mutate_cell_semantics(row, base_col, |cell| cell.push_suffix(ch));
                    return true;
                }
                let (row, col) = Self::combining_base(normal, cursor).expect("promoted unit");
                normal.mutate_cell_semantics(row, col, |cell| cell.push_suffix(ch));
            } else {
                normal.mutate_cell_semantics(row, base_col, |cell| cell.push_suffix(ch));
            }
            return true;
        }
        if width == 0 {
            if !Self::is_combining_mark(ch) && !Self::is_selector(ch) && ch != '\u{200d}' {
                return false;
            }
            // An unattached mark or format member retains its source in one cell.
            let (left, right) = cursor.margins.active_bounds(normal.cols());
            if cursor.cursor.x < left || cursor.cursor.x > right {
                return false;
            }
            if !Self::prepare_position(normal, cursor, pen_state, 1, (left, right)) {
                return false;
            }
            Self::commit_cell(pen_state, normal, cursor, ch, 1, (left, right));
            if Self::is_combining_mark(ch) {
                normal.mutate_cell_semantics(cursor.cursor.y, cursor.cursor.x, |cell| {
                    cell.isolated_mark = true;
                });
            }
            Self::advance_cursor(cursor, 1, right);
            return true;
        }
        let (left_limit, right_limit) = cursor.margins.active_bounds(normal.cols());

        // 2. Prepare: handle pending wrap, clamp, and insert-mode shift.
        if !Self::prepare_position(normal, cursor, pen_state, width, (left_limit, right_limit)) {
            return false;
        };

        // 3. Commit the glyph to the grid.
        Self::commit_cell(
            pen_state,
            normal,
            cursor,
            ch,
            width,
            (left_limit, right_limit),
        );

        // 4. Advance cursor and set pending_wrap.
        Self::advance_cursor(cursor, width, right_limit);
        true
    }

    /// Promote an already printed one-cell unit without creating a second atom.
    /// The source cell's style and hyperlink travel with it across an edge wrap.
    fn promote_unit(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        row: usize,
        col: usize,
    ) -> bool {
        let (left, right) = cursor.margins.active_bounds(normal.cols());
        if col == right {
            if right - left < 1 {
                return false;
            }
            let mut cell = normal.live_cell(row, col).clone();
            normal.erase_cell(row, col, crate::snapshot::Cell::default());
            cursor.cursor.x = col;
            cursor.modes.pending_wrap = false;
            cursor.last_clamped_write = false;
            // A promoted sequence keeps its two-cell width even with DECAWM
            // disabled. Wrap this unit explicitly without changing the mode.
            Self::wrap_line(pen_state, normal, cursor);
            if !Self::prepare_position(normal, cursor, pen_state, 2, (left, right)) {
                return false;
            }
            Self::commit_cell(pen_state, normal, cursor, cell.ch, 2, (left, right));
            cell.width = 2;
            normal.write_meaningful_cell(cursor.cursor.y, cursor.cursor.x, cell.clone());
            normal.write_meaningful_cell(
                cursor.cursor.y,
                cursor.cursor.x + 1,
                crate::snapshot::Cell::wide_continuation_of(&cell),
            );
            Self::advance_cursor(cursor, 2, right);
        } else {
            if CellOps::wide_range(normal, row, col + 1)
                .is_some_and(|(_, continuation)| continuation > right)
            {
                return false;
            }
            if cursor.modes.insert {
                if !CellOps::insert_chars(pen_state, normal, cursor, 1) {
                    return false;
                }
            } else {
                Self::clear_cell_for_write(normal, row, col + 1, left, right);
            }
            let mut cell = normal.live_cell(row, col).clone();
            cell.width = 2;
            normal.write_meaningful_cell(row, col, cell.clone());
            normal.write_meaningful_cell(
                row,
                col + 1,
                crate::snapshot::Cell::wide_continuation_of(&cell),
            );
            Self::advance_cursor(cursor, 1, right);
        }
        true
    }

    // ── decomposed helpers ────────────────────────────────────────

    /// Decodes a character through the active charset and returns the mapped
    /// character plus its terminal display width (0, 1, or 2).
    fn decode_char(pen_state: &mut PenState, ch: char) -> (char, usize) {
        let active_set = match pen_state.charsets.single_shift.take() {
            Some(SingleShift::G2) => pen_state.charsets.g2,
            Some(SingleShift::G3) => pen_state.charsets.g3,
            None => {
                if pen_state.charsets.active == 0 {
                    pen_state.charsets.g0
                } else {
                    pen_state.charsets.g1
                }
            }
        };
        let ch = if active_set == b'0' {
            map_dec_graphics(ch)
        } else {
            ch
        };
        let width = if (0x20..=0x7e).contains(&(ch as u32)) {
            1
        } else {
            UnicodeWidthChar::width(ch).unwrap_or(0).min(2)
        };
        (ch, width)
    }

    /// Handles pending autowrap, margin boundary checks, and insert-mode
    /// shifting. Returns `false` when the write should be suppressed.
    fn prepare_position(
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        pen_state: &mut PenState,
        width: usize,
        (left_limit, right_limit): (usize, usize),
    ) -> bool {
        // Handle pending wrap if autowrap is on.
        if cursor.modes.autowrap && cursor.modes.pending_wrap {
            Self::wrap_line(pen_state, normal, cursor);
        }

        // Ignore writes outside active horizontal bounds.
        if cursor.cursor.x < left_limit || cursor.cursor.x > right_limit {
            return false;
        }

        // If a wide character cannot fit, wrap only when DECAWM is enabled.
        if width == 2 && cursor.cursor.x + 1 > right_limit {
            if !cursor.modes.autowrap {
                return false;
            }
            Self::wrap_line(pen_state, normal, cursor);
        }

        let start_x = cursor.cursor.x;

        // Do not split a glyph crossing an active margin.
        if (start_x..start_x + width).any(|col| {
            CellOps::wide_range(normal, cursor.cursor.y, col)
                .is_some_and(|(base, continuation)| base < left_limit || continuation > right_limit)
        }) {
            return false;
        }

        if cursor.modes.insert {
            let insert_col = CellOps::wide_range(normal, cursor.cursor.y, start_x)
                .map_or(start_x, |(base, _)| base);
            if !CellOps::insert_chars(pen_state, normal, cursor, width) {
                return false;
            }
            cursor.cursor.x = insert_col;
        }

        true
    }

    /// Continues the logical line across an autowrap, including region scrolling.
    fn wrap_line(pen_state: &mut PenState, normal: &mut NormalBuf, cursor: &mut CursorEngine) {
        let mut source = normal.live_row_metadata(cursor.cursor.y);
        let mut source_atom_count = normal.live_row_logical_atom_count(cursor.cursor.y);
        cursor.carriage_return();
        if Self::newline_inner(pen_state, normal, cursor) {
            if !cursor.margins.enabled && cursor.cursor.y > 0 {
                let source_row = cursor.cursor.y - 1;
                source = normal.live_row_metadata(source_row);
                source_atom_count = normal.live_row_logical_atom_count(source_row);
            }
            normal.continue_logical_line(cursor.cursor.y, source, source_atom_count);
        }
        cursor.modes.pending_wrap = false;
    }

    /// Writes a contiguous run of printable ASCII bytes using `normal.write_ascii_run`
    /// when fast-path preconditions hold (non-insert, no pending wrap, no single shift,
    /// active charset is not DEC Special Graphics, cursor within horizontal bounds).
    /// Returns the number of bytes consumed, or `0` to fall back to `write_char`.
    #[inline]
    pub(crate) fn write_ascii_run(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
        bytes: &[u8],
    ) -> usize {
        if bytes.is_empty()
            || cursor.modes.insert
            || cursor.modes.pending_wrap
            || pen_state.charsets.single_shift.is_some()
        {
            return 0;
        }
        let active_set = if pen_state.charsets.active == 0 {
            pen_state.charsets.g0
        } else {
            pen_state.charsets.g1
        };
        if active_set == b'0' {
            return 0;
        }
        let (left_limit, right_limit) = cursor.margins.active_bounds(normal.cols());
        if cursor.cursor.x < left_limit || cursor.cursor.x > right_limit {
            return 0;
        }
        let template = crate::snapshot::Cell {
            ch: 'a',
            width: 1,
            isolated_mark: false,
            wide_continuation: false,
            fg: pen_state.pen.fg,
            bg: pen_state.pen.bg,
            attrs: pen_state.pen.attrs,
            protected: pen_state.pen.protected,
            extra: Self::pen_cell_extra(pen_state),
        };
        let written = normal.write_ascii_run(
            cursor.cursor.y,
            cursor.cursor.x,
            bytes,
            &template,
            right_limit,
        );
        if written == 0 {
            return 0;
        }
        Self::advance_cursor(cursor, written, right_limit);
        pen_state.charsets.last_char = Some(bytes[written - 1] as char);
        written
    }

    #[inline]
    fn pen_cell_extra(pen_state: &PenState) -> Option<std::sync::Arc<crate::snapshot::CellExtra>> {
        if pen_state.pen.underline_color != harbor_config::Color::Default
            || pen_state.active_hyperlink.is_some()
        {
            Some(std::sync::Arc::new(crate::snapshot::CellExtra {
                underline_color: pen_state.pen.underline_color,
                hyperlink: pen_state.active_hyperlink,
                ..crate::snapshot::CellExtra::default()
            }))
        } else {
            None
        }
    }

    /// Clears the target cell(s) and writes the glyph to the grid.
    fn commit_cell(
        pen_state: &PenState,
        normal: &mut NormalBuf,
        cursor: &CursorEngine,
        ch: char,
        width: usize,
        (left_limit, right_limit): (usize, usize),
    ) {
        let start_x = cursor.cursor.x;
        let existing = normal.live_cell(cursor.cursor.y, start_x);
        let existing_wide_continuation = existing.wide_continuation;
        let needs_clear = existing_wide_continuation
            || existing.width == 2
            || (!existing.ch.is_ascii() && existing.grid_width() == 2);
        let start_col = if start_x > 0 && existing_wide_continuation {
            start_x - 1
        } else {
            start_x
        };
        let end_col = (start_x + width + 1).min(right_limit + 1);
        normal.mark_range_dirty(cursor.cursor.y, start_col, end_col);

        if needs_clear {
            Self::clear_cell_for_write(
                normal,
                cursor.cursor.y,
                cursor.cursor.x,
                left_limit,
                right_limit,
            );
        }
        if width == 2 && cursor.cursor.x < right_limit {
            let next_existing = normal.live_cell(cursor.cursor.y, cursor.cursor.x + 1);
            if next_existing.wide_continuation
                || next_existing.width == 2
                || (!next_existing.ch.is_ascii() && next_existing.grid_width() == 2)
            {
                Self::clear_cell_for_write(
                    normal,
                    cursor.cursor.y,
                    cursor.cursor.x + 1,
                    left_limit,
                    right_limit,
                );
            }
        }

        let extra = Self::pen_cell_extra(pen_state);
        let cell = crate::snapshot::Cell {
            ch,
            width: width as u8,
            isolated_mark: false,
            wide_continuation: false,
            fg: pen_state.pen.fg,
            bg: pen_state.pen.bg,
            attrs: pen_state.pen.attrs,
            protected: pen_state.pen.protected,
            extra,
        };
        let continuation = (width == 2 && cursor.cursor.x < right_limit)
            .then(|| crate::snapshot::Cell::wide_continuation_of(&cell));
        normal.write_meaningful_cell(cursor.cursor.y, cursor.cursor.x, cell);
        if let Some(continuation) = continuation {
            normal.write_meaningful_cell(cursor.cursor.y, cursor.cursor.x + 1, continuation);
        }
    }

    /// Advances the cursor horizontally and sets `pending_wrap` when the
    /// cursor reaches the right margin with autowrap on.
    fn advance_cursor(cursor: &mut CursorEngine, width: usize, right_limit: usize) {
        cursor.last_clamped_write = !cursor.modes.autowrap && cursor.cursor.x + width > right_limit;
        cursor.cursor.x += width;
        if cursor.cursor.x > right_limit {
            cursor.cursor.x = right_limit;
            if cursor.modes.autowrap {
                cursor.modes.pending_wrap = true;
            }
        }
    }

    // ── helpers for write_char ────────────────────────────────────

    /// Internal helper: handles the line-feed / index portion of newline for write_char.
    /// Returns whether the cursor moved or the region scrolled.
    fn newline_inner(
        pen_state: &mut PenState,
        normal: &mut NormalBuf,
        cursor: &mut CursorEngine,
    ) -> bool {
        let before = cursor.cursor.y;
        if cursor.index_needs_scroll() {
            CellOps::scroll_region_up_one(pen_state, normal, cursor);
            true
        } else {
            cursor.index_advance(normal);
            cursor.cursor.y != before
        }
    }

    /// Clears the target cell and its joined cell, provided the complete glyph
    /// is inside the active horizontal bounds.
    pub(crate) fn clear_cell_for_write(
        normal: &mut NormalBuf,
        row: usize,
        col: usize,
        left: usize,
        right: usize,
    ) {
        if let Some((base, continuation)) = CellOps::wide_range(normal, row, col) {
            if base < left || continuation > right {
                return;
            }
            normal.erase_cell(row, base, crate::snapshot::Cell::default());
            normal.erase_cell(row, continuation, crate::snapshot::Cell::default());
            return;
        }

        normal.erase_cell(row, col, crate::snapshot::Cell::default());
    }
}
