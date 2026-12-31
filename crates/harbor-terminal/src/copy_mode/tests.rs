use std::time::Instant;

use super::*;
use crate::Terminal;
use crate::snapshot::CursorShape;

fn make_terminal(rows: usize, cols: usize, lines: &[&str]) -> Terminal {
    let mut t = Terminal::new_headless(rows, cols);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            t.process_output(b"\r\n");
        }
        t.process_output(line.as_bytes());
    }
    t
}

#[test]
fn enters_on_primary_screen_and_rejects_alt_screen() {
    let mut t = make_terminal(4, 12, &["alpha", "beta"]);
    assert!(!t.is_copy_mode_active());
    assert!(t.enter_copy_mode());
    assert!(t.is_copy_mode_active());

    let update = t.read_update(Instant::now());
    let cm = update.copy_mode.expect("copy mode projection present");
    assert_eq!(cm.visual, None);
    assert_eq!(cm.cursor_row, 1);
    assert_eq!(cm.cursor_col, 4);
    assert_eq!(update.snapshot.cursor_shape, CursorShape::Block);
    assert!(!update.snapshot.cursor_blink);
    assert!(update.snapshot.cursor_visible);
    assert!(t.acknowledge_update(&update));

    // Alt-screen transition exits Copy mode automatically.
    t.process_output(b"\x1b[?1049h");
    assert!(t.is_alt_screen());
    assert!(!t.is_copy_mode_active());
    assert!(!t.enter_copy_mode());
}

#[test]
fn enters_at_bottom_row_when_scrolled_into_history() {
    let lines: Vec<String> = (1..=10).map(|i| format!("line-{i:02}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut t = make_terminal(4, 12, &refs);
    t.scroll_viewport_up(3);
    assert_eq!(t.screen().view_offset(), 3);
    assert!(t.enter_copy_mode());
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!(cm.cursor_row, 3);
    assert_eq!(cm.cursor_col, 0);
    assert_eq!(cm.cursor_line_1based, 7);
    assert_eq!(cm.total_lines, 10);
}

#[test]
fn directional_line_and_wide_char_motions() {
    let mut t = make_terminal(3, 12, &["  hi 你好!  ", "second line", "third"]);
    assert!(t.enter_copy_mode());

    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::Up);
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!(cm.cursor_row, 0);

    t.handle_copy_mode_key(CopyModeKey::LineStart);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        0
    );

    t.handle_copy_mode_key(CopyModeKey::FirstNonBlank);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        2
    );

    t.handle_copy_mode_key(CopyModeKey::LineEnd);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        9
    );

    // Move left onto '好' (cols 7..8): should snap to lead col 7.
    t.handle_copy_mode_key(CopyModeKey::Left);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        7
    );

    // Move right from '好' lead cell: steps +2 onto '!' at col 9.
    t.handle_copy_mode_key(CopyModeKey::Right);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        9
    );

    // Move left twice lands on '你' lead col 5.
    t.handle_copy_mode_key(CopyModeKey::Left);
    t.handle_copy_mode_key(CopyModeKey::Left);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        5
    );
}

#[test]
fn word_and_big_word_motions_cross_rows() {
    let mut t = make_terminal(3, 20, &["foo-bar::baz qux", "  next_word! end"]);
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::LineStart);

    // w: foo -> - -> bar -> :: -> baz -> qux -> next_word
    t.handle_copy_mode_key(CopyModeKey::WordForward);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        3
    );
    t.handle_copy_mode_key(CopyModeKey::WordForward);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        4
    );
    t.handle_copy_mode_key(CopyModeKey::WordForward);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        7
    );
    t.handle_copy_mode_key(CopyModeKey::WordForward);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        9
    );
    t.handle_copy_mode_key(CopyModeKey::WordForward);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        13
    );

    // W crosses whitespace to next_word! on row 1.
    t.handle_copy_mode_key(CopyModeKey::BigWordForward);
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!((cm.cursor_row, cm.cursor_col), (1, 2));

    // b back to qux.
    t.handle_copy_mode_key(CopyModeKey::WordBackward);
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!((cm.cursor_row, cm.cursor_col), (0, 13));

    // B from row 0 col 13 goes back to foo-bar::baz at col 0.
    t.handle_copy_mode_key(CopyModeKey::BigWordBackward);
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!((cm.cursor_row, cm.cursor_col), (0, 0));

    // e lands on 'o' of foo (col 2), E lands on 'z' of foo-bar::baz (col 11).
    t.handle_copy_mode_key(CopyModeKey::WordEnd);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        2
    );
    t.handle_copy_mode_key(CopyModeKey::BigWordEnd);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        11
    );
}

