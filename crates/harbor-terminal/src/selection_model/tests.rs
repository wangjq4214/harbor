use super::*;
use crate::screen::Screen;
use std::time::Instant;

/// Helper: create a tiny snapshot with known content.
fn test_screen(rows: usize, cols: usize) -> Screen {
    let mut s = Screen::new(rows, cols);
    // Fill row 0 with "abcd...".
    for (c, ch) in "abcdefghij".chars().enumerate().take(cols) {
        s.cell_mut(0, c).ch = ch;
    }
    if rows > 1 {
        for (c, ch) in "ABCDEFGHIJ".chars().enumerate().take(cols) {
            s.cell_mut(1, c).ch = ch;
        }
    }
    s
}

#[test]
fn press_single_click_creates_character_selection() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();
    let now = Instant::now();

    let outcome = model.press((0, 3), now, &screen.terminal_snapshot());

    assert_eq!(outcome, SelectionOutcome::DragActive);
    assert!(model.is_dragging());
    assert!(model.has_selection());
    assert!(model.is_range_empty()); // anchor == cursor
    assert_eq!(model.click_count, 1);
}

#[test]
fn double_click_selects_word() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // First click.
    model.press((0, 3), now, &snapshot);
    model.release();

    // Second click (within timeout) at same cell.
    let outcome = model.press((0, 3), now, &snapshot);

    assert_eq!(outcome, SelectionOutcome::DragActive);
    assert_eq!(model.granularity, SelectionGranularity::Word);
    // The word at col 3 in "abcdefghij" — col 3 is 'd', word spans 0..9.
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 9);
}

#[test]
fn triple_click_selects_full_line() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // Click 1.
    model.press((0, 3), now, &snapshot);
    model.release();
    // Click 2.
    model.press((0, 3), now, &snapshot);
    model.release();
    // Click 3.
    let outcome = model.press((0, 3), now, &snapshot);

    assert_eq!(outcome, SelectionOutcome::DragActive);
    assert_eq!(model.granularity, SelectionGranularity::Line);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 9); // cols - 1
}

#[test]
fn click_on_different_cell_resets_click_chain() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 3), now, &snapshot);
    model.release();

    // Different cell — should reset to single click.
    let outcome = model.press((1, 5), now, &snapshot);
    assert_eq!(model.click_count, 1);
    assert_eq!(outcome, SelectionOutcome::DragActive);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_row, 1);
    assert_eq!(bounds.start_col, 5);
}

#[test]
fn drag_to_without_press_is_noop() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();

    let changed = model.drag_to((0, 5), &screen.terminal_snapshot());
    assert!(!changed);
    assert!(!model.has_selection());
}

#[test]
fn drag_to_updates_cursor() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot);

    let changed = model.drag_to((0, 7), &snapshot);
    assert!(changed);

    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_row, 0);
    assert_eq!(bounds.start_col, 2);
    assert_eq!(bounds.end_row, 0);
    assert_eq!(bounds.end_col, 7);
}

#[test]
fn drag_to_same_cell_returns_false() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot);
    let changed = model.drag_to((0, 2), &snapshot);
    assert!(!changed);
}

#[test]
fn drag_in_reverse_swaps_normalized_range() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // Press at col 7, drag left to col 2.
    model.press((0, 7), now, &snapshot);
    model.drag_to((0, 2), &snapshot);

    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 2);
    assert_eq!(bounds.end_col, 7);
}

#[test]
fn release_during_drag_ends_drag() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot);
    assert!(model.is_dragging());
    model.drag_to((0, 5), &snapshot); // extend to non-zero-width

    let outcome = model.release();
    assert_eq!(outcome, SelectionOutcome::DragEnded);
    assert!(!model.is_dragging());
    assert!(model.has_selection()); // non-zero-width survives
}

#[test]
fn release_without_drag_returns_none() {
    let mut model = SelectionModel::new();
    assert_eq!(model.release(), SelectionOutcome::None);
}

#[test]
fn click_and_release_without_drag_clears_selection() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &screen.terminal_snapshot());
    // Zero-width (anchor == cursor) — release should clear.
    let outcome = model.release();
    assert_eq!(outcome, SelectionOutcome::DragEnded);
    assert!(!model.has_selection());
}

#[test]
fn cancel_clears_drag_state() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &screen.terminal_snapshot());
    assert!(model.is_dragging());

    let outcome = model.cancel();
    assert_eq!(outcome, SelectionOutcome::DragEnded);
    assert!(!model.is_dragging());
    // Selection range is still there (unlike release, cancel doesn't clear range).
}

#[test]
fn cancel_without_drag_returns_none() {
    let mut model = SelectionModel::new();
    assert_eq!(model.cancel(), SelectionOutcome::None);
}

#[test]
fn clear_resets_everything() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot);
    model.drag_to((0, 5), &snapshot);
    assert!(model.has_selection());
    assert!(model.is_dragging());

    model.clear();
    assert!(!model.has_selection());
    assert!(!model.is_dragging());
    assert_eq!(model.click_count, 0);
    assert!(model.last_click_at.is_none());
}

#[test]
fn on_key_press_clears_selection() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &screen.terminal_snapshot());
    assert!(model.on_key_press());
    assert!(!model.has_selection());
    assert!(!model.is_dragging());
}

#[test]
fn on_key_press_resets_click_chain_and_zero_cols_do_not_underflow() {
    let screen = test_screen(2, 4);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 1), now, &snapshot);
    assert!(model.on_key_press());
    model.press((0, 1), now + Duration::from_millis(50), &snapshot);
    assert_eq!(model.click_count, 1);

    let mut empty = snapshot;
    empty.cols = 0;
    assert_eq!(
        SelectionModel::find_word_range(&empty, 0, 0),
        ((0, 0), (0, 0))
    );
    assert_eq!(
        SelectionModel::snap_word_cursor(&empty, 0, 0, (0, 0)),
        (0, 0)
    );
}

