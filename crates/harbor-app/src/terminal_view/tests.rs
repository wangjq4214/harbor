#[path = "tests/gpu.rs"]
mod gpu;

use super::*;
use harbor_terminal::Terminal;
use harbor_terminal::input::{
    Preedit, TerminalKey, TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton,
    TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_widget::ext::{
    EventCtx, EventHandled, ExternalDrawContext, FocusEvent, ImePreedit, Key, Key as WidgetKey,
    KeyLocation, KeyMetadata, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase,
    UiEvent, Viewport,
};
use harbor_widget::prelude::{CursorShape, Point, Rect, Size};
use std::cell::Cell;
use std::sync::atomic::AtomicBool;

fn test_remote_bridge(
    draw_id: impl Into<ExternalDrawId>,
) -> (TerminalWidgetBridge, RemoteTerminalHandle) {
    TerminalWidgetBridge::new_remote(
        draw_id,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    )
}

fn context(logical: Rect, physical: (u32, u32), scale: f32) -> ExternalDrawContext {
    ExternalDrawContext::new(logical, Viewport::new(physical.0, physical.1, scale))
}

fn metrics() -> TextMetrics {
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
fn unmount_keeps_session_but_retirement_revokes_retained_callbacks() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        999u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| captured.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    let mut term = Terminal::new_headless(4, 20);
    term.put_str("retained");
    let update = term.read_update(std::time::Instant::now());
    handle.apply_projection(1, update.projection().clone(), true);
    (bridge.on_unmount)();
    assert_eq!(
        events.lock().unwrap().as_slice(),
        [TerminalEvent::Focus(TerminalFocusEvent::Lost)]
    );
    assert!((bridge.schedule)(bridge.draw_id(), std::time::Instant::now()).redraw_now);
    let old_callback = bridge.schedule.clone();
    bridge.retire();
    assert_eq!(
        old_callback(bridge.draw_id(), std::time::Instant::now()),
        ExternalScheduleDemand::empty()
    );
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(100.0, 100.0)),
        (100, 100),
        1.0,
    );
    assert!((bridge.ime)(bridge.draw_id(), &ctx).is_none());
}

#[test]
fn evaluate_hover_handles_osc8_ctrl_url_plain_hover_and_vt_mouse_reporting() {
    let mut terminal = Terminal::new_headless(2, 30);
    terminal.put_str("https://example.test");
    let snap = terminal.screen().terminal_snapshot();
    let viewport = RenderViewport::with_padding(10.0, 20.0, 0.0);

    // Plain hover over bare URL produces no cursor or underline.
    assert_eq!(
        evaluate_hover(&snap, 0, viewport, 1.0, (15.0, 5.0), false),
        (None, Vec::new())
    );
    // Ctrl+hover over bare URL produces pointer cursor and underline span.
    let (cursor, spans) = evaluate_hover(&snap, 0, viewport, 1.0, (15.0, 5.0), true);
    assert_eq!(cursor, Some(CursorShape::Pointer));
    assert_eq!(
        spans,
        vec![DirtyRange {
            row: 0,
            start_col: 0,
            end_col: 20,
        }]
    );

    // OSC 8 hyperlink shows pointer cursor even without Ctrl, without duplicate hover underline.
    let mut osc8_term = Terminal::new_headless(2, 30);
    osc8_term.put_str("\x1b]8;;https://override.test\x07https://example.test\x1b]8;;\x07");
    let osc8_snap = osc8_term.screen().terminal_snapshot();
    assert_eq!(
        evaluate_hover(&osc8_snap, 0, viewport, 1.0, (15.0, 5.0), false),
        (Some(CursorShape::Pointer), Vec::new())
    );
    assert_eq!(
        evaluate_hover(&osc8_snap, 0, viewport, 1.0, (15.0, 5.0), true),
        (Some(CursorShape::Pointer), Vec::new())
    );

    // VT mouse reporting suppresses hover feedback.
    let mut vt_term = Terminal::new_headless(2, 30);
    vt_term.put_str("\x1b[?1000hhttps://example.test");
    let vt_snap = vt_term.screen().terminal_snapshot();
    assert_eq!(
        evaluate_hover(&vt_snap, 0, viewport, 1.0, (15.0, 5.0), true),
        (None, Vec::new())
    );
}

#[test]
fn should_map_1x_scale_physical_allocation_to_render_target() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::new(10.0, 5.0), Size::new(200.0, 100.0)),
        (800, 600),
        1.0,
    );

    // Act
    let target = render_target_from_context(&ctx);

    // Assert
    assert_eq!(target.allocation_origin, (10.0, 5.0));
    assert_eq!(target.allocation_size, (200, 100));
    assert_eq!(target.surface_size, (800, 600));
}

#[test]
fn should_map_2x_scale_physical_allocation_to_render_target() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::new(10.0, 5.0), Size::new(200.0, 100.0)),
        (1600, 1200),
        2.0,
    );

    // Act
    let target = render_target_from_context(&ctx);

    // Assert: logical 200×100 at 2× → physical 400×200
    assert_eq!(target.allocation_origin, (20.0, 10.0));
    assert_eq!(target.allocation_size, (400, 200));
    assert_eq!(target.surface_size, (1600, 1200));
}

#[test]
fn should_preserve_zero_size_physical_allocation() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::new(0.0, 0.0), Size::new(0.0, 0.0)),
        (800, 600),
        1.0,
    );

    // Act
    let target = render_target_from_context(&ctx);

    // Assert
    assert_eq!(target.allocation_origin, (0.0, 0.0));
    assert_eq!(target.allocation_size, (0, 0));
    assert_eq!(target.surface_size, (800, 600));
}

