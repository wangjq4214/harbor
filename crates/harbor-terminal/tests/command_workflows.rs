//! Integration tests for primary-buffer OSC 133 command anchors, prompt
//! navigation, and single-command output extraction under `--no-default-features`.

use std::time::Instant;

use harbor_config::HistoryLimits;
use harbor_terminal::events::CommandStatus;
use harbor_terminal::input::{
    TerminalEvent, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_terminal::render::{RenderTarget, TextMetrics};
use harbor_terminal::{Terminal, TerminalAppearance, TerminalSize};

fn emit_command(term: &mut Terminal, prompt: &str, cmd: &str, out: &str, exit: Option<i32>) {
    term.put_str("\x1b]133;A\x07");
    term.put_str(prompt);
    term.put_str("\x1b]133;B\x07");
    term.put_str(cmd);
    term.put_str("\x1b]133;C\x07\r\n");
    term.put_str(out);
    match exit {
        Some(code) => term.put_str(&format!("\x1b]133;D;{code}\x07")),
        None => term.put_str("\x1b]133;D\x07"),
    }
}

#[test]
fn state_transitions_consecutive_prompts_and_ris_reset() {
    let mut term = Terminal::new_headless(6, 40);
    assert_eq!(term.latest_command_status(), None);

    // Unsupported/empty session degrades to safe no-ops.
    assert!(!term.previous_prompt());
    assert!(!term.next_prompt());
    assert_eq!(term.select_and_extract_command_output(), None);

    // Prompt A -> B -> C (running) -> D;0 -> D;2 -> D (none).
    term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07sleep 1\x1b]133;C\x07\r\n");
    assert_eq!(term.latest_command_status(), Some(CommandStatus::Running));
    term.put_str("running output\r\n");
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("running output")
    );

    term.put_str("\x1b]133;D;0\x07");
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(0)))
    );

    // Consecutive prompts without output keep previous exit code visible.
    term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07\r\n\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(0)))
    );

    // Non-zero exit and D without exit code.
    emit_command(&mut term, "$ ", "false", "", Some(2));
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(2)))
    );
    // Empty output command must not copy an earlier command's output.
    assert_eq!(term.select_and_extract_command_output(), None);

    emit_command(&mut term, "$ ", "ok", "done\r\n", None);
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(None))
    );
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("done")
    );

    // OSC 133 empty reset clears status and history.
    term.put_str("\x1b]133;\x07");
    assert_eq!(term.latest_command_status(), None);
    assert!(!term.previous_prompt());
    assert_eq!(term.select_and_extract_command_output(), None);

    // RIS (ESC c) clears status and history too.
    emit_command(&mut term, "$ ", "echo hi", "hi\r\n", Some(0));
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(0)))
    );
    term.put_bytes(b"\x1bc");
    assert_eq!(term.latest_command_status(), None);
    assert!(!term.previous_prompt());
    assert_eq!(term.select_and_extract_command_output(), None);
}

#[test]
fn alternate_screen_isolates_primary_command_history_and_status() {
    let mut term = Terminal::new_headless(6, 40);
    emit_command(&mut term, "$ ", "echo one", "one\r\n", Some(0));
    emit_command(&mut term, "$ ", "echo two", "two\r\n", Some(3));
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(3)))
    );

    // Enter alternate screen and emit misleading OSC 133 sequences + reset.
    term.put_str("\x1b[?1049h");
    term.put_str(
        "\x1b]133;A\x07ALT\x1b]133;B\x07vim\x1b]133;C\x07\r\nalt text\r\n\x1b]133;D;99\x07",
    );
    term.put_str("\x1b]133;\x07");

    // Primary status remains intact; alt-screen navigation/copy are safe no-ops.
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(3)))
    );
    assert!(!term.previous_prompt());
    assert!(!term.next_prompt());
    assert_eq!(term.select_and_extract_command_output(), None);

    // Exit alternate screen: primary history and output are untouched.
    term.put_str("\x1b[?1049l");
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(3)))
    );
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("two")
    );
    assert!(term.previous_prompt());
    assert!(term.previous_prompt());
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("one")
    );
}

#[test]
fn prompt_navigation_and_output_extraction_survive_reflow_and_soft_wraps() {
    let mut term = Terminal::new_headless(4, 20);
    emit_command(
        &mut term,
        "$ ",
        "seq",
        "1234567890abcdefghij\r\nline-two\r\n",
        Some(0),
    );
    emit_command(&mut term, "$ ", "echo tail", "tail-line\r\n", Some(0));
    term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(term.snapshot().view_offset, 0);

    // Shrink width from 20 -> 10 so the 20-char line soft-wraps into 2 physical rows.
    assert!(term.resize_if_changed(TerminalSize { rows: 4, cols: 10 }));

    // Navigate from current idle prompt -> `echo tail` -> `seq`.
    assert!(term.previous_prompt());
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("tail-line")
    );

    assert!(term.previous_prompt());
    assert!(term.snapshot().view_offset > 0);
    let copied = term
        .select_and_extract_command_output()
        .expect("navigated command output after reflow");
    assert_eq!(copied, "1234567890abcdefghij\nline-two");
    let update = term.read_update(Instant::now());
    assert!(update.projection().selection.is_some());
    assert_eq!(term.selection_text(), "1234567890abcdefghij\nline-two");

    // Step forward cleanly and clamp at last prompt.
    assert!(term.next_prompt());
    assert!(term.next_prompt());
    assert_eq!(term.snapshot().view_offset, 0);
    assert!(!term.next_prompt());
}