#[test]
fn on_key_press_without_selection_returns_false() {
    let mut model = SelectionModel::new();
    assert!(!model.on_key_press());
}

#[test]
fn bounds_returns_none_when_no_selection() {
    let model = SelectionModel::new();
    assert!(model.bounds().is_none());
    assert!(!model.has_selection());
    assert!(!model.is_range_empty()); // No range is distinct from an empty range.
}

#[test]
fn is_range_empty_true_when_anchor_equals_cursor() {
    let screen = test_screen(3, 10);
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &screen.terminal_snapshot());
    assert!(model.has_selection());
    assert!(model.is_range_empty());
}

#[test]
fn is_range_empty_false_after_drag() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot);
    model.drag_to((0, 5), &snapshot);
    assert!(model.has_selection());
    assert!(!model.is_range_empty());
}

#[test]
fn find_word_range_middle_of_word() {
    let screen = test_screen(3, 10);
    // "abcdefghij" — clicking 'd' (col 3) spans 0..9.
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 3);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 9));
}

#[test]
fn find_word_range_at_separator() {
    let mut screen = test_screen(3, 10);
    screen.cell_mut(0, 3).ch = ' ';
    // Clicking a space at col 3 gives zero-width word.
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 3);
    assert_eq!(start, (0, 3));
    assert_eq!(end, (0, 3));
}

#[test]
fn snap_word_cursor_forward_lands_at_word_end() {
    let screen = test_screen(3, 10);
    // "abcdefghij" — anchor at 2, cursor moving to 5.
    // Forward (>= anchor): lands at the end of the word (col 9).
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 5, (0, 2));
    assert_eq!(snapped, (0, 9));
}

#[test]
fn snap_word_cursor_backward_lands_at_word_start() {
    let screen = test_screen(3, 10);
    // "abcdefghij" — anchor at 5, cursor moving to 2.
    // Backward (< anchor): lands at start of word (col 0).
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 2, (0, 5));
    assert_eq!(snapped, (0, 0));
}

#[test]
fn snap_line_cursor_forward_lands_at_last_col() {
    let screen = test_screen(3, 10);
    let snapped = SelectionModel::snap_line_cursor(&screen.terminal_snapshot(), 0, 5, (0, 2));
    assert_eq!(snapped, (0, 9));
}

#[test]
fn snap_line_cursor_backward_lands_at_col_zero() {
    let screen = test_screen(3, 10);
    let snapped = SelectionModel::snap_line_cursor(&screen.terminal_snapshot(), 0, 2, (0, 5));
    assert_eq!(snapped, (0, 0));
}

// ── CJK word selection tests ────────────────────────────

/// Create a tiny screen and fill row 0 with the given string.
fn screen_with_text(text: &str) -> Screen {
    let chars: Vec<char> = text.chars().collect();
    let cols = chars.len();
    let mut s = Screen::new(2, cols);
    for (c, &ch) in chars.iter().enumerate() {
        s.cell_mut(0, c).ch = ch;
    }
    s
}

#[test]
fn is_cjk_detects_ideographs() {
    assert!(is_cjk('你'));
    assert!(is_cjk('好'));
    assert!(is_cjk('世'));
    assert!(is_cjk('界'));
    assert!(!is_cjk('a'));
    assert!(!is_cjk(' '));
    assert!(!is_cjk('1'));
}

#[test]
fn is_cjk_detects_hiragana() {
    assert!(is_cjk('あ'));
    assert!(is_cjk('い'));
}

#[test]
fn is_cjk_detects_katakana() {
    assert!(is_cjk('ア'));
    assert!(is_cjk('イ'));
}

#[test]
fn is_cjk_detects_hangul() {
    assert!(is_cjk('한'));
    assert!(is_cjk('글'));
}

#[test]
fn find_word_range_cjk_groups_consecutive() {
    // "你好世界" — all CJK, should select entire run.
    let screen = screen_with_text("你好世界");
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 1); // click '好'
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 3));
}

#[test]
fn find_word_range_cjk_stops_at_separator() {
    // "你好 世界" — space at col 2.
    let screen = screen_with_text("你好 世界");
    // Click '好' (col 1) — should select only "你好" (cols 0-1).
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 1);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 1));
}

#[test]
fn find_word_range_cjk_stops_at_latin() {
    // "hello世界" — Latin then CJK.
    let screen = screen_with_text("hello世界");
    let snapshot = screen.terminal_snapshot();
    // Click '世' (col 5) — CJK group: only cols 5-6.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 5);
    assert_eq!(start, (0, 5));
    assert_eq!(end, (0, 6));
    // Click 'o' (col 4) — Latin group: cols 0-4.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 4);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 4));
}

#[test]
fn find_word_range_latin_stops_at_cjk() {
    // "你好world" — CJK then Latin.
    let screen = screen_with_text("你好world");
    let snapshot = screen.terminal_snapshot();
    // Click '你' (col 0) — CJK group: cols 0-1.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 0);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 1));
    // Click 'w' (col 2) — Latin group: cols 2-6.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 2);
    assert_eq!(start, (0, 2));
    assert_eq!(end, (0, 6));
}