#[test]
fn scrollback_viewport_jumps_pages_and_counts() {
    let lines: Vec<String> = (1..=30).map(|i| format!("row-{i:02}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut t = make_terminal(6, 12, &refs);
    assert!(t.enter_copy_mode());

    // gg jumps to oldest line (1).
    t.handle_copy_mode_key(CopyModeKey::PendingG);
    let pending = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!(pending.pending_operator, Some(CopyModePendingOperator::G));
    t.handle_copy_mode_key(CopyModeKey::PendingG);
    let cm = t.read_update(Instant::now()).copy_mode.unwrap();
    assert_eq!(cm.cursor_line_1based, 1);
    assert_eq!(cm.cursor_row, 0);

    // 10G jumps to line 10.
    t.handle_copy_mode_key(CopyModeKey::Digit(1));
    t.handle_copy_mode_key(CopyModeKey::Digit(0));
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .pending_count,
        Some(10)
    );
    t.handle_copy_mode_key(CopyModeKey::BottomOrLine);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        10
    );

    // G jumps to newest line (30).
    t.handle_copy_mode_key(CopyModeKey::BottomOrLine);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        30
    );

    // H / M / L inside visible 6-row viewport (25..=30).
    t.handle_copy_mode_key(CopyModeKey::ViewportTop);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        25
    );
    t.handle_copy_mode_key(CopyModeKey::ViewportMiddle);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        28
    );
    t.handle_copy_mode_key(CopyModeKey::ViewportBottom);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        30
    );

    // HalfPageUp (rows/2 = 3), PageUp (rows = 6), 2HalfPageDown.
    t.handle_copy_mode_key(CopyModeKey::HalfPageUp);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        27
    );
    t.handle_copy_mode_key(CopyModeKey::PageUp);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        21
    );
    t.handle_copy_mode_key(CopyModeKey::Digit(2));
    t.handle_copy_mode_key(CopyModeKey::HalfPageDown);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .cursor_line_1based,
        27
    );

    // Numeric count saturates at MAX_COPY_MODE_COUNT.
    for _ in 0..8 {
        t.handle_copy_mode_key(CopyModeKey::Digit(9));
    }
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .pending_count,
        Some(MAX_COPY_MODE_COUNT)
    );
}

#[test]
fn visual_char_line_block_swap_and_yank() {
    let mut t = make_terminal(4, 16, &["aa bb cc", "11 22 33", "xx yy zz"]);

    // Character visual + o swap + y yank.
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::LineStart);
    t.handle_copy_mode_key(CopyModeKey::ToggleVisualChar);
    t.handle_copy_mode_key(CopyModeKey::Digit(4));
    t.handle_copy_mode_key(CopyModeKey::Right);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().visual,
        Some(CopyModeVisualKind::Character)
    );
    t.handle_copy_mode_key(CopyModeKey::SwapAnchor);
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().cursor_col,
        0
    );
    let out = t.handle_copy_mode_key(CopyModeKey::Yank);
    assert!(out.exited);
    assert_eq!(out.clipboard_text.as_deref(), Some("aa bb"));
    assert!(!t.is_copy_mode_active());

    // Line visual + Enter yank.
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::ToggleVisualLine);
    t.handle_copy_mode_key(CopyModeKey::Up);
    let out = t.handle_copy_mode_key(CopyModeKey::ConfirmYank);
    assert!(out.exited);
    assert_eq!(out.clipboard_text.as_deref(), Some("aa bb cc\n11 22 33"));

    // Block visual (Ctrl+V) + y yank.
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::Up);
    t.handle_copy_mode_key(CopyModeKey::LineStart);
    t.handle_copy_mode_key(CopyModeKey::Right);
    t.handle_copy_mode_key(CopyModeKey::Right);
    t.handle_copy_mode_key(CopyModeKey::Right);
    t.handle_copy_mode_key(CopyModeKey::ToggleVisualBlock);
    t.handle_copy_mode_key(CopyModeKey::Down);
    t.handle_copy_mode_key(CopyModeKey::Down);
    t.handle_copy_mode_key(CopyModeKey::Right);
    let update = t.read_update(Instant::now());
    assert_eq!(update.selection.unwrap().mode, SelectionMode::Block);
    let out = t.handle_copy_mode_key(CopyModeKey::Yank);
    assert!(out.exited);
    assert_eq!(out.clipboard_text.as_deref(), Some("bb\n22\nyy"));
}

#[test]
fn yy_yanks_line_esc_cancels_in_two_steps_and_enter_without_selection_exits() {
    let mut t = make_terminal(3, 12, &["first", "second"]);
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::Yank);
    assert_eq!(
        t.read_update(Instant::now())
            .copy_mode
            .unwrap()
            .pending_operator,
        Some(CopyModePendingOperator::Y)
    );
    let out = t.handle_copy_mode_key(CopyModeKey::Yank);
    assert!(out.exited);
    assert_eq!(out.clipboard_text.as_deref(), Some("second"));

    // Two-step Escape clears visual selection first, then exits.
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::ToggleVisualChar);
    let first_esc = t.handle_copy_mode_key(CopyModeKey::Escape);
    assert!(!first_esc.exited);
    assert!(t.is_copy_mode_active());
    assert_eq!(
        t.read_update(Instant::now()).copy_mode.unwrap().visual,
        None
    );
    let second_esc = t.handle_copy_mode_key(CopyModeKey::Escape);
    assert!(second_esc.exited);
    assert!(!t.is_copy_mode_active());

    // Enter without selection exits without overwriting clipboard.
    assert!(t.enter_copy_mode());
    let out = t.handle_copy_mode_key(CopyModeKey::ConfirmYank);
    assert!(out.exited);
    assert_eq!(out.clipboard_text, None);

    // q exits immediately even with visual active.
    assert!(t.enter_copy_mode());
    t.handle_copy_mode_key(CopyModeKey::ToggleVisualLine);
    let out = t.handle_copy_mode_key(CopyModeKey::Exit);
    assert!(out.exited);
    assert_eq!(out.clipboard_text, None);
    assert!(!t.is_copy_mode_active());
}

#[test]
fn clear_scrollback_and_hard_reset_exit_copy_mode() {
    let lines: Vec<String> = (1..=10).map(|i| format!("l{i}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut t = make_terminal(4, 10, &refs);
    assert!(t.enter_copy_mode());
    assert!(t.clear_scrollback());
    assert!(!t.is_copy_mode_active());

    assert!(t.enter_copy_mode());
    t.hard_reset();
    assert!(!t.is_copy_mode_active());
}
