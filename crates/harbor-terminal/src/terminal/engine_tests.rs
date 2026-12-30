use crate::Terminal;
use crate::input::{
    Preedit, TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyboardEvent,
    TerminalModifiers,
};
use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Instant,
};

#[test]
fn cursor_only_blinks_while_terminal_has_focus() {
    let mut terminal = Terminal::new_headless(3, 8);
    let interval = std::time::Duration::from_millis(harbor_config::BLINK_INTERVAL_MS);
    let now = Instant::now();
    assert_eq!(terminal.frame_demand(now).deadline, None);
    assert!(terminal.blink_visible_at(now + interval));

    for _ in 0..2 {
        terminal
            .handle_event(TerminalEvent::Focus(TerminalFocusEvent::Gained))
            .unwrap();
        let now = Instant::now();
        let edge = terminal
            .frame_demand(now)
            .deadline
            .expect("focused blink deadline");
        assert!(terminal.blink_visible_at(now));
        assert!(!terminal.blink_visible_at(edge));
        let focused = terminal.read_update(now);
        assert!(terminal.acknowledge_update(&focused));

        let lost = terminal
            .handle_event_with_outcome(TerminalEvent::Focus(TerminalFocusEvent::Lost))
            .unwrap();
        assert!(lost.redraw);
        assert_eq!(terminal.frame_demand(now).deadline, None);
        assert!(terminal.blink_visible_at(edge));
        assert!(terminal.blink_visible_at(edge + interval));
    }
}

#[test]
fn polling_and_updates_share_scheduling_without_consuming_redraw() {
    let mut terminal = Terminal::new_headless(3, 8);
    let now = Instant::now();
    for bytes in [
        &b""[..],
        &b"\x1b[2;2H"[..],
        &b"\x1b[?2026h"[..],
        &b"\x1b[?2026l"[..],
        &b"\x1b[2 q"[..],
        &b"\x1b[?25l"[..],
        &b"\x1b[?25h\x1b[1 q"[..],
    ] {
        terminal.put_bytes(bytes);
        let update = terminal.read_update(now);
        assert_eq!(terminal.frame_demand(now), update.frame_demand);
        assert_eq!(terminal.read_update(now).frame_demand, update.frame_demand);
        assert!(terminal.acknowledge_update(&update));
        assert!(!terminal.frame_demand(now).redraw_now);
    }

    terminal
        .handle_event(TerminalEvent::Preedit(Preedit::new("compose", None)))
        .unwrap();
    let update = terminal.read_update(now);
    assert!(update.frame_demand.redraw_now);
    assert_eq!(terminal.frame_demand(now), update.frame_demand);
    assert!(terminal.acknowledge_update(&update));
    terminal.clear_preedit();
    assert_eq!(
        terminal.frame_demand(now),
        terminal.read_update(now).frame_demand
    );
}

#[test]
fn overdue_autoscroll_remains_scheduled_while_ordinary_present_is_deferred() {
    use crate::input::{TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase};
    use crate::render::RenderViewport;
    let mut terminal = Terminal::new_headless(4, 8);
    terminal.put_str(&"line\r\n".repeat(20));
    terminal.put_bytes(b"\x1b[2 q"); // Isolate the pointer deadline from cursor blink.
    terminal
        .pointer
        .set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
    let now = Instant::now();
    for (phase, y) in [
        (TerminalPointerPhase::Down, 25.0),
        (TerminalPointerPhase::Move, 1.0),
    ] {
        terminal.pointer.handle_pointer(
            &mut terminal.screen,
            TerminalPointerEvent::new((1.0, y), phase, TerminalPointerButton::Left, 7),
            now,
        );
    }
    let deadline = terminal
        .pointer
        .auto_scroll_deadline()
        .expect("active drag timer");
    assert!(deadline > now);
    assert!(terminal.acknowledge_update(&terminal.read_update(now)));
    terminal.put_bytes(b"\x1b[?2026h");
    for (at, redraw) in [(now, false), (deadline, true)] {
        let update = terminal.read_update(at);
        assert!(!update.frame_demand.ordinary_present_eligible);
        assert_eq!(update.frame_demand.deadline, Some(deadline));
        assert_eq!(update.frame_demand.redraw_now, redraw);
        assert_eq!(terminal.frame_demand(at), update.frame_demand);
    }
}

#[derive(Clone)]
struct RecordingWriter(Arc<Mutex<Vec<u8>>>);