#[test]
fn find_word_range_cjk_punctuation_is_zero_width() {
    // CJK punctuation is in WORD_SEPARATORS, not in is_cjk.
    let screen = screen_with_text("你好，世界");
    // Click '，' (col 2) — separator → zero-width.
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 2);
    assert_eq!(start, (0, 2));
    assert_eq!(end, (0, 2));
}

#[test]
fn snap_word_cursor_cjk_forward_stays_at_char() {
    // "你好世界abcdef"
    let screen = screen_with_text("你好世界abcdef");
    // anchor at 0, cursor dragged to col 2 (世) → should stay at 2.
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 2, (0, 0));
    assert_eq!(snapped, (0, 2));
}

#[test]
fn snap_word_cursor_cjk_forward_skips_sep_to_cjk() {
    // "你好 世界" — cols: 0=你, 1=好, 2=' ', 3=世, 4=界
    let screen = screen_with_text("你好 世界");
    // anchor at 0, cursor dragged to col 2 (space) →
    // forward snap skips space, lands on 世 (col 3), CJK → stay.
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 2, (0, 0));
    assert_eq!(snapped, (0, 3));
}

#[test]
fn snap_word_cursor_cjk_forward_to_latin_expands() {
    // "你好world"
    let screen = screen_with_text("你好world");
    // anchor at 0, cursor dragged to col 2 (w) →
    // skip seps? none. w is Latin → expand to end of "world".
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 2, (0, 0));
    assert_eq!(snapped, (0, 6));
}

#[test]
fn snap_word_cursor_cjk_backward_stays_at_char() {
    // "你好世界"
    let screen = screen_with_text("你好世界");
    // anchor at 3, cursor dragged to col 1 (好) backward.
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 1, (0, 3));
    assert_eq!(snapped, (0, 1));
}

#[test]
fn double_click_cjk_selects_consecutive_run() {
    // "你好世界hello"
    let screen = screen_with_text("你好世界hello");
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // First click: char selection.
    model.press((0, 1), now, &snapshot); // click '好'
    // Second click within timeout at same cell → double-click → Word mode.
    let now2 = now + Duration::from_millis(200);
    let outcome = model.press((0, 1), now2, &snapshot);
    assert_eq!(outcome, SelectionOutcome::DragActive);

    let bounds = model.bounds().unwrap();
    // Should select "你好世界" (CJK run, cols 0-3).
    assert_eq!(bounds.start_row, 0);
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_row, 0);
    assert_eq!(bounds.end_col, 3);
}

#[test]
fn double_click_cjk_then_drag_char_by_char() {
    // "你好世界"
    let screen = screen_with_text("你好世界");
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // Double-click '好' (col 1).
    model.press((0, 1), now, &snapshot);
    let now2 = now + Duration::from_millis(200);
    model.press((0, 1), now2, &snapshot);

    // Initial: entire "你好世界" (0..3).
    assert_eq!(model.bounds().unwrap().start_col, 0);
    assert_eq!(model.bounds().unwrap().end_col, 3);

    // Drag to col 2 (世) — forward snap, CJK stays at 2.
    model.drag_to((0, 2), &snapshot);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 2);

    // Drag to col 1 (好) — selection should be 0..1.
    model.drag_to((0, 1), &snapshot);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 1);

    // Drag to col 0 (你) — zero-width (anchor == cursor).
    model.drag_to((0, 0), &snapshot);
    assert!(model.is_range_empty());
}

// ── Wide-character (CJK) regression tests ──────────────
//
// In the real terminal, CJK characters occupy 2 cells:
//   col 0: ch='你', wide_continuation=false
//   col 1: ch=' ',  wide_continuation=true
//   col 2: ch='好', wide_continuation=false
//   col 3: ch=' ',  wide_continuation=true
//   ...
// The wide_continuation cell's ch=' ' was falsely matching
// WORD_SEPARATORS, breaking word boundary detection.

/// Create a screen with proper wide_continuation cells for CJK characters.
fn screen_with_wide_text(text: &str) -> Screen {
    let chars: Vec<char> = text.chars().collect();
    // Compute total cols: each CJK char is 2 wide, others 1.
    let total_cols: usize = chars
        .iter()
        .map(|&ch| {
            use unicode_width::UnicodeWidthChar;
            UnicodeWidthChar::width(ch).unwrap_or(0).clamp(1, 2)
        })
        .sum();
    let mut s = Screen::new(2, total_cols);
    let mut col = 0;
    for &ch in &chars {
        use unicode_width::UnicodeWidthChar;
        let w = UnicodeWidthChar::width(ch).unwrap_or(0).clamp(1, 2);
        s.cell_mut(0, col).ch = ch;
        for offset in 1..w {
            let cont = s.cell_mut(0, col + offset);
            cont.ch = ' ';
            cont.wide_continuation = true;
        }
        col += w;
    }
    s
}

#[test]
fn find_word_range_wide_cjk_groups_consecutive() {
    // "你好世界" as 8 wide cells.
    let screen = screen_with_wide_text("你好世界");
    // Click '好' at col 2 (real char cell).
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 2);
    assert_eq!(start, (0, 0)); // 你
    assert_eq!(end, (0, 7)); // 界's wide_continuation
}

#[test]
fn find_word_range_wide_cjk_click_on_continuation_redirects() {
    // Click on wide_continuation cell of '好' (col 3).
    let screen = screen_with_wide_text("你好世界");
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 3);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 7));
}

#[test]
fn find_word_range_wide_cjk_stops_at_separator() {
    // "你好 世界" — space at cols 4-4, then 世界 at 5-8.
    let screen = screen_with_wide_text("你好 世界");
    // Click '好' (col 2) → should select "你好" (cols 0-3).
    let (start, end) = SelectionModel::find_word_range(&screen.terminal_snapshot(), 0, 2);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 3)); // includes 好's wide_continuation
}