#[test]
fn should_round_fractional_logical_allocation_when_mapping_to_render_target() {
    // Arrange: floor origin, ceil far edge (via ExternalDrawContext::physical_allocation)
    let ctx = context(
        Rect::from_min_size(Point::new(0.4, 0.6), Size::new(100.2, 50.4)),
        (800, 600),
        1.0,
    );

    // Act
    let target = render_target_from_context(&ctx);

    // Assert: floor(0.4)=0, ceil(100.6)=101; floor(0.6)=0, ceil(51.0)=51
    assert_eq!(target.allocation_origin, (0.0, 0.0));
    assert_eq!(target.allocation_size, (101, 51));
    assert_eq!(target.surface_size, (800, 600));
}

#[test]
fn should_round_fractional_logical_allocation_at_2x_scale() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::new(0.4, 0.6), Size::new(100.2, 50.4)),
        (1600, 1200),
        2.0,
    );

    // Act
    let target = render_target_from_context(&ctx);

    // Assert: floor(0.8)=0, ceil(201.2)=202; floor(1.2)=1, ceil(102.0)=102
    assert_eq!(target.allocation_origin, (0.0, 1.0));
    assert_eq!(target.allocation_size, (202, 101));
    assert_eq!(target.surface_size, (1600, 1200));
}

#[test]
fn terminal_size_uses_external_rounding_and_shared_grid_rules() {
    let metrics = metrics();
    let rect = Rect::from_min_size(Point::new(0.4, 0.6), Size::new(100.2, 50.4));
    let size = terminal_size_from_allocation(rect, 1.5, (1200, 900), &metrics).unwrap();
    let physical_width = 151.0_f32;
    let physical_height = 77.0_f32;
    let padding = 2.0 * harbor_config::TEXT_PADDING * 1.5;
    assert_eq!(
        size.cols,
        ((physical_width - padding) / 10.0).floor() as usize
    );
    assert_eq!(
        size.rows,
        ((physical_height - padding) / 20.0).floor() as usize
    );
}

#[test]
fn terminal_size_uses_only_surface_visible_allocation() {
    let metrics = metrics();
    let clipped = Rect::from_min_size(Point::new(80.0, 40.0), Size::new(120.0, 120.0));
    let context = context(clipped, (140, 120), 1.0);
    let target = render_target_from_context(&context);
    assert_eq!(target.allocation_origin, (80.0, 40.0));
    assert_eq!(target.allocation_size, (60, 80));
    assert_eq!(
        terminal_size_from_allocation(clipped, 1.0, (140, 120), &metrics),
        Some(TerminalSize { rows: 2, cols: 2 })
    );

    let outside = Rect::from_min_size(Point::new(150.0, 40.0), Size::new(120.0, 120.0));
    assert_eq!(
        terminal_size_from_allocation(outside, 1.0, (140, 120), &metrics),
        None
    );
}

#[test]
fn terminal_size_matches_supported_two_column_minimum() {
    let metrics = metrics();
    let tiny = Rect::from_min_size(Point::ZERO, Size::new(35.0, 35.0));
    let size = terminal_size_from_allocation(tiny, 1.0, (140, 120), &metrics);
    assert_eq!(size, Some(TerminalSize { rows: 1, cols: 2 }));
    let mut terminal = Terminal::new_headless(4, 20);
    assert!(terminal.resize_if_changed(size.unwrap()));
    assert_eq!((terminal.screen().rows(), terminal.screen().cols()), (1, 2));
}

#[test]
fn terminal_size_rejects_non_drawable_and_invalid_geometry() {
    let metrics = metrics();
    let valid = Rect::from_min_size(Point::ZERO, Size::new(100.0, 50.0));
    assert_eq!(
        terminal_size_from_allocation(valid, 1.0, (0, 600), &metrics),
        None
    );
    assert_eq!(
        terminal_size_from_allocation(
            Rect::from_min_size(Point::ZERO, Size::ZERO),
            1.0,
            (800, 600),
            &metrics,
        ),
        None
    );
    assert_eq!(
        terminal_size_from_allocation(valid, f32::NAN, (800, 600), &metrics),
        None
    );
}

#[test]
fn should_use_caller_provided_draw_id() {
    let (bridge, _handle) = test_remote_bridge(41u64);
    assert_eq!(bridge.draw_id(), 41);
}

#[test]
fn should_reuse_cached_handler_arc_when_building_multiple_widgets() {
    let (bridge, _handle) = test_remote_bridge(42u64);
    let cached = Arc::clone(&bridge.handler);
    assert_eq!(Arc::strong_count(&cached), 2);

    let widget_a = terminal_widget(bridge.clone());
    let count_after_first = Arc::strong_count(&cached);

    let widget_b = terminal_widget(bridge.clone());
    let count_after_second = Arc::strong_count(&cached);

    assert!(Arc::ptr_eq(&cached, &bridge.handler));
    assert!(count_after_first > 2);
    assert!(count_after_second > count_after_first);

    drop(widget_a);
    drop(widget_b);
    assert_eq!(Arc::strong_count(&cached), 2);
}

#[test]
fn should_skip_draw_when_external_draw_id_mismatches() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(100.0, 100.0)),
        (800, 600),
        1.0,
    );
    let called = Cell::new(false);

    // Act
    dispatch_matched_draw(41, 42, &ctx, |_| {
        called.set(true);
    });

    // Assert
    assert!(!called.get());
}

#[test]
fn should_draw_when_external_draw_id_matches() {
    // Arrange
    let ctx = context(
        Rect::from_min_size(Point::new(10.0, 5.0), Size::new(200.0, 100.0)),
        (800, 600),
        1.0,
    );
    let drawn = Cell::new(None);

    // Act
    dispatch_matched_draw(41, 41, &ctx, |target| {
        drawn.set(Some(target));
    });
    // Assert
    let target = drawn.get().expect("draw invoked");
    assert_eq!(target.allocation_origin, (10.0, 5.0));
    assert_eq!(target.allocation_size, (200, 100));
    assert_eq!(target.surface_size, (800, 600));
}