impl Write for RecordingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn terminal_with_recorded_output() -> (Terminal, RecordingWriter) {
    let writer = RecordingWriter(Arc::new(Mutex::new(Vec::new())));
    let terminal = Terminal::new_headless_with_io(3, 8, std::io::empty(), writer.clone(), || true);
    (terminal, writer)
}

#[test]
fn escape_without_local_selection_reaches_primary_and_alternate_pty() {
    for alternate in [false, true] {
        let (mut terminal, RecordingWriter(written)) = terminal_with_recorded_output();
        if alternate {
            terminal.put_bytes(b"\x1b[?1049h");
        }
        assert_eq!(terminal.is_alt_screen(), alternate);
        for _ in 0..2 {
            terminal
                .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                    TerminalKey::Escape,
                    TerminalModifiers::default(),
                )))
                .unwrap();
        }
        terminal
            .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::Escape,
                TerminalModifiers::default(),
            )))
            .unwrap();
        assert!(terminal.flush_pty_writer_for_test());
        assert_eq!(
            *written.lock().unwrap(),
            b"\x1b\x1b",
            "alternate={alternate}"
        );
    }
}

#[test]
fn escape_consumes_local_selection_or_drag_then_next_escape_reaches_pty() {
    use crate::input::{TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase};
    use crate::render::RenderViewport;
    for (dragged, released) in [(false, false), (true, false), (true, true)] {
        let (mut terminal, RecordingWriter(written)) = terminal_with_recorded_output();
        terminal.put_str("abcdefgh");
        terminal
            .pointer
            .set_viewport(RenderViewport::with_padding(10.0, 20.0, 0.0));
        let pointer = |phase, x| {
            TerminalEvent::Pointer(TerminalPointerEvent::new(
                (x, 1.0),
                phase,
                TerminalPointerButton::Left,
                7,
            ))
        };
        terminal
            .handle_event(pointer(TerminalPointerPhase::Down, 11.0))
            .unwrap();
        if dragged {
            terminal
                .handle_event(pointer(TerminalPointerPhase::Move, 41.0))
                .unwrap();
        }
        if released {
            terminal
                .handle_event(pointer(TerminalPointerPhase::Up, 41.0))
                .unwrap();
        }
        let escape = || {
            TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Escape,
                TerminalModifiers::default(),
            ))
        };
        let canceled = terminal.handle_event_with_outcome(escape()).unwrap();
        assert!(canceled.redraw);
        assert_eq!(
            canceled.release_pointer,
            if released { None } else { Some(7) }
        );
        assert!(!terminal.pointer.has_selection_state());
        assert!(!terminal.pointer.has_active_pointer());
        assert!(terminal.flush_pty_writer_for_test());
        assert!(
            written.lock().unwrap().is_empty(),
            "local cancellation must not reach child"
        );
        terminal.handle_event(escape()).unwrap();
        assert!(terminal.flush_pty_writer_for_test());
        assert_eq!(
            *written.lock().unwrap(),
            b"\x1b",
            "next Esc must reach child"
        );
    }
}
#[test]
fn event_dispatch_preserves_escape_passthrough_ime_focus_and_keyup_policy() {
    let (mut terminal, RecordingWriter(written)) = terminal_with_recorded_output();
    let now = Instant::now();
    let key = |key| {
        TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
            key,
            TerminalModifiers::default(),
        ))
    };

    terminal.handle_event(key(TerminalKey::Escape)).unwrap();
    terminal
        .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
            TerminalKey::Character('x'),
            TerminalModifiers::default(),
        )))
        .unwrap();
    assert!(terminal.flush_pty_writer_for_test());
    assert_eq!(*written.lock().unwrap(), b"\x1b");
    assert!(terminal.frame_demand(now).redraw_now);

    terminal
        .handle_event(key(TerminalKey::Character('x')))
        .unwrap();
    assert!(terminal.frame_demand(now).redraw_now);
    terminal
        .handle_event(TerminalEvent::Preedit(Preedit::new("compose", None)))
        .unwrap();
    let committed = terminal
        .handle_event_with_outcome(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(
            "界".into(),
        )))
        .unwrap();
    assert!(committed.redraw);
    assert!(terminal.preedit().is_none());

    terminal.put_bytes(b"\x1b[?1004h");
    terminal
        .handle_event(TerminalEvent::Focus(TerminalFocusEvent::Gained))
        .unwrap();
    terminal
        .handle_event(TerminalEvent::Focus(TerminalFocusEvent::Gained))
        .unwrap();
    terminal
        .handle_event(TerminalEvent::Preedit(Preedit::new("pending", None)))
        .unwrap();
    let lost = terminal
        .handle_event_with_outcome(TerminalEvent::Focus(TerminalFocusEvent::Lost))
        .unwrap();
    assert!(lost.redraw);
    assert!(terminal.preedit().is_none());
    assert!(terminal.flush_pty_writer_for_test());
    assert_eq!(*written.lock().unwrap(), "\x1bx界\x1b[I\x1b[O".as_bytes());
}