#[test]
fn find_word_range_wide_cjk_stops_at_latin() {
    // "hello世" — "hello" cols 0-4, "世" cols 5-6.
    let screen = screen_with_wide_text("hello世");
    let snapshot = screen.terminal_snapshot();
    // Click '世' (col 5) → CJK group: cols 5-6 only.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 5);
    assert_eq!(start, (0, 5));
    assert_eq!(end, (0, 6));
    // Click 'o' (col 4) → Latin group: cols 0-4.
    let (start, end) = SelectionModel::find_word_range(&snapshot, 0, 4);
    assert_eq!(start, (0, 0));
    assert_eq!(end, (0, 4));
}

#[test]
fn snap_word_cursor_wide_cjk_forward_snaps_to_char_end() {
    // "你好世界" → 8 cells: 你(0),wc(1),好(2),wc(3),世(4),wc(5),界(6),wc(7)
    let screen = screen_with_wide_text("你好世界");
    // anchor at 0, cursor dragged to col 4 (世's real cell)
    // → CJK: advance to wide_continuation at col 5.
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 4, (0, 0));
    assert_eq!(snapped, (0, 5));
}

#[test]
fn snap_word_cursor_wide_cjk_backward_stays_at_char_start() {
    let screen = screen_with_wide_text("你好世界");
    // anchor at 7 (界's wc), cursor dragged to col 3 (好's wc).
    // backward: skip seps, step off wc to col 2 (好), CJK → stay.
    let snapped = SelectionModel::snap_word_cursor(&screen.terminal_snapshot(), 0, 3, (0, 7));
    assert_eq!(snapped, (0, 2));
}

#[test]
fn double_click_wide_cjk_selects_full_run() {
    let screen = screen_with_wide_text("你好世界");
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    model.press((0, 2), now, &snapshot); // click '好' at col 2
    let now2 = now + Duration::from_millis(200);
    let outcome = model.press((0, 2), now2, &snapshot);
    assert_eq!(outcome, SelectionOutcome::DragActive);

    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 7);
}

#[test]
fn double_click_wide_cjk_then_drag_char_by_char() {
    // "你好世界" → 8 cells.
    let screen = screen_with_wide_text("你好世界");
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();

    // Double-click '好' (col 2).
    model.press((0, 2), now, &snapshot);
    let now2 = now + Duration::from_millis(200);
    model.press((0, 2), now2, &snapshot);

    // Initial: entire run (0..7).
    assert_eq!(model.bounds().unwrap().start_col, 0);
    assert_eq!(model.bounds().unwrap().end_col, 7);

    // Drag to col 4 (世) → snaps to col 5 (wc).
    model.drag_to((0, 4), &snapshot);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 5); // 你好世

    // Drag to col 2 (好) → snaps to col 3 (wc).
    model.drag_to((0, 2), &snapshot);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 3); // 你好

    // Drag to col 0 (你) → snaps to col 1 (wc).
    model.drag_to((0, 0), &snapshot);
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.start_col, 0);
    assert_eq!(bounds.end_col, 1); // 你
}

fn anchor_test_screen() -> Screen {
    let mut screen = Screen::new(2, 10);
    for ch in "abcdefgh".chars() {
        screen.write_char(ch);
    }
    screen
}

#[test]
fn uncommitted_press_and_drag_discard_previous_anchors_even_for_a_noop_drag() {
    let screen = anchor_test_screen();
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let mutations = AnchorMutationBatch::default();
    let now = Instant::now();

    for action in 0..3 {
        let mut model = SelectionModel::new();
        model.press((0, 1), now, &snapshot);
        assert!(model.drag_to((0, 4), &snapshot));
        assert!(model.commit_anchors(&projection));

        match action {
            0 => {
                model.press((0, 7), now, &snapshot);
            }
            1 => assert!(model.drag_to((0, 5), &snapshot)),
            _ => assert!(!model.drag_to((0, 4), &snapshot)),
        }
        let uncommitted_bounds = model.bounds();
        let (prepared, invalidated) = model.prepared_against(|_| {
            panic!("an uncommitted range must not use the old content anchors")
        });
        assert!(invalidated);
        assert!(!prepared.has_selection());
        assert!(!prepared.is_dragging());
        assert_eq!(model.bounds(), uncommitted_bounds);
        assert!(model.is_dragging());

        assert!(model.reconcile_anchors(&mutations, &projection));
        assert!(!model.has_selection());
        assert!(!model.is_dragging());
        assert!(!model.reconcile_anchors(&mutations, &projection));
    }
}

#[test]
fn committed_endpoints_retain_affinity_for_both_drag_directions_and_a_click() {
    let screen = anchor_test_screen();
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let now = Instant::now();
    let cases = [
        (
            GenPos::new(0, 1),
            GenPos::new(0, 4),
            Affinity::Before,
            Affinity::After,
        ),
        (
            GenPos::new(0, 4),
            GenPos::new(0, 1),
            Affinity::After,
            Affinity::Before,
        ),
        (
            GenPos::new(0, 3),
            GenPos::new(0, 3),
            Affinity::Before,
            Affinity::Before,
        ),
    ];

    for (start, end, start_affinity, end_affinity) in cases {
        let mut model = SelectionModel::new();
        model.press(start, now, &snapshot);
        model.drag_to(end, &snapshot);
        assert!(model.commit_anchors(&projection));
        let observed = std::cell::RefCell::new(Vec::new());
        let (prepared, invalidated) = model.prepared_against(|anchor| {
            observed.borrow_mut().push(anchor);
            Some((projection.resolve_selection(anchor).unwrap(), anchor))
        });

        assert!(!invalidated);
        assert_eq!(prepared.range, model.range);
        assert_eq!(
            observed.into_inner(),
            vec![
                projection.to_anchor(start, start_affinity).unwrap(),
                projection.to_anchor(end, end_affinity).unwrap(),
            ]
        );
    }
}