#[test]
fn should_map_keyboard_key_down_with_modifiers() {
    // Arrange
    let event = UiEvent::Keyboard(KeyboardEvent::key_down(
        WidgetKey::Enter,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    ));

    // Act
    let mapped = terminal_event_from_ui_event(event);

    // Assert
    assert_eq!(
        mapped,
        Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
            TerminalKey::Enter,
            TerminalModifiers {
                ctrl: true,
                ..TerminalModifiers::default()
            },
        )))
    );
}

#[test]
fn should_map_ime_and_focus_and_wheel() {
    // Arrange / Act / Assert
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Keyboard(KeyboardEvent::Ime("你好".into()))),
        Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(
            "你好".into()
        )))
    );
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::ImePreedit(ImePreedit::new("ni", Some((2, 2))),)),
        Some(TerminalEvent::Preedit(Preedit::new("ni", Some((2, 2)))))
    );
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Focus(FocusEvent::Gained)),
        Some(TerminalEvent::Focus(TerminalFocusEvent::Gained))
    );

    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Focus(FocusEvent::GainedVisible)),
        Some(TerminalEvent::Focus(TerminalFocusEvent::Gained))
    );
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Pointer(PointerEvent::new(
            Point::new(1.0, 2.0),
            PointerPhase::WheelLine { dx: 0.0, dy: -1.0 },
            PointerButton::Left,
            3,
        ))),
        Some(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (1.0, 2.0),
            TerminalPointerPhase::WheelLine { dx: 0.0, dy: -1.0 },
            TerminalPointerButton::Left,
            3,
        )))
    );
}

#[test]
fn should_preserve_both_wheel_axes_and_units_at_terminal_bridge() {
    for (ui_phase, terminal_phase) in [
        (
            PointerPhase::WheelLine { dx: 1.5, dy: -2.0 },
            TerminalPointerPhase::WheelLine { dx: 1.5, dy: -2.0 },
        ),
        (
            PointerPhase::WheelPixel { dx: -0.25, dy: 3.5 },
            TerminalPointerPhase::WheelPixel { dx: -0.25, dy: 3.5 },
        ),
    ] {
        assert_eq!(
            terminal_event_from_ui_event(UiEvent::Pointer(PointerEvent::new(
                Point::new(1.0, 2.0),
                ui_phase,
                PointerButton::Left,
                3
            ))),
            Some(TerminalEvent::Pointer(TerminalPointerEvent::new(
                (1.0, 2.0),
                terminal_phase,
                TerminalPointerButton::Left,
                3
            )))
        );
    }
}

#[test]
fn should_suppress_non_wheel_when_gate_active() {
    let key = UiEvent::Keyboard(KeyboardEvent::key_down(
        WidgetKey::Enter,
        Modifiers::default(),
    ));
    let wheel = UiEvent::Pointer(PointerEvent::new(
        Point::ZERO,
        PointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
        PointerButton::Left,
        0,
    ));
    let move_event = UiEvent::Pointer(PointerEvent::new(
        Point::ZERO,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    ));

    assert!(!gate_suppresses_event(false, &key));
    assert!(gate_suppresses_event(true, &key));
    assert!(!gate_suppresses_event(true, &wheel));
    assert!(gate_suppresses_event(true, &move_event));
}

#[test]
fn should_map_key_up_and_focus_lost() {
    // Arrange / Act / Assert
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Keyboard(KeyboardEvent::key_up(
            WidgetKey::Escape,
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
        ))),
        Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
            TerminalKey::Escape,
            TerminalModifiers {
                alt: true,
                ..TerminalModifiers::default()
            },
        )))
    );
    assert_eq!(
        terminal_event_from_ui_event(UiEvent::Focus(FocusEvent::Lost)),
        Some(TerminalEvent::Focus(TerminalFocusEvent::Lost))
    );
}

#[test]
fn remote_bridge_consumes_projections_and_forwards_events_without_local_pty() {
    use harbor_terminal::input::{TerminalKey, TerminalKeyboardEvent, TerminalModifiers};

    let mut source_term = Terminal::new_headless(4, 12);
    source_term.put_str("remote");
    let now = std::time::Instant::now();
    let update = source_term.read_update(now);

    let forwarded = Arc::new(Mutex::new(Vec::new()));
    let forwarded_cb = Arc::clone(&forwarded);
    let acks = Arc::new(Mutex::new(Vec::new()));
    let acks_cb = Arc::clone(&acks);

    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        42u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| forwarded_cb.lock().unwrap().push(ev)),
        Arc::new(move |id| acks_cb.lock().unwrap().push(id)),
        Arc::new(|| {}),
    );

    assert!(handle.latest_snapshot().is_none());
    handle.apply_projection(7, update.projection().clone(), true);
    let snap = handle.latest_snapshot().expect("snapshot stored");
    assert_eq!(snap.cell_char(0, 0), 'r');
    assert_eq!(snap.cell_char(0, 5), 'e');

    let demand = (bridge.schedule)(42.into(), now);
    assert!(demand.redraw_now);

    let key = UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('k'),
        Modifiers::default(),
    ));
    let mut ctx = EventCtx::new();
    assert_eq!((bridge.on_input)(&key, &mut ctx), EventHandled::Handled);
    let events = forwarded.lock().unwrap();
    assert_eq!(
        events.as_slice(),
        &[TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
            TerminalKey::Character('k'),
            TerminalModifiers::default(),
        ))]
    );
}