mod retain_geometry_tests {
    use std::time::Instant;

    use harbor_text::TextMetrics;

    use crate::events;
    use crate::input::{self, TerminalEvent, TerminalEventOutcome, TerminalPointerEvent};
    use crate::layout::RenderViewport;
    use crate::scrollbar_geometry;
    use crate::snapshot;
    use crate::types::RenderTarget;
    use crate::{Terminal, TerminalAppearance, TerminalOptions, TerminalSize};

    use super::super::projection::retain_geometry_changed;

    fn sample_metrics() -> TextMetrics {
        TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 16.0,
            underline_thickness: 2.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 2.0,
        }
    }

    #[test]
    fn should_keep_retain_valid_when_viewport_and_grid_match() {
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();

        assert!(!retain_geometry_changed(viewport, grid, target, &metrics));
    }

    #[test]
    fn should_invalidate_retain_when_allocation_changes() {
        let metrics = sample_metrics();
        let committed = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let resized = RenderTarget::new((0.0, 0.0), (400, 300), (400, 300));
        let viewport = RenderViewport::from_target(committed, &metrics);
        let grid = viewport.compute_grid_size();

        assert!(retain_geometry_changed(viewport, grid, resized, &metrics));
    }

    #[test]
    fn should_invalidate_retain_when_grid_mismatches_viewport() {
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();
        let stale_grid = TerminalSize {
            rows: grid.rows + 1,
            cols: grid.cols,
        };

        assert!(retain_geometry_changed(
            viewport, stale_grid, target, &metrics
        ));
    }

    #[test]
    fn terminal_options_applies_all_startup_policies() {
        let appearance = TerminalAppearance::new([0.1, 0.2, 0.3, 0.4]);
        let history = harbor_config::HistoryLimits {
            max_rows: 16,
            max_bytes: 512,
        };
        let options = TerminalOptions::new()
            .appearance(appearance)
            .history(history)
            .clipboard_delivery(events::ClipboardDelivery::Discard)
            .backdrop_available(true)
            .host_driven_resize(true);
        let terminal = Terminal::with_options(4, 12, options);

        assert_eq!(terminal.clear_rgba(true), appearance.clear_rgba(true));
        assert_eq!(terminal.screen().history_limits(), history);
        assert_eq!(
            terminal.io.clipboard_delivery(),
            events::ClipboardDelivery::Discard
        );
        assert!(terminal.backdrop_available);
        assert!(terminal.host_driven_resize);
    }

    #[test]
    fn terminal_builder_applies_all_startup_policies() {
        let appearance = TerminalAppearance::new([0.2, 0.3, 0.4, 0.5]);
        let history = harbor_config::HistoryLimits {
            max_rows: 32,
            max_bytes: 1024,
        };
        let terminal = Terminal::builder(TerminalSize { rows: 6, cols: 14 })
            .appearance(appearance)
            .history(history)
            .clipboard_delivery(events::ClipboardDelivery::Discard)
            .backdrop_available(true)
            .host_driven_resize(true)
            .build();

        assert_eq!(terminal.screen().rows(), 6);
        assert_eq!(terminal.screen().cols(), 14);
        assert_eq!(terminal.clear_rgba(true), appearance.clear_rgba(true));
        assert_eq!(terminal.screen().history_limits(), history);
        assert_eq!(
            terminal.io.clipboard_delivery(),
            events::ClipboardDelivery::Discard
        );
        assert!(terminal.backdrop_available);
        assert!(terminal.host_driven_resize);
    }

    #[test]
    fn command_scroll_up_and_down_track_redraw_and_guard_alt_screen() {
        let mut terminal = Terminal::new_headless(2, 8);
        terminal.put_bytes(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        terminal.io.set_suppress_scroll_snap(true);

        let up = terminal.command_scroll_up(2);
        assert!(up.redraw);
        assert_eq!(terminal.screen().view_offset(), 2);

        let down = terminal.command_scroll_down(1);
        assert!(down.redraw);
        assert_eq!(terminal.screen().view_offset(), 1);

        let down_rest = terminal.command_scroll_down(5);
        assert!(down_rest.redraw);
        assert_eq!(terminal.screen().view_offset(), 0);

        let noop = terminal.command_scroll_down(1);
        assert!(!noop.redraw);

        // Alternate screen ignores viewport scrolling commands safely.
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.is_alt_screen());
        assert_eq!(
            terminal.command_scroll_up(2),
            TerminalEventOutcome::default()
        );
        assert_eq!(
            terminal.command_scroll_down(2),
            TerminalEventOutcome::default()
        );
    }

    #[test]
    fn scrollbar_mark_click_jumps_focuses_and_suppresses_scroll_snap() {
        let mut terminal = Terminal::new_headless(4, 20);
        for i in 0..30 {
            let code = if i == 4 { 1 } else { 0 };
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07c{i}\x1b]133;C\x07\r\nout-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 600), (400, 600));
        terminal.pointer.set_viewport(viewport);

        let snap = terminal.snapshot();
        let marks = terminal.screen.scrollbar_mark_targets();
        let (_, fail_mark) = marks
            .iter()
            .copied()
            .find(|(_, m)| m.kind == snapshot::CommandMarkKind::Fail)
            .expect("fail mark must exist");
        let rect = scrollbar_geometry::compute_mark_rect_metrics(
            scrollbar_geometry::ScrollbarMetrics::from_snapshot(&snap),
            &viewport,
            fail_mark.generation,
        )
        .expect("fail mark rect must exist");
        let click_pos = ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);

        terminal
            .handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
                click_pos,
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                42,
            )))
            .unwrap();
        assert!(terminal.screen().view_offset() > 0);
        assert_eq!(
            terminal.select_and_extract_command_output().as_deref(),
            Some("out-4")
        );

        // OSC 133;D arriving with no visible cell change still marks ordinary_present.
        let now = Instant::now();
        let first = terminal.read_update(now);
        assert!(terminal.acknowledge_update(&first));
        terminal.put_bytes(b"\x1b]133;D;0\x07");
        let after = terminal.read_update(now);
        assert!(after.frame_demand.redraw_now);
    }

    #[test]
    fn scrollbar_marks_respect_alt_screen_reflow_clear_ris_and_vt_mouse() {
        let mut terminal = Terminal::new_headless(4, 20);
        for i in 0..20 {
            let code = if i == 3 { 2 } else { 0 };
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07cmd-{i}\x1b]133;C\x07\r\nout-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
        let initial_marks = terminal.screen.scrollbar_marks();
        assert!(!initial_marks.is_empty());
        assert!(
            initial_marks
                .iter()
                .any(|m| m.kind == snapshot::CommandMarkKind::Fail)
        );

        // Alternate screen hides marks and blocks failed navigation; exiting restores them.
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.is_alt_screen());
        assert!(terminal.screen.scrollbar_marks().is_empty());
        assert!(!terminal.previous_failed_command());
        assert!(!terminal.next_failed_command());
        terminal.put_bytes(b"\x1b[?1049l");
        assert!(!terminal.is_alt_screen());
        assert_eq!(terminal.screen.scrollbar_marks(), initial_marks);

        // Resize / reflow keeps valid projected marks.
        terminal.resize_if_changed(TerminalSize { rows: 6, cols: 12 });
        let reflowed_marks = terminal.screen.scrollbar_marks();
        assert!(!reflowed_marks.is_empty());
        assert!(
            reflowed_marks
                .iter()
                .any(|m| m.kind == snapshot::CommandMarkKind::Fail)
        );

        // VT mouse tracking forwards pointer events rather than jumping on mark clicks.
        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 600), (400, 600));
        terminal.pointer.set_viewport(viewport);
        terminal.put_bytes(b"\x1b[?1000h");
        let snap = terminal.snapshot();
        let fail_mark = reflowed_marks
            .iter()
            .find(|m| m.kind == snapshot::CommandMarkKind::Fail)
            .copied()
            .unwrap();
        let rect = scrollbar_geometry::compute_mark_rect_metrics(
            scrollbar_geometry::ScrollbarMetrics::from_snapshot(&snap),
            &viewport,
            fail_mark.generation,
        )
        .unwrap();
        let click_pos = ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);
        let mouse_res = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            click_pos,
            input::TerminalPointerPhase::Down,
            input::TerminalPointerButton::Left,
            99,
        )));
        // Headless terminal has no PTY: returning Err proves the click was forwarded to VT mouse reporting.
        assert!(mouse_res.is_err());
        assert_eq!(terminal.screen().view_offset(), 0);
        terminal.put_bytes(b"\x1b[?1000l");

        // ClearScrollback clears stale marks cleanly.
        assert!(terminal.clear_scrollback());
        assert!(terminal.screen.scrollbar_marks().is_empty());

        // Rebuild marks, then verify hard_reset (RIS) clears them.
        for i in 0..12 {
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07r{i}\x1b]133;C\x07\r\no{i}\r\n\x1b]133;D;1\x07"
            ));
        }
        assert!(!terminal.screen.scrollbar_marks().is_empty());
        terminal.hard_reset();
        assert!(terminal.screen.scrollbar_marks().is_empty());
        assert!(!terminal.previous_failed_command());
    }

    #[test]
    fn sticky_prompt_click_jumps_focuses_respects_scrollbar_vt_mouse_and_lifecycle() {
        let mut terminal = Terminal::new_headless(6, 30);
        terminal.put_str("\x1b]133;A\x07\x1b[32m$ \x1b[0m\x1b]133;B\x07long-cmd\r\n\x1b]133;C\x07");
        for i in 0..12 {
            terminal.put_str(&format!(
                "\x1b]8;;https://example.com/{i}\x07out-{i}\x1b]8;;\x07\r\n"
            ));
        }
        terminal.put_str("\x1b]133;D;0\x07");
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());

        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 140), (400, 140));
        terminal.pointer.set_viewport(viewport);
        terminal.command_scroll_up(6);
        let scrolled_offset = terminal.screen().view_offset();
        assert!(scrolled_offset > 0);
        let update = terminal.read_update(Instant::now());
        let header = update.sticky_prompt.as_ref().expect("active sticky header");
        assert_eq!(header.row_count(), 1);

        // Scrollbar hit takes precedence over sticky header at the right edge.
        let sb_thumb = scrollbar_geometry::compute_thumb_rect(&update.snapshot, &viewport).unwrap();
        let right_click = ((sb_thumb[0] + sb_thumb[2]) * 0.5, viewport.padding + 2.0);
        let sb_outcome = terminal
            .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
                right_click,
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                1,
            )))
            .unwrap();
        assert!(sb_outcome.capture_pointer.is_some() || terminal.screen().view_offset() != 0);
        let _ = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            right_click,
            input::TerminalPointerPhase::Up,
            input::TerminalPointerButton::Left,
            1,
        )));

        // Re-position into output and wheel over header scrolls normally.
        terminal.screen.scroll_to_bottom();
        terminal.command_scroll_up(6);
        let before_wheel = terminal.screen().view_offset();
        let _ = terminal
            .handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
                (20.0, viewport.padding + 4.0),
                input::TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
                input::TerminalPointerButton::None,
                2,
            )))
            .unwrap();
        assert!(terminal.screen().view_offset() >= before_wheel);

        // Re-enter output and verify left-click on sticky header jumps, focuses, suppresses selection/link.
        terminal.screen.scroll_to_bottom();
        terminal.command_scroll_up(6);
        let down = terminal
            .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
                (30.0, viewport.padding + 5.0),
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                3,
            )))
            .unwrap();
        assert!(down.redraw);
        assert!(down.capture_pointer.is_none());
        assert!(down.hyperlink_activation.is_none());
        assert!(terminal.pointer.bounds().is_none());
        assert!(terminal.screen().view_offset() > 0);
        // Shared focused_command_id targets this command for output extraction.
        assert!(terminal.screen.resolve_command_output_range(None).is_some());

        // Alternate screen hides sticky header; exiting restores it.
        terminal.command_scroll_up(6);
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
        terminal.put_bytes(b"\x1b[?1049l");

        // VT mouse tracking takes precedence over sticky header click.
        terminal.command_scroll_up(6);
        terminal.put_bytes(b"\x1b[?1000h");
        let vt_res = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (30.0, viewport.padding + 5.0),
            input::TerminalPointerPhase::Down,
            input::TerminalPointerButton::Left,
            4,
        )));
        assert!(vt_res.is_err());
        terminal.put_bytes(b"\x1b[?1000l");

        // ClearScrollback & hard_reset clear sticky header.
        assert!(terminal.clear_scrollback());
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
        terminal.put_str("\x1b]133;A\x07$ \x1b]133;B\x07cmd2\r\n\x1b]133;C\x07");
        for i in 0..12 {
            terminal.put_str(&format!("line-{i}\r\n"));
        }
        terminal.put_str("\x1b]133;D;0\x07");
        terminal.command_scroll_up(6);
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_some());
        terminal.hard_reset();
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
    }
}