#[test]
fn resize_preparation_refreshes_both_endpoints_and_failure_leaves_original_intact() {
    let screen = anchor_test_screen();
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let mut model = SelectionModel::new();
    model.press((0, 1), Instant::now(), &snapshot);
    model.drag_to((0, 4), &snapshot);
    assert!(model.commit_anchors(&projection));
    let original = model.range;
    let mapped = [GenPos::new(0, 5), GenPos::new(0, 6)];
    let calls = std::cell::Cell::new(0);
    let (mut prepared, invalidated) = model.prepared_against(|anchor| {
        let index = calls.get();
        calls.set(index + 1);
        let position = mapped[index];
        Some((
            position,
            projection.to_anchor(position, anchor.affinity).unwrap(),
        ))
    });
    assert!(!invalidated);
    assert_eq!(calls.get(), 2);
    assert_eq!(
        prepared.range,
        Some(SelectionRange::new(mapped[0], mapped[1]))
    );
    assert_eq!(model.range, original);
    assert!(!prepared.reconcile_anchors(&AnchorMutationBatch::default(), &projection));
    assert_eq!(
        prepared.range,
        Some(SelectionRange::new(mapped[0], mapped[1]))
    );

    for failed_endpoint in 0..2 {
        let calls = std::cell::Cell::new(0);
        let (prepared, invalidated) = model.prepared_against(|anchor| {
            let index = calls.get();
            calls.set(index + 1);
            (index != failed_endpoint)
                .then(|| (projection.resolve_selection(anchor).unwrap(), anchor))
        });
        assert!(invalidated);
        assert_eq!(calls.get(), failed_endpoint + 1);
        assert!(!prepared.has_selection());
        assert!(!prepared.is_dragging());
        assert_eq!(model.range, original);
    }
    assert!(!model.reconcile_anchors(&AnchorMutationBatch::default(), &projection));
    assert_eq!(model.range, original);
}

#[test]
fn losing_either_logical_line_invalidates_the_whole_drag() {
    use crate::content_anchor::AnchorMutation;

    let screen = anchor_test_screen();
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let positions = [GenPos::new(0, 1), GenPos::new(1, 4)];
    let line_ids =
        positions.map(|pos| projection.to_anchor(pos, Affinity::Before).unwrap().line_id);
    assert_ne!(line_ids[0], line_ids[1]);

    for line_id in line_ids {
        let mut model = SelectionModel::new();
        model.press(positions[0], Instant::now(), &snapshot);
        model.drag_to(positions[1], &snapshot);
        assert!(model.commit_anchors(&projection));
        let mut mutations = AnchorMutationBatch::default();
        mutations.push(AnchorMutation::InvalidateLine(line_id));
        assert!(model.reconcile_anchors(&mutations, &projection));
        assert!(!model.has_selection());
        assert!(!model.is_dragging());
        assert_eq!(model.release(), SelectionOutcome::None);
    }
}

#[test]
fn anchored_release_and_failed_commit_preserve_clear_semantics() {
    let screen = anchor_test_screen();
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let mutations = AnchorMutationBatch::default();
    let now = Instant::now();
    let mut model = SelectionModel::new();

    assert!(!model.is_range_empty());
    assert_eq!(model.release(), SelectionOutcome::None);
    model.press((0, 1), now, &snapshot);
    assert!(model.commit_anchors(&projection));
    assert!(model.is_range_empty());
    assert_eq!(model.release(), SelectionOutcome::DragEnded);
    assert!(!model.has_selection());
    assert!(!model.reconcile_anchors(&mutations, &projection));

    model.press((0, 2), now, &snapshot);
    model.drag_to((0, 4), &snapshot);
    assert!(model.commit_anchors(&projection));
    assert_eq!(model.release(), SelectionOutcome::DragEnded);
    assert!(model.has_selection());
    assert!(!model.reconcile_anchors(&mutations, &projection));
    assert!(model.on_key_press());
    assert!(!model.has_selection());
    assert!(!model.reconcile_anchors(&mutations, &projection));

    for invalid_start in [true, false] {
        model.press(if invalid_start { (99, 1) } else { (0, 1) }, now, &snapshot);
        if !invalid_start {
            model.drag_to((99, 1), &snapshot);
        }
        assert!(!model.commit_anchors(&projection));
        assert!(!model.has_selection());
        assert!(!model.is_dragging());
    }
}

#[test]
fn reconciliation_preserves_trailing_blanks_and_reports_only_physical_changes() {
    use crate::content_anchor::AnchorMutation;

    let mut screen = Screen::new(2, 10);
    for ch in "abc".chars() {
        screen.write_char(ch);
    }
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let line_id = projection
        .to_anchor(GenPos::new(0, 0), Affinity::Before)
        .unwrap()
        .line_id;
    let other_line_id = projection
        .to_anchor(GenPos::new(1, 0), Affinity::Before)
        .unwrap()
        .line_id;
    assert_ne!(line_id, other_line_id);

    let mut blanks = SelectionModel::new();
    blanks.press((0, 6), Instant::now(), &snapshot);
    blanks.drag_to((0, 5), &snapshot);
    assert!(blanks.commit_anchors(&projection));
    let original = blanks.range;
    let mut unrelated = AnchorMutationBatch::default();
    unrelated.push(AnchorMutation::ReprojectLine(other_line_id));
    assert!(!blanks.reconcile_anchors(&unrelated, &projection));
    assert_eq!(blanks.range, original);

    let mut letters = SelectionModel::new();
    letters.press((0, 0), Instant::now(), &snapshot);
    letters.drag_to((0, 2), &snapshot);
    assert!(letters.commit_anchors(&projection));
    let original = letters.range;
    let mut same_line = AnchorMutationBatch::default();
    same_line.push(AnchorMutation::ReprojectLine(line_id));
    assert!(!letters.reconcile_anchors(&same_line, &projection));
    assert_eq!(letters.range, original);
}