#[test]
fn copy_output_prefers_navigated_or_selected_command_and_handles_single_cell_and_inline_c() {
    let mut term = Terminal::new_headless(10, 40);
    let metrics = TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 15.0,
        underline_position: 17.0,
        underline_thickness: 1.0,
        strikethrough_position: 10.0,
        strikethrough_thickness: 1.0,
    };
    term.set_input_geometry(
        RenderTarget::new((0.0, 0.0), (400, 200), (400, 200)),
        &metrics,
    );

    // Command 0: single-cell output without trailing newline.
    term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07printf x\x1b]133;C\x07\r\nx\x1b]133;D;0\x07\r\n");
    // Command 1: C emitted after newline.
    term.put_str(
        "\x1b]133;A\x07$ \x1b]133;B\x07echo mid\r\n\x1b]133;C\x07alpha\r\nbeta\x1b]133;D;0\x07\r\n",
    );
    // Command 2: latest command.
    emit_command(&mut term, "$ ", "echo last", "gamma\r\n", Some(0));

    // Without focus or selection, copies latest command (Command 2).
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("gamma")
    );

    // Drag a selection inside Command 1's output (row 3: "alpha").
    let now = Instant::now();
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (5.0, 65.0),
        TerminalPointerPhase::Down,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (35.0, 65.0),
        TerminalPointerPhase::Move,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (35.0, 65.0),
        TerminalPointerPhase::Up,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    let _ = now;
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("alpha\nbeta")
    );

    // Navigate to Command 0 and extract its single-cell output without newline.
    assert!(term.previous_prompt());
    assert!(term.previous_prompt());
    assert!(term.previous_prompt());
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("x")
    );
    assert!(
        term.read_update(Instant::now())
            .projection()
            .selection
            .is_some()
    );
}

#[test]
fn scrollback_eviction_and_csi_3j_invalidate_evicted_records_safely() {
    let mut term = Terminal::builder(harbor_terminal::TerminalSize { rows: 4, cols: 20 })
        .appearance(TerminalAppearance::default())
        .history(HistoryLimits {
            max_rows: 4,
            max_bytes: 4096,
        })
        .build();

    emit_command(&mut term, "$ ", "cmd0", "a0\r\na1\r\n", Some(0));
    emit_command(&mut term, "$ ", "cmd1", "b0\r\nb1\r\nb2\r\nb3\r\n", Some(0));
    emit_command(&mut term, "$ ", "cmd2", "c0\r\n", Some(0));

    // cmd0 scrolled past 4-row history limit; cmd2 is still live.
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("c0")
    );

    // CSI 3 J clears saved scrollback while preserving live viewport and latest status.
    term.put_str("\x1b[3J");
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(0)))
    );
    assert_eq!(
        term.select_and_extract_command_output().as_deref(),
        Some("c0")
    );

    // Large output evicts output_start of a running command: copy must return None, not partial tail.
    term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07big\x1b]133;C\x07\r\n");
    for i in 0..20 {
        term.put_str(&format!("line-{i}\r\n"));
    }
    term.put_str("\x1b]133;D;0\x07");
    assert_eq!(
        term.latest_command_status(),
        Some(CommandStatus::Finished(Some(0)))
    );
    assert_eq!(term.select_and_extract_command_output(), None);
}