#[test]
fn remote_bridge_blinks_cursor_locally_when_focused_and_stops_when_unfocused() {
    use harbor_config::BLINK_INTERVAL_MS;
    use std::time::Duration;

    let mut source_term = Terminal::new_headless(4, 12);
    source_term.put_str("remote");
    let t0 = std::time::Instant::now();
    let update = source_term.read_update(t0);

    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        42u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    handle.apply_projection(7, update.projection().clone(), true);
    handle.mark_presented_for_test(7, t0);

    // Unfocused pane stays steady-visible with no blink deadline.
    let unfocused = (bridge.schedule)(42.into(), t0);
    assert!(!unfocused.redraw_now);
    assert_eq!(unfocused.deadline, None);
    assert!(handle.blink_visible_at(t0 + Duration::from_millis(BLINK_INTERVAL_MS)));

    // Focus gained starts a local blink cycle and requests an immediate redraw.
    let mut ctx = EventCtx::new();
    assert_eq!(
        (bridge.on_input)(&UiEvent::Focus(FocusEvent::Gained), &mut ctx),
        EventHandled::Handled
    );
    let after_focus = std::time::Instant::now();
    let focused = (bridge.schedule)(42.into(), after_focus);
    assert!(focused.redraw_now);
    let d1 = focused
        .deadline
        .expect("focused blinking cursor schedules next deadline");
    assert!(d1 > after_focus);
    assert!(handle.blink_visible_at(after_focus));

    // After the visible frame presents, schedule waits quietly until d1.
    handle.mark_presented_for_test(7, after_focus);
    let settled = (bridge.schedule)(42.into(), after_focus);
    assert!(!settled.redraw_now);
    assert_eq!(settled.deadline, Some(d1));

    // Crossing d1 flips phase to hidden and demands a redraw, advancing to d2.
    assert!(!handle.blink_visible_at(d1));
    let hidden_turn = (bridge.schedule)(42.into(), d1);
    assert!(hidden_turn.redraw_now);
    let d2 = hidden_turn.deadline.expect("next phase deadline");
    assert!(d2 > d1);

    // After hidden frame presents, crossing d2 flips phase back to visible.
    handle.mark_presented_for_test(7, d1);
    assert!(handle.blink_visible_at(d2));
    let visible_turn = (bridge.schedule)(42.into(), d2);
    assert!(visible_turn.redraw_now);

    // Typing resets the blink cycle back to visible with an immediate redraw.
    handle.mark_presented_for_test(7, d1);
    assert_eq!(
        (bridge.on_input)(
            &UiEvent::Keyboard(KeyboardEvent::key_down(
                Key::Character('a'),
                Modifiers::default(),
            )),
            &mut ctx,
        ),
        EventHandled::Handled
    );
    let after_key = std::time::Instant::now();
    assert!(handle.blink_visible_at(after_key));
    assert!((bridge.schedule)(42.into(), after_key).redraw_now);

    // Focus lost cancels the blink deadline and returns to steady visible.
    assert_eq!(
        (bridge.on_input)(&UiEvent::Focus(FocusEvent::Lost), &mut ctx),
        EventHandled::Handled
    );
    let after_blur = std::time::Instant::now();
    let blurred = (bridge.schedule)(42.into(), after_blur);
    assert!(blurred.redraw_now);
    assert_eq!(blurred.deadline, None);
    assert!(handle.blink_visible_at(after_blur + Duration::from_millis(BLINK_INTERVAL_MS)));
}

#[test]
fn remote_bridge_omits_blink_deadline_when_cursor_is_steady_or_hidden() {
    let mut steady_term = Terminal::new_headless(4, 12);
    steady_term.put_bytes(b"\x1b[2 q");
    let now = std::time::Instant::now();
    let steady_update = steady_term.read_update(now);

    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        43u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    handle.apply_projection(1, steady_update.projection().clone(), true);
    handle.mark_presented_for_test(1, now);
    let mut ctx = EventCtx::new();
    let _ = (bridge.on_input)(&UiEvent::Focus(FocusEvent::Gained), &mut ctx);
    let focused_demand = (bridge.schedule)(43.into(), now);
    assert!(focused_demand.redraw_now);
    assert_eq!(focused_demand.deadline, None);
    handle.mark_presented_for_test(1, now);
    assert!(!(bridge.schedule)(43.into(), now).redraw_now);
    let _ = (bridge.on_input)(&UiEvent::Focus(FocusEvent::Lost), &mut ctx);
    let lost_demand = (bridge.schedule)(43.into(), now);
    assert!(lost_demand.redraw_now);
    assert_eq!(lost_demand.deadline, None);

    let mut hidden_term = Terminal::new_headless(4, 12);
    hidden_term.put_bytes(b"\x1b[?25l");
    let hidden_update = hidden_term.read_update(now);
    handle.apply_projection(2, hidden_update.projection().clone(), true);
    assert_eq!((bridge.schedule)(43.into(), now).deadline, None);
}

#[test]
fn should_bridge_rich_keyboard_metadata_and_standalone_modifiers_to_terminal() {
    use harbor_terminal::input::{TerminalKeyLocation, TerminalKeyMetadata};

    let down = UiEvent::Keyboard(KeyboardEvent::KeyDown {
        key: WidgetKey::Character('!'),
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        metadata: KeyMetadata {
            repeat: true,
            location: KeyLocation::Numpad,
            unshifted_key: Some('1'),
            shifted_key: Some('!'),
            base_layout_key: Some('1'),
            text: Some("!".to_owned()),
            caps_lock: true,
            num_lock: true,
        },
    });
    assert_eq!(
        terminal_event_from_ui_event(down),
        Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('!'),
            modifiers: TerminalModifiers {
                shift: true,
                caps_lock: true,
                num_lock: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                repeat: true,
                location: TerminalKeyLocation::Numpad,
                unshifted_key: Some('1'),
                shifted_key: Some('!'),
                base_layout_key: Some('1'),
                text: Some("!".to_owned()),
            },
        }))
    );

    let mod_up = UiEvent::Keyboard(KeyboardEvent::KeyUp {
        key: WidgetKey::ShiftRight,
        modifiers: Modifiers::default(),
        metadata: KeyMetadata {
            location: KeyLocation::Right,
            caps_lock: false,
            num_lock: true,
            ..KeyMetadata::default()
        },
    });
    assert_eq!(
        terminal_event_from_ui_event(mod_up),
        Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
            key: TerminalKey::ShiftRight,
            modifiers: TerminalModifiers {
                num_lock: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                location: TerminalKeyLocation::Right,
                ..TerminalKeyMetadata::default()
            },
        }))
    );
}