// ── Semantic double-click smart selection tests (#319) ───────────────────────

fn screen_with_written_line(cols: usize, rows: usize, text: &str) -> Screen {
    let mut screen = Screen::new(rows, cols);
    for ch in text.chars() {
        screen.write_char(ch);
    }
    screen
}

fn selected_screen_text(screen: &Screen, model: &SelectionModel) -> String {
    let Some(bounds) = model.bounds() else {
        return String::new();
    };
    screen.selected_text(bounds)
}

fn double_click_at(screen: &Screen, generation: u64, col: usize) -> SelectionModel {
    let snapshot = screen.terminal_snapshot();
    let mut model = SelectionModel::new();
    let now = Instant::now();
    model.press((generation, col), now, &snapshot);
    model.release();
    model.press(
        (generation, col),
        now + Duration::from_millis(100),
        &snapshot,
    );
    model.release();
    model
}

#[test]
fn smart_double_click_osc8_hyperlink_takes_precedence_across_soft_wrap() {
    let mut screen = Screen::new(3, 12);
    for (idx, ch) in "go https://a/b".chars().enumerate() {
        if idx == 3 {
            screen.open_hyperlink("https://example.com/custom".to_owned(), None);
        }
        screen.write_char(ch);
    }
    screen.close_hyperlink();
    screen.write_char(' ');
    screen.write_char('x');

    // Click inside the wrapped OSC 8 span on row 1 (col 0 = 'a', col 1 = '/').
    let model = double_click_at(&screen, 1, 1);
    assert_eq!(selected_screen_text(&screen, &model), "https://a/b");
}

#[test]
fn smart_double_click_urls_across_soft_wrap_and_boundary_trimming() {
    let line = "see (https://example.com/path?a=1&b=(2)).";
    let screen = screen_with_written_line(20, 4, line);

    // Click inside the URL on row 1 (e.g. "path").
    let model = double_click_at(&screen, 1, 7);
    assert_eq!(
        selected_screen_text(&screen, &model),
        "https://example.com/path?a=1&b=(2)"
    );

    // Click on paired outer ')' at (1, 19) selects inner URL; click on trailing '.' clears.
    let paired_paren = double_click_at(&screen, 1, 19);
    assert_eq!(
        selected_screen_text(&screen, &paired_paren),
        "https://example.com/path?a=1&b=(2)"
    );
    let trailing_dot = double_click_at(&screen, 2, 0);
    assert!(!trailing_dot.has_selection());

    // Unpaired trailing ')' outside URL clears on release.
    let unpaired = screen_with_written_line(45, 2, "see https://example.com/path?a=1&b=(2)).");
    let unpaired_paren = double_click_at(&unpaired, 0, 38);
    assert!(!unpaired_paren.has_selection());

    // mailto: and file:// schemes.
    let mail = screen_with_written_line(40, 2, "contact mailto:dev@example.com, thanks");
    let mail_model = double_click_at(&mail, 0, 16);
    assert_eq!(
        selected_screen_text(&mail, &mail_model),
        "mailto:dev@example.com"
    );

    let file = screen_with_written_line(40, 2, "open file:///tmp/report.html;");
    let file_model = double_click_at(&file, 0, 12);
    assert_eq!(
        selected_screen_text(&file, &file_model),
        "file:///tmp/report.html"
    );
}

#[test]
fn smart_double_click_local_paths_and_line_col_suffixes() {
    let rel = screen_with_written_line(
        80,
        2,
        "Error at crates/harbor-terminal/src/selection_model.rs:42:10, see",
    );
    // Click on filename and on :42:10 suffix.
    assert_eq!(
        selected_screen_text(&rel, &double_click_at(&rel, 0, 18)),
        "crates/harbor-terminal/src/selection_model.rs:42:10"
    );
    assert_eq!(
        selected_screen_text(&rel, &double_click_at(&rel, 0, 56)),
        "crates/harbor-terminal/src/selection_model.rs:42:10"
    );

    let win = screen_with_written_line(60, 2, r"cd C:\Users\dev\my-project\main.rs!");
    assert_eq!(
        selected_screen_text(&win, &double_click_at(&win, 0, 14)),
        r"C:\Users\dev\my-project\main.rs"
    );

    let unc = screen_with_written_line(60, 2, r"dir \\fileserver\share\builds\app.exe");
    assert_eq!(
        selected_screen_text(&unc, &double_click_at(&unc, 0, 18)),
        r"\\fileserver\share\builds\app.exe"
    );

    let unix = screen_with_written_line(60, 2, "cat ~/.config/harbor/config.toml");
    assert_eq!(
        selected_screen_text(&unix, &double_click_at(&unix, 0, 14)),
        "~/.config/harbor/config.toml"
    );

    // Flag assignment `--config=./a.toml`: clicking path selects `./a.toml`, clicking `--config` selects `--config`.
    let flag = screen_with_written_line(40, 2, "run --config=./a.toml");
    assert_eq!(
        selected_screen_text(&flag, &double_click_at(&flag, 0, 15)),
        "./a.toml"
    );
    assert_eq!(
        selected_screen_text(&flag, &double_click_at(&flag, 0, 8)),
        "--config"
    );

    // Colon-separated PATH list keeps individual entries separate.
    let path_env = screen_with_written_line(40, 2, "/usr/bin:/usr/local/bin");
    assert_eq!(
        selected_screen_text(&path_env, &double_click_at(&path_env, 0, 3)),
        "/usr/bin"
    );
    assert_eq!(
        selected_screen_text(&path_env, &double_click_at(&path_env, 0, 15)),
        "/usr/local/bin"
    );
}