#[test]
fn capture_command_output_or_screen_is_read_only_and_falls_back_cleanly() {
    // Empty/unwritten terminal yields None.
    let empty = Terminal::new_headless(6, 40);
    assert_eq!(empty.capture_command_output_or_screen(), None);

    // Ordinary shell without OSC 133 falls back to visible screen text without trailing blank rows.
    let mut plain = Terminal::new_headless(6, 40);
    plain.put_str("plain line 1\r\nplain line 2\r\n");
    let captured = plain
        .capture_command_output_or_screen()
        .expect("visible fallback");
    assert_eq!(captured, "plain line 1\nplain line 2");

    // Leading indentation and internal blank lines are preserved while trailing blank rows are trimmed.
    let mut indented = Terminal::new_headless(6, 40);
    indented.put_str("  a\r\n\r\n  b\r\n");
    assert_eq!(
        indented.capture_command_output_or_screen().as_deref(),
        Some("  a\n\n  b")
    );

    // Primary shell with OSC 133 resolves latest, selection-overlapping, and navigated output
    // without mutating selection or view_offset.
    let mut term = Terminal::new_headless(10, 40);
    let metrics = TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 15.0,
        underline_position: 17.0,
        underline_thickness: 1.0,
        strikethrough_position: 10.0,
        strikethrough_thickness: 1.0,
    };
    term.set_input_geometry(
        RenderTarget::new((0.0, 0.0), (400, 200), (400, 200)),
        &metrics,
    );
    emit_command(&mut term, "$ ", "cmd0", "zero\r\n", Some(0));
    emit_command(&mut term, "$ ", "cmd1", "one-a\r\none-b\r\n", Some(0));
    emit_command(&mut term, "$ ", "cmd2", "two\r\n", Some(0));

    // Latest executed command by default.
    assert_eq!(
        term.capture_command_output_or_screen().as_deref(),
        Some("two")
    );
    assert_eq!(term.selection_text(), "");

    // User selection inside cmd1 selects cmd1's output while keeping original selection intact.
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (5.0, 65.0),
        TerminalPointerPhase::Down,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (35.0, 65.0),
        TerminalPointerPhase::Move,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    term.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
        (35.0, 65.0),
        TerminalPointerPhase::Up,
        TerminalPointerButton::Left,
        1,
    )))
    .unwrap();
    let sel_before = term.selection_text();
    let offset_before = term.snapshot().view_offset;
    assert_eq!(
        term.capture_command_output_or_screen().as_deref(),
        Some("one-a\none-b")
    );
    assert_eq!(term.selection_text(), sel_before);
    assert_eq!(term.snapshot().view_offset, offset_before);

    // Navigated prompt takes precedence without mutating selection.
    assert!(term.previous_prompt());
    assert!(term.previous_prompt());
    assert!(term.previous_prompt());
    assert_eq!(
        term.capture_command_output_or_screen().as_deref(),
        Some("zero")
    );
    assert_eq!(term.selection_text(), sel_before);

    // Alternate screen falls back to alt visible screen rather than saved primary OSC 133 output.
    term.put_str("\x1b[?1049hALT-EDITOR-VIEW");
    let alt = term
        .capture_command_output_or_screen()
        .expect("alt visible fallback");
    assert!(alt.contains("ALT-EDITOR-VIEW"));
    assert!(!alt.contains("zero"));
    term.put_str("\x1b[?1049l");

    // Empty OSC 133 command output falls back to visible screen text.
    let mut empty_cmd = Terminal::new_headless(6, 40);
    emit_command(&mut empty_cmd, "$ ", "noop", "", Some(0));
    let fallback = empty_cmd
        .capture_command_output_or_screen()
        .expect("fallback on empty command output");
    assert!(fallback.contains("noop"));
}

#[test]
fn osc133_duration_projection_respects_alt_screen_reset_and_never_alters_text() {
    use std::time::{Duration, Instant};
    let t0 = Instant::now();
    let mut term = Terminal::new_headless(8, 40);

    term.put_str_at(
        "\x1b]133;A\x07$ \x1b]133;B\x07echo hi\x1b]133;C\x07\r\n",
        t0,
    );
    assert_eq!(term.latest_command_duration_ms(), None);
    let running = term.read_update(t0 + Duration::from_secs(5));
    assert!(running.command_durations.is_empty());
    // Running command never schedules periodic timer wakeups for duration.
    assert!(running.frame_demand.deadline.is_none());

    term.put_str_at("hi\r\n\x1b]133;D;0\x07", t0 + Duration::from_millis(250));
    assert_eq!(term.latest_command_duration_ms(), Some(250));
    let done = term.read_update(t0 + Duration::from_millis(250));
    assert_eq!(done.command_durations.len(), 1);
    assert_eq!(done.command_durations[0].row, 0);
    assert_eq!(done.command_durations[0].duration_ms, 250);
    assert_eq!(done.snapshot.rows, 8);
    assert_eq!(done.snapshot.cols, 40);
    assert_eq!(term.row_text(0).trim_end(), "$ echo hi");

    // Alternate screen hides duration projections while preserving primary metadata.
    term.put_str("\x1b[?1049hALT");
    let alt = term.read_update(t0 + Duration::from_millis(300));
    assert!(alt.command_durations.is_empty());
    assert_eq!(term.latest_command_duration_ms(), Some(250));
    term.put_str("\x1b[?1049l");

    let restored = term.read_update(t0 + Duration::from_millis(300));
    assert_eq!(restored.command_durations.len(), 1);

    // ClearScrollback keeps live primary row durations; RIS clears everything.
    term.put_str("\x1bc");
    let reset = term.read_update(t0 + Duration::from_millis(400));
    assert_eq!(term.latest_command_duration_ms(), None);
    assert!(reset.command_durations.is_empty());
}