#[test]
fn should_give_app_shortcuts_precedence_and_isolate_modal_gate_under_kitty_mode() {
    use harbor_widget::prelude::{
        ActionHandler, ActionOutcome, Button, FocusHandle, FocusScope, KeyChord, Portal,
        ShortcutMap, Stack, view,
    };

    let events = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
    let captured = Arc::clone(&events);
    let (bridge, _handle) = TerminalWidgetBridge::new_remote(
        7u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| captured.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );

    let shortcut_fired = Arc::new(AtomicBool::new(false));
    let fired_ref = Arc::clone(&shortcut_fired);
    let chord = KeyChord::new(
        WidgetKey::Character('t'),
        Modifiers {
            shift: true,
            ctrl: true,
            ..Modifiers::default()
        },
    );
    let actions = ActionHandler::new(move |_: ()| {
        fired_ref.store(true, Ordering::SeqCst);
        ActionOutcome::Consumed
    });
    let shortcuts = ShortcutMap::new().bind(chord, ());
    let mut rt = harbor_widget::runtime::Runtime::new();
    rt.set_root(view! {
        FocusScope::new() => {
            actions => {
                shortcuts => {
                    terminal_widget(bridge.clone());
                }
            }
        }
    });
    rt.update(std::time::Instant::now());
    assert!(rt.focus_first_focusable());
    let _ = rt.drain_external_input();
    events.lock().unwrap().clear();

    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        WidgetKey::Character('t'),
        Modifiers {
            shift: true,
            ctrl: true,
            ..Modifiers::default()
        },
    )));
    assert!(shortcut_fired.load(Ordering::SeqCst));
    assert!(
        events.lock().unwrap().is_empty(),
        "ADR 0040 shortcut must not leak into terminal event stream"
    );

    // Unbound Ctrl+a forwards to the remote terminal event sink.
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        WidgetKey::Character('a'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    )));
    assert_eq!(events.lock().unwrap().len(), 1);
    events.lock().unwrap().clear();

    // Open modal confirmation focus scope isolates terminal from KeyDown/KeyUp/Ime.
    let modal_focus = FocusHandle::new();
    let modal_actions = ActionHandler::new(|_: ()| ActionOutcome::Consumed);
    rt.set_root(view! {
        Stack::new() => {
            terminal_widget(bridge);
            Portal::new() => {
                FocusScope::new().modal(true) => {
                    modal_actions => {
                        Button::new().focus_handle(modal_focus);
                    }
                }
            }
        }
    });
    rt.update(std::time::Instant::now());
    let _ = rt.request_focus(&modal_focus);
    let _ = rt.drain_external_input();
    events.lock().unwrap().clear();

    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        WidgetKey::Character('y'),
        Modifiers::default(),
    )));
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        WidgetKey::Character('y'),
        Modifiers::default(),
    )));
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("你".into())));
    assert!(
        events.lock().unwrap().is_empty(),
        "ADR 0111 modal overlay must isolate terminal from key and IME events"
    );
}

#[test]
fn remote_terminal_handle_caches_evicts_and_clears_images_on_retire() {
    use harbor_terminal::graphics::{ImagePlacementDescriptor, PlacementZBand};

    let (bridge, remote) = TerminalWidgetBridge::new_remote(
        ExternalDrawId::new(1),
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );

    // Reject mismatched byte length / invalid dimensions.
    assert!(!remote.upsert_image(1, 1, 2, 2, vec![0; 4]));
    assert!(!remote.upsert_image(1, 1, 4097, 1, vec![0; 4097 * 4]));

    // Insert valid image and verify stale revision is ignored while newer overwrites.
    assert!(remote.upsert_image(5, 2, 1, 1, vec![10, 20, 30, 40]));
    assert!(!remote.upsert_image(5, 1, 1, 1, vec![99, 99, 99, 99]));
    let cached = remote.image_data(5, 2).expect("cached rev 2");
    assert_eq!(cached.rgba, vec![10, 20, 30, 40]);

    // Missing image request deduplication.
    let desc = ImagePlacementDescriptor {
        image_id: 7,
        image_revision: 3,
        placement_id: 1,
        placement_order: 1,
        z_index: 0,
        z_band: PlacementZBand::AboveText,
        row: 0,
        col: 0,
        cols: 2,
        rows: 2,
        cell_x_offset: 0,
        cell_y_offset: 0,
        src_x: 0,
        src_y: 0,
        src_width: 1,
        src_height: 1,
        image_width: 1,
        image_height: 1,
        clip_row_start: 0,
        clip_row_end: 2,
        clip_col_start: 0,
        clip_col_end: 2,
    };
    assert_eq!(
        remote.take_missing_image_requests(std::slice::from_ref(&desc)),
        vec![(7, 3)]
    );
    assert!(remote.take_missing_image_requests(&[desc]).is_empty());

    // Eviction removes targeted image IDs.
    assert!(remote.evict_images(&[5]));
    assert!(remote.image_data(5, 2).is_none());

    // Re-insert and verify bridge.retire() clears all remote image cache entries.
    assert!(remote.upsert_image(8, 1, 1, 1, vec![1, 2, 3, 4]));
    bridge.retire();
    assert!(remote.image_data(8, 1).is_none());
}