#[test]
fn smart_double_click_email_ip_port_host_port_and_uuid() {
    let line = screen_with_written_line(
        100,
        2,
        "user@example.com 127.0.0.1:8080 localhost:3000 550e8400-e29b-41d4-a716-446655440000.",
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 6)),
        "user@example.com"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 22)),
        "127.0.0.1:8080"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 36)),
        "localhost:3000"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 55)),
        "550e8400-e29b-41d4-a716-446655440000"
    );
}

#[test]
fn smart_double_click_quotes_and_brackets_select_inner_only_on_delimiter() {
    let line = screen_with_written_line(
        80,
        2,
        r#"say "https://example.com/a-b" foo(bar_baz, [1, 2])"#,
    );

    // Double-click opening or closing quote selects inner content without quotes.
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 4)),
        "https://example.com/a-b"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 28)),
        "https://example.com/a-b"
    );

    // Double-click inside the quoted string selects the normal semantic token (URL), not the quote span.
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 14)),
        "https://example.com/a-b"
    );
    let quoted_words = screen_with_written_line(40, 2, r#""alpha beta""#);
    assert_eq!(
        selected_screen_text(&quoted_words, &double_click_at(&quoted_words, 0, 0)),
        "alpha beta"
    );
    assert_eq!(
        selected_screen_text(&quoted_words, &double_click_at(&quoted_words, 0, 3)),
        "alpha"
    );

    // Nested brackets: clicking '(' selects inner including '[1, 2]'; clicking '[' selects '1, 2';
    // clicking 'bar_baz' inside selects 'bar_baz'.
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 33)),
        "bar_baz, [1, 2]"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 43)),
        "1, 2"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 36)),
        "bar_baz"
    );

    // Single-character inner content `(x)` survives release.
    let single = screen_with_written_line(20, 2, "f(x)");
    assert_eq!(
        selected_screen_text(&single, &double_click_at(&single, 0, 1)),
        "x"
    );

    // Empty `""` / `()` and unmatched delimiters clear on release.
    let empty_pairs = screen_with_written_line(20, 2, r#""" () ("#);
    assert!(!double_click_at(&empty_pairs, 0, 0).has_selection());
    assert!(!double_click_at(&empty_pairs, 0, 3).has_selection());
    assert!(!double_click_at(&empty_pairs, 0, 6).has_selection());
}

#[test]
fn smart_double_click_compound_identifiers_and_cjk_fallback() {
    let line = screen_with_written_line(
        80,
        2,
        "harbor-terminal --no-default-features v1.2.3 Cargo.toml foo::bar.",
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 3)),
        "harbor-terminal"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 22)),
        "--no-default-features"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 40)),
        "v1.2.3"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 50)),
        "Cargo.toml"
    );
    assert_eq!(
        selected_screen_text(&line, &double_click_at(&line, 0, 59)),
        "foo::bar"
    );
    // Trailing '.' is not part of `foo::bar`.
    assert!(!double_click_at(&line, 0, 64).has_selection());

    // Mixed wide CJK and Latin stops at CJK/Latin boundaries.
    let mixed = screen_with_written_line(20, 2, "中文english测试");
    assert_eq!(
        selected_screen_text(&mixed, &double_click_at(&mixed, 0, 0)),
        "中文"
    );
    assert_eq!(
        selected_screen_text(&mixed, &double_click_at(&mixed, 0, 6)),
        "english"
    );
    assert_eq!(
        selected_screen_text(&mixed, &double_click_at(&mixed, 0, 11)),
        "测试"
    );
}

#[test]
fn smart_double_click_drag_preserves_initial_semantic_token_forward_and_backward() {
    let screen = screen_with_written_line(40, 2, r"cd D:\Code\harbor && cargo test");
    let snapshot = screen.terminal_snapshot();
    let now = Instant::now();

    // Double-click `D:\Code\harbor` (cols 3..=16), drag forward to `cargo` (col 22),
    // then drag back onto `D:\Code\harbor` (col 5).
    let mut forward = SelectionModel::new();
    forward.press((0, 8), now, &snapshot);
    forward.release();
    forward.press((0, 8), now + Duration::from_millis(100), &snapshot);
    assert_eq!(selected_screen_text(&screen, &forward), r"D:\Code\harbor");

    forward.drag_to((0, 22), &snapshot);
    assert_eq!(
        selected_screen_text(&screen, &forward),
        r"D:\Code\harbor && cargo"
    );

    forward.drag_to((0, 5), &snapshot);
    assert_eq!(selected_screen_text(&screen, &forward), r"D:\Code\harbor");

    // Drag backward to `cd` (col 0): preserves right edge of `D:\Code\harbor`.
    forward.drag_to((0, 0), &snapshot);
    assert_eq!(
        selected_screen_text(&screen, &forward),
        r"cd D:\Code\harbor"
    );
}