#[test]
fn ime_anchor_position_tracks_cursor_without_preedit_and_clamps() {
    use harbor_terminal::render::ime_anchor_position;
    let metrics = metrics();
    let target = RenderTarget::new((12.0, 8.0), (100, 60), (800, 600));
    let viewport = RenderViewport::from_target(target, &metrics);
    let pad = harbor_config::TEXT_PADDING;

    assert_eq!(
        ime_anchor_position(None, (0, 0), 3, 10, &viewport),
        (12.0 + pad, 8.0 + pad)
    );
    assert_eq!(
        ime_anchor_position(None, (3, 1), 3, 10, &viewport),
        (12.0 + pad + 3.0 * 10.0, 8.0 + pad + 20.0)
    );
    assert_eq!(
        ime_anchor_position(Some(&Preedit::default()), (2, 1), 3, 10, &viewport),
        (12.0 + pad + 2.0 * 10.0, 8.0 + pad + 20.0)
    );
    assert_eq!(
        ime_anchor_position(
            Some(&Preedit::new("ab", Some((2, 2)))),
            (2, 1),
            3,
            10,
            &viewport,
        ),
        (12.0 + pad + 4.0 * 10.0, 8.0 + pad + 20.0)
    );
    assert_eq!(
        ime_anchor_position(None, (99, 99), 3, 10, &viewport),
        (112.0, (8.0 + pad + 2.0 * 20.0).min(68.0))
    );

    // At 2.0x DPI, both padding and metrics scale cleanly into physical pixels.
    let mut metrics_2x = metrics;
    metrics_2x.cell_width *= 2.0;
    metrics_2x.line_height *= 2.0;
    let target_2x = RenderTarget::new_with_scale((24.0, 16.0), (200, 120), (1600, 1200), 2.0);
    let viewport_2x = RenderViewport::from_target(target_2x, &metrics_2x);
    let pad_2x = harbor_config::TEXT_PADDING * 2.0;
    assert_eq!(
        ime_anchor_position(None, (3, 1), 3, 10, &viewport_2x),
        (24.0 + pad_2x + 3.0 * 20.0, 16.0 + pad_2x + 40.0)
    );
}

#[test]
fn preview_lines_extracts_last_non_empty_rows_and_truncates_with_ellipsis() {
    let (bridge, handle) = test_remote_bridge(42u64);
    assert!(bridge.preview_lines(4, 28).is_empty());

    let mut term = Terminal::new_headless(8, 40);
    term.put_str("line one\r\n");
    term.put_str("\r\n");
    term.put_str("line two\r\n");
    term.put_str("line three\r\n");
    term.put_str("line four\r\n");
    term.put_str("abcdefghijklmnopqrstuvwxyz123456");
    let update = term.read_update(std::time::Instant::now());
    handle.apply_projection(1, update.projection().clone(), true);

    assert_eq!(
        bridge.preview_lines(4, 10),
        vec!["line two", "line three", "line four", "abcdefghi…",]
    );
    assert_eq!(bridge.preview_lines(0, 10), Vec::<String>::new());
    assert_eq!(bridge.preview_lines(2, 0), Vec::<String>::new());
    assert_eq!(bridge.preview_lines(1, 1), vec!["a"]);

    bridge.retire();
    assert!(bridge.preview_lines(4, 28).is_empty());
}

#[test]
fn evaluate_hover_suppresses_links_under_sticky_prompt_header() {
    let mut term = Terminal::new_headless(6, 40);
    term.put_str("\x1b]8;;https://osc8.example\x07osc8\x1b]8;;\x07\r\n");
    term.put_str("https://implicit.example\r\n");
    term.put_str("https://visible.example");
    let snap = term.snapshot();
    let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 140), (400, 140));
    let row0_pos = (viewport.padding + 15.0, viewport.padding + 10.0);
    let row1_pos = (viewport.padding + 15.0, viewport.padding + 30.0);
    let row2_pos = (viewport.padding + 15.0, viewport.padding + 50.0);

    // Without sticky header, row 0 OSC 8 and row 1 Ctrl+hover implicit URL activate.
    assert_eq!(
        evaluate_hover(&snap, 0, viewport, 1.0, row0_pos, false).0,
        Some(CursorShape::Pointer)
    );
    assert_eq!(
        evaluate_hover(&snap, 0, viewport, 1.0, row1_pos, true).0,
        Some(CursorShape::Pointer)
    );

    // With 2 sticky header rows, covered rows 0 and 1 are suppressed; row 2 remains active.
    assert_eq!(
        evaluate_hover(&snap, 2, viewport, 1.0, row0_pos, false),
        (None, Vec::new())
    );
    assert_eq!(
        evaluate_hover(&snap, 2, viewport, 1.0, row1_pos, true),
        (None, Vec::new())
    );
    let (cursor, spans) = evaluate_hover(&snap, 2, viewport, 1.0, row2_pos, true);
    assert_eq!(cursor, Some(harbor_widget::effects::CursorShape::Pointer));
    assert!(!spans.is_empty());
    assert!(spans.iter().all(|s| s.row >= 2));
}

#[test]
fn remote_bridge_filters_idle_hover_and_dedups_same_cell_pointer_moves() {
    let mut term = Terminal::new_headless(6, 40);
    term.put_str("https://example.test hello world");
    let now = std::time::Instant::now();
    let update = term.read_update(now);

    let forwarded = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
    let forwarded_cb = Arc::clone(&forwarded);
    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        77u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| forwarded_cb.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 120), (400, 120));
    handle.apply_projection(1, update.projection().clone(), true);
    handle.state.lock().unwrap().last_viewport = Some((viewport, 1.0));
    let mut ctx = EventCtx::new();

    let cell_0_0_a = Point::new(viewport.padding + 1.0, viewport.padding + 1.0);
    let cell_0_0_b = Point::new(viewport.padding + 8.0, viewport.padding + 12.0);
    let cell_0_2 = Point::new(viewport.padding + 25.0, viewport.padding + 5.0);

    // 1. Idle hover (MouseTrackingMode::Disabled, not dragging) suppresses remote PointerMove
    //    while keeping local Ctrl+hover underline and cursor feedback intact.
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(
            PointerEvent::new(cell_0_0_a, PointerPhase::Move, PointerButton::Left, 1)
                .with_modifiers(ctrl),
        ),
        &mut ctx,
    );
    assert!(forwarded.lock().unwrap().is_empty());
    assert_eq!((bridge.cursor)(), Some(CursorShape::Pointer));

    // 2. Selection drag (Down -> Move same cell -> Move same cell -> Move new cell -> Up)
    //    deduplicates same-cell moves and resets on release.
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_b,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_2,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(
            PointerEvent::new(cell_0_2, PointerPhase::Move, PointerButton::Left, 1)
                .with_modifiers(ctrl),
        ),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_2,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let seq = forwarded.lock().unwrap().clone();
    // Expect: Down, Move(cell_0_0_a), Move(cell_0_2), Move(cell_0_2 + ctrl), Up (5 events, cell_0_0_b skipped).
    assert_eq!(seq.len(), 5, "expected 5 events, got {seq:?}");
    assert!(matches!(
        seq[1],
        TerminalEvent::Pointer(p) if p.phase == TerminalPointerPhase::Move && p.position == (cell_0_0_a.x, cell_0_0_a.y)
    ));
    assert!(matches!(
        seq[2],
        TerminalEvent::Pointer(p) if p.phase == TerminalPointerPhase::Move && p.position == (cell_0_2.x, cell_0_2.y) && !p.modifiers.ctrl
    ));
    assert!(matches!(
        seq[3],
        TerminalEvent::Pointer(p) if p.phase == TerminalPointerPhase::Move && p.position == (cell_0_2.x, cell_0_2.y) && p.modifiers.ctrl
    ));
    forwarded.lock().unwrap().clear();

    // 3. Out-of-viewport drag move is forwarded (auto-scroll support).
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let outside = Point::new(viewport.padding + 10.0, 999.0);
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            outside,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            outside,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            outside,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert_eq!(forwarded.lock().unwrap().len(), 4);
    forwarded.lock().unwrap().clear();

    // 4. Button (?1000) suppresses Move; ButtonMotion (?1002) suppresses non-dragging Move;
    //    AnyMotion (?1003) deduplicates same-cell; SgrPixel (?1016) never deduplicates same-cell.
    let mut vt_button = Terminal::new_headless(6, 40);
    vt_button.put_str("\x1b[?1000h");
    handle.apply_projection(2, vt_button.read_update(now).projection().clone(), true);
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_2,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_2,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert_eq!(forwarded.lock().unwrap().len(), 2); // Down + Up only
    forwarded.lock().unwrap().clear();

    let mut vt_button_motion = Terminal::new_headless(6, 40);
    vt_button_motion.put_str("\x1b[?1002h");
    handle.apply_projection(
        3,
        vt_button_motion.read_update(now).projection().clone(),
        true,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert!(forwarded.lock().unwrap().is_empty());

    let mut vt_any_motion = Terminal::new_headless(6, 40);
    vt_any_motion.put_str("\x1b[?1003h");
    handle.apply_projection(4, vt_any_motion.read_update(now).projection().clone(), true);
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_b,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert_eq!(forwarded.lock().unwrap().len(), 1);
    forwarded.lock().unwrap().clear();

    let mut vt_sgr_pixel = Terminal::new_headless(6, 40);
    vt_sgr_pixel.put_str("\x1b[?1003;1016h");
    handle.apply_projection(5, vt_sgr_pixel.read_update(now).projection().clone(), true);
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_a,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            cell_0_0_b,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert_eq!(forwarded.lock().unwrap().len(), 2);
}

#[test]
fn remote_bridge_exempts_scrollbar_thumb_drag_from_same_cell_dedup() {
    let mut term = Terminal::new_headless(4, 20);
    for i in 0..20 {
        term.put_str(&format!("line {i}\r\n"));
    }
    let now = std::time::Instant::now();
    let update = term.read_update(now);

    let forwarded = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
    let forwarded_cb = Arc::clone(&forwarded);
    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        78u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| forwarded_cb.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    let viewport = RenderViewport::with_surface(10.0, 20.0, (220, 100), (220, 100));
    let proj = update.projection().clone();
    let thumb_x = viewport.allocation_origin.0 + viewport.allocation_size.0 as f32
        - harbor_config::SCROLLBAR_MARGIN
        - harbor_config::SCROLLBAR_WIDTH * 0.5;
    let thumb_y_bottom =
        viewport.allocation_origin.1 + viewport.allocation_size.1 as f32 - viewport.padding - 4.0;
    assert!(is_scrollbar_thumb_hit(
        &proj.snapshot,
        &viewport,
        1.0,
        (thumb_x, thumb_y_bottom),
    ));
    handle.apply_projection(1, proj, true);
    handle.state.lock().unwrap().last_viewport = Some((viewport, 1.0));
    let mut ctx = EventCtx::new();

    let thumb_mid_a = Point::new(thumb_x, thumb_y_bottom);
    let thumb_mid_b = Point::new(thumb_x, thumb_y_bottom - 2.0);

    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            thumb_mid_a,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            thumb_mid_a,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            thumb_mid_b,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    let _ = (bridge.on_input)(
        &UiEvent::Pointer(PointerEvent::new(
            thumb_mid_b,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )),
        &mut ctx,
    );
    assert_eq!(forwarded.lock().unwrap().len(), 4);
}