#[test]
fn block_selection_normalizes_all_four_drag_directions() {
    let screen = test_screen(4, 10);
    let snapshot = screen.terminal_snapshot();
    let now = Instant::now();
    let expected = Some(SelectionBounds::block(1, 2, 3, 6));

    for (anchor, cursor) in [
        ((1, 2), (3, 6)), // top-left -> bottom-right
        ((3, 6), (1, 2)), // bottom-right -> top-left
        ((1, 6), (3, 2)), // top-right -> bottom-left
        ((3, 2), (1, 6)), // bottom-left -> top-right
    ] {
        let mut model = SelectionModel::new();
        assert_eq!(
            model.press_with_mode(anchor, now, &snapshot, SelectionMode::Block),
            SelectionOutcome::DragActive
        );
        model.drag_to(cursor, &snapshot);
        assert_eq!(model.mode(), SelectionMode::Block);
        assert_eq!(model.bounds(), expected);
        assert_eq!(model.release(), SelectionOutcome::DragEnded);
        assert_eq!(model.bounds(), expected);
        assert_eq!(model.mode(), SelectionMode::Block);
    }
}

#[test]
fn block_selection_suppresses_click_chains_and_clears_empty_click() {
    let screen = screen_with_written_line(20, 2, "hello world");
    let snapshot = screen.terminal_snapshot();
    let now = Instant::now();
    let mut model = SelectionModel::new();

    model.press_with_mode((0, 2), now, &snapshot, SelectionMode::Block);
    model.release();
    assert!(!model.has_selection());
    assert_eq!(model.mode(), SelectionMode::Block);

    // Rapid second and third Alt+clicks must not escalate to word or line selection.
    model.press_with_mode(
        (0, 2),
        now + Duration::from_millis(50),
        &snapshot,
        SelectionMode::Block,
    );
    assert_eq!(model.bounds(), Some(SelectionBounds::block(0, 2, 0, 2)));
    assert!(model.is_range_empty());
    model.release();
    assert!(!model.has_selection());

    model.press_with_mode(
        (0, 2),
        now + Duration::from_millis(100),
        &snapshot,
        SelectionMode::Block,
    );
    assert_eq!(model.bounds(), Some(SelectionBounds::block(0, 2, 0, 2)));
    assert!(model.is_range_empty());
    model.release();
    assert!(!model.has_selection());
}

#[test]
fn block_selection_reconciles_on_scrollback_clears_on_eviction_and_resize() {
    let mut screen = Screen::new(3, 10);
    for (row, text) in ["0123456789", "abcdefghij", "ABCDEFGHIJ"]
        .into_iter()
        .enumerate()
    {
        for (col, ch) in text.chars().enumerate() {
            screen.cell_mut(row, col).ch = ch;
        }
    }
    let snapshot = screen.terminal_snapshot();
    let projection = screen.content_projection().unwrap();
    let now = Instant::now();

    let mut model = SelectionModel::new();
    model.press_with_mode((0, 2), now, &snapshot, SelectionMode::Block);
    model.drag_to((2, 5), &snapshot);
    model.release();
    assert!(model.commit_anchors(&projection));
    assert_eq!(model.bounds(), Some(SelectionBounds::block(0, 2, 2, 5)));

    // Non-evicting output/reconciliation keeps exact block (generation, col).
    assert!(!model.reconcile_anchors(&AnchorMutationBatch::default(), &projection));
    assert_eq!(model.bounds(), Some(SelectionBounds::block(0, 2, 2, 5)));

    // Primary-buffer resize/reflow clears block selection.
    let (prepared, invalidated) = model.prepared_against(|_| {
        panic!("block selection must clear without reprojecting anchors on resize")
    });
    assert!(invalidated);
    assert!(!prepared.has_selection());
    assert_eq!(prepared.mode(), SelectionMode::Linear);

    // Evicting a bound generation clears block selection during reconciliation.
    let mut evicted_screen = Screen::new(3, 4);
    evicted_screen.cell_mut(1, 0).ch = 'Z';
    let mut evicted_model = SelectionModel::new();
    let snap = evicted_screen.terminal_snapshot();
    let proj = evicted_screen.content_projection().unwrap();
    evicted_model.press_with_mode((0, 0), now, &snap, SelectionMode::Block);
    evicted_model.drag_to((1, 2), &snap);
    evicted_model.release();
    assert!(evicted_model.commit_anchors(&proj));

    let mut mutations = AnchorMutationBatch::default();
    mutations.push(crate::content_anchor::AnchorMutation::InvalidateLine(
        proj.oldest_anchor().unwrap().line_id,
    ));
    assert!(evicted_model.reconcile_anchors(&mutations, &proj));
    assert!(!evicted_model.has_selection());
    assert_eq!(evicted_model.mode(), SelectionMode::Linear);
}

#[test]
fn block_selection_clears_on_key_press_and_linear_press_resets_mode() {
    let screen = test_screen(3, 10);
    let snapshot = screen.terminal_snapshot();
    let now = Instant::now();
    let mut model = SelectionModel::new();

    model.press_with_mode((0, 1), now, &snapshot, SelectionMode::Block);
    model.drag_to((1, 4), &snapshot);
    model.release();
    assert_eq!(model.mode(), SelectionMode::Block);

    assert!(model.on_key_press());
    assert!(!model.has_selection());
    assert_eq!(model.mode(), SelectionMode::Linear);

    model.press_with_mode((0, 1), now, &snapshot, SelectionMode::Block);
    model.drag_to((1, 4), &snapshot);
    model.release();
    assert_eq!(model.mode(), SelectionMode::Block);

    model.press((0, 2), now + Duration::from_secs(1), &snapshot);
    assert_eq!(model.mode(), SelectionMode::Linear);
}