#[test]
fn remote_bridge_preserves_selection_drag_across_pointer_leave_and_reenter() {
    use harbor_terminal::input::TerminalFocusEvent;
    use harbor_widget::ext::PointerBoundaryEvent;

    let mut term = Terminal::new_headless(6, 40);
    term.put_str("https://example.test hello world");
    let now = std::time::Instant::now();
    let update = term.read_update(now);

    let forwarded = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
    let forwarded_cb = Arc::clone(&forwarded);
    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        79u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| forwarded_cb.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 120), (400, 120));
    handle.apply_projection(1, update.projection().clone(), true);
    handle.state.lock().unwrap().last_viewport = Some((viewport, 1.0));

    let mut rt = harbor_widget::runtime::Runtime::new();
    rt.set_viewport(Viewport::new(400, 120, 1.0));
    rt.set_root(terminal_widget(bridge.clone()));
    rt.update(now);
    let _ = rt.drain_external_input();
    forwarded.lock().unwrap().clear();

    let cell_0_0 = Point::new(viewport.padding + 1.0, viewport.padding + 1.0);
    let cell_0_2 = Point::new(viewport.padding + 25.0, viewport.padding + 5.0);
    let outside = Point::new(-40.0, 999.0);
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };

    // 1. Start selection drag, leave terminal area, move outside, and re-enter over a URL.
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        cell_0_0,
        PointerPhase::Down,
        PointerButton::Left,
        0,
    )));
    assert!(rt.input().captor(0).is_some());
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        cell_0_2,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.dispatch(UiEvent::PointerBoundary(PointerBoundaryEvent {
        pointer_id: 0,
        position: None,
        kind: PointerBoundaryKind::Leave,
    }));
    assert!(
        rt.input().captor(0).is_some(),
        "leave must not drop active capture"
    );
    assert_eq!((bridge.cursor)(), None);
    // Repeat the pre-leave cell to confirm last_sent_move survived Leave while captured.
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        cell_0_2,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));

    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.dispatch(UiEvent::Pointer(
        PointerEvent::new(cell_0_0, PointerPhase::Move, PointerButton::Left, 0)
            .with_modifiers(ctrl),
    ));
    assert_eq!(
        (bridge.cursor)(),
        None,
        "hover link feedback must stay suppressed while dragging back over a link"
    );
    rt.dispatch(UiEvent::Pointer(
        PointerEvent::new(cell_0_0, PointerPhase::Up, PointerButton::Left, 0).with_modifiers(ctrl),
    ));
    assert!(rt.input().captor(0).is_none());
    assert_eq!(
        (bridge.cursor)(),
        Some(CursorShape::Pointer),
        "hover link feedback must resume after releasing the drag"
    );

    let seq: Vec<_> = forwarded
        .lock()
        .unwrap()
        .iter()
        .filter_map(|ev| match ev {
            TerminalEvent::Pointer(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert_eq!(seq.len(), 5, "expected Down, 3 Moves, Up; got {seq:?}");
    assert_eq!(seq[0].phase, TerminalPointerPhase::Down);
    assert_eq!(seq[1].phase, TerminalPointerPhase::Move);
    assert_eq!(seq[1].position, (cell_0_2.x, cell_0_2.y));
    assert_eq!(seq[2].phase, TerminalPointerPhase::Move);
    assert_eq!(seq[2].position, (outside.x, outside.y));
    assert_eq!(seq[3].phase, TerminalPointerPhase::Move);
    assert_eq!(seq[3].position, (cell_0_0.x, cell_0_0.y));
    assert!(seq[3].modifiers.ctrl);
    assert_eq!(seq[4].phase, TerminalPointerPhase::Up);
    forwarded.lock().unwrap().clear();

    // 2. Releasing outside the terminal ends the drag cleanly and restores idle hover behavior.
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        cell_0_0,
        PointerPhase::Down,
        PointerButton::Left,
        0,
    )));
    rt.dispatch(UiEvent::PointerBoundary(PointerBoundaryEvent {
        pointer_id: 0,
        position: None,
        kind: PointerBoundaryKind::Leave,
    }));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        outside,
        PointerPhase::Up,
        PointerButton::Left,
        0,
    )));
    assert!(rt.input().captor(0).is_none());
    assert_eq!(forwarded.lock().unwrap().len(), 3);
    forwarded.lock().unwrap().clear();

    // After release outside, idle Ctrl+Move is not forwarded as a drag move and restores cursor.
    rt.dispatch(UiEvent::Pointer(
        PointerEvent::new(cell_0_0, PointerPhase::Move, PointerButton::Left, 0)
            .with_modifiers(ctrl),
    ));
    assert!(forwarded.lock().unwrap().is_empty());
    assert_eq!((bridge.cursor)(), Some(CursorShape::Pointer));

    // 3. Focus loss during a drag cleanly cancels capture and clears hover/drag state.
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        cell_0_0,
        PointerPhase::Down,
        PointerButton::Left,
        0,
    )));
    rt.dispatch(UiEvent::PointerBoundary(PointerBoundaryEvent {
        pointer_id: 0,
        position: None,
        kind: PointerBoundaryKind::Leave,
    }));
    rt.dispatch(UiEvent::Focus(FocusEvent::Lost));
    assert!(rt.input().captor(0).is_none());
    assert_eq!((bridge.cursor)(), None);
    let seq = forwarded.lock().unwrap().clone();
    assert!(
        seq.iter()
            .any(|ev| matches!(ev, TerminalEvent::Focus(TerminalFocusEvent::Lost))),
        "expected Focus::Lost to be forwarded, got {seq:?}"
    );
    forwarded.lock().unwrap().clear();

    // Stray idle Move after focus loss must not be forwarded as a drag move.
    rt.dispatch(UiEvent::Pointer(
        PointerEvent::new(cell_0_2, PointerPhase::Move, PointerButton::Left, 0)
            .with_modifiers(ctrl),
    ));
    assert!(forwarded.lock().unwrap().is_empty());
}
