use super::*;
use crate::content_anchor::AnchorMutation;
use crate::layout::RenderViewport;

fn viewport() -> RenderViewport {
    RenderViewport::with_padding(10.0, 20.0, 0.0)
}

fn selection_fixture() -> (Screen, PointerInteraction) {
    let mut screen = Screen::new(2, 10);
    for ch in "abcdefghij".chars() {
        screen.write_char(ch);
    }
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    (screen, pointer)
}

fn pointer_event(
    position: (f32, f32),
    phase: TerminalPointerPhase,
    pointer_id: u64,
) -> TerminalPointerEvent {
    TerminalPointerEvent::new(position, phase, TerminalPointerButton::Left, pointer_id)
}

#[test]
fn visible_bounds_preserve_zero_width_and_resize_provenance() {
    let (mut screen, mut pointer) = selection_fixture();
    let prepared_screen = screen.prepare_resize(2, 10).unwrap();
    let initial_revision = pointer.mutation_revision();
    assert_eq!(pointer.bounds(), None);
    assert_eq!(pointer.prepare_resize(&prepared_screen).bounds(), None);
    assert_eq!(pointer.mutation_revision(), initial_revision);

    let now = Instant::now();
    let pressed = pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7),
        now,
    );
    assert!(!pressed.redraw);
    assert_eq!(pressed.capture_pointer, Some(7));
    let click_revision = pointer.mutation_revision();
    assert!(
        pointer.selection.bounds().is_some(),
        "the model exposes zero-width bounds"
    );
    assert_eq!(pointer.bounds(), None);
    assert_eq!(pointer.prepare_resize(&prepared_screen).bounds(), None);
    assert_eq!(pointer.mutation_revision(), click_revision);

    let dragged = pointer.handle_pointer(
        &mut screen,
        pointer_event((41.0, 1.0), TerminalPointerPhase::Move, 7),
        now,
    );
    assert!(dragged.redraw);
    let expected = Some(SelectionBounds {
        start_row: 0,
        start_col: 1,
        end_row: 0,
        end_col: 4,
        mode: crate::model::SelectionMode::Linear,
    });
    let drag_revision = pointer.mutation_revision();
    let prepared_pointer = pointer.prepare_resize(&prepared_screen);
    assert_eq!(pointer.bounds(), expected);
    let resized = prepared_pointer.bounds().unwrap();
    assert_eq!((resized.start_col, resized.end_col), (1, 4));
    assert_eq!(resized.start_row, resized.end_row);
    assert_eq!(pointer.mutation_revision(), drag_revision);
    screen.commit_resize(prepared_screen);
    pointer.commit_resize(prepared_pointer);
    assert_eq!(pointer.bounds(), Some(resized));
    assert_ne!(pointer.mutation_revision(), drag_revision);
    pointer.handle_pointer(
        &mut screen,
        pointer_event((41.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );

    // Replacing a visible selection with a click must redraw; a subsequent
    // double-click must redraw again when the new selection becomes visible.
    let later = now + std::time::Duration::from_secs(1);
    let click = pointer_event((61.0, 1.0), TerminalPointerPhase::Down, 8);
    let replaced = pointer.handle_pointer(&mut screen, click, later);
    assert!(replaced.redraw);
    assert_eq!(pointer.bounds(), None);
    pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 8),
        later,
    );
    let selected = pointer.handle_pointer(&mut screen, click, later);
    assert!(selected.redraw);
    assert!(pointer.bounds().is_some());
    pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 8),
        later,
    );
    let reselected = pointer.handle_pointer(&mut screen, click, later);
    assert!(reselected.redraw);
    assert!(pointer.bounds().is_some());
}

#[test]
fn alternate_entry_discards_orphaned_selection_without_losing_release_or_vt_capture() {
    let (mut screen, mut pointer) = selection_fixture();
    let now = Instant::now();
    let down = pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7);
    pointer.handle_pointer(&mut screen, down, now);
    pointer.handle_pointer(
        &mut screen,
        pointer_event((41.0, 1.0), TerminalPointerPhase::Move, 7),
        now,
    );
    pointer.parked_alt_selection = Some((*pointer.selection).clone());
    pointer.prepare_mouse_event(down);
    pointer.begin_vt_capture(99);
    assert!(!screen.has_parked_alt());

    pointer.apply_alt_transition(&mut screen, AltScreenAction::Enter { clear: false });
    assert!(screen.is_alt());
    assert_eq!(pointer.bounds(), None);
    assert!(pointer.parked_alt_selection.is_none());
    assert_eq!(pointer.capture.mouse_buttons, 0);
    assert!(pointer.capture.end_vt_capture(99));
    let released = pointer.handle_pointer(
        &mut screen,
        pointer_event((41.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );
    assert_eq!(released.release_pointer, Some(7));
}

#[test]
fn unrelated_pointer_events_preserve_a_hyperlink_press() {
    let mut screen = Screen::new(2, 10);
    screen.open_hyperlink("https://example.test".to_owned(), None);
    screen.write_char('a');
    screen.write_char('\u{301}');
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();
    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 7),
        now,
    );

    for phase in [
        TerminalPointerPhase::Move,
        TerminalPointerPhase::Up,
        TerminalPointerPhase::Cancel,
    ] {
        let outcome =
            pointer.handle_pointer(&mut screen, pointer_event((31.0, 1.0), phase, 8), now);
        assert!(!outcome.redraw);
        assert_eq!(outcome.release_pointer, None);
        assert_eq!(outcome.hyperlink_activation, None);
        assert!(matches!(
            pointer.capture.active.as_ref(),
            Some(ActivePointer::Selection {
                pointer_id: 7,
                hyperlink: Some(_),
            })
        ));
    }

    // A same-cell move must not discard the pending hyperlink either.
    let moved = pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Move, 7),
        now,
    );
    assert!(!moved.redraw);
    let released = pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );
    assert_eq!(released.release_pointer, Some(7));
    assert_eq!(
        released.hyperlink_activation.as_deref(),
        Some("https://example.test")
    );
    assert!(!pointer.has_active_pointer());
}

#[test]
fn scrollbar_moves_keep_capture_and_only_the_matching_pointer_can_release_it() {
    let mut screen = Screen::new(2, 10);
    for _ in 0..10 {
        screen.newline();
    }
    let mut pointer = PointerInteraction::new();
    let mut viewport = viewport();
    viewport.allocation_size = (100, 100);
    pointer.set_viewport(viewport);
    pointer.capture.active = Some(ActivePointer::Scrollbar {
        pointer_id: 7,
        grab_offset: 3.0,
    });
    let now = Instant::now();
    let moved = pointer.handle_pointer(
        &mut screen,
        pointer_event((99.0, 3.0), TerminalPointerPhase::Move, 7),
        now,
    );
    assert!(moved.redraw);
    assert_eq!(screen.view_offset(), screen.scroll_count());
    assert_eq!(
        pointer.capture.active,
        Some(ActivePointer::Scrollbar {
            pointer_id: 7,
            grab_offset: 3.0,
        })
    );

    for phase in [
        TerminalPointerPhase::Move,
        TerminalPointerPhase::Up,
        TerminalPointerPhase::Cancel,
    ] {
        let outcome =
            pointer.handle_pointer(&mut screen, pointer_event((99.0, 100.0), phase, 8), now);
        assert!(!outcome.redraw);
        assert_eq!(outcome.release_pointer, None);
        assert_eq!(screen.view_offset(), screen.scroll_count());
        assert!(pointer.has_active_pointer());
    }

    let cancelled = pointer.handle_pointer(
        &mut screen,
        pointer_event((99.0, 100.0), TerminalPointerPhase::Cancel, 7),
        now,
    );
    assert!(cancelled.redraw);
    assert_eq!(cancelled.release_pointer, Some(7));
    assert!(!pointer.has_active_pointer());
}

#[test]
fn should_release_reported_pointer_capture_on_focus_cancel() {
    let mut pointer = PointerInteraction::new();
    pointer.begin_vt_capture(42);
    assert!(pointer.has_active_pointer());

    let outcome = pointer.cancel();

    assert_eq!(outcome.release_pointer, Some(42));
    assert!(!pointer.has_active_pointer());
}

#[test]
fn should_select_cells_when_a_local_pointer_drag_moves_between_cells() {
    // Arrange
    let (mut screen, mut pointer) = selection_fixture();
    let now = Instant::now();

    // Act
    let pressed = pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7),
        now,
    );
    assert!(pointer.bounds().is_none());
    let moved = pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Move, 7),
        now,
    );
    let released = pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );

    // Assert
    assert_eq!(pressed.capture_pointer, Some(7));
    assert!(moved.redraw);
    assert_eq!(released.release_pointer, Some(7));
    assert_eq!(
        pointer.bounds(),
        Some(SelectionBounds {
            start_row: 0,
            start_col: 1,
            end_row: 0,
            end_col: 6,
            mode: crate::model::SelectionMode::Linear,
        })
    );
}

#[test]
fn invalidated_active_selection_releases_capture_on_followup_up() {
    let (mut screen, mut pointer) = selection_fixture();
    let now = Instant::now();
    pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 77),
        now,
    );
    pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Move, 77),
        now,
    );
    let mut mutations = AnchorMutationBatch::default();
    mutations.push(AnchorMutation::InvalidateAll);
    let projection = screen.content_projection().unwrap();

    assert!(pointer.reconcile_selection(&mutations, &projection));
    assert!(pointer.has_active_pointer());
    let outcome = pointer.handle_pointer(
        &mut screen,
        pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 77),
        now,
    );

    assert_eq!(outcome.release_pointer, Some(77));
    assert!(!pointer.has_active_pointer());
}

#[test]
fn should_select_a_word_when_the_same_cell_is_double_clicked_locally() {
    // Arrange
    let (mut screen, mut pointer) = selection_fixture();
    let now = Instant::now();
    let event = pointer_event((31.0, 1.0), TerminalPointerPhase::Down, 1);
    let release = pointer_event((31.0, 1.0), TerminalPointerPhase::Up, 1);
    pointer.handle_pointer(&mut screen, event, now);
    pointer.handle_pointer(&mut screen, release, now);

    // Act
    pointer.handle_pointer(&mut screen, event, now);

    // Assert
    assert_eq!(
        pointer.bounds(),
        Some(SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 9,
            mode: crate::model::SelectionMode::Linear,
        })
    );
    assert!(pointer.has_non_empty_selection());
}

#[test]
fn should_select_the_full_line_when_the_same_cell_is_triple_clicked_locally() {
    // Arrange
    let (mut screen, mut pointer) = selection_fixture();
    let now = Instant::now();
    let event = pointer_event((31.0, 1.0), TerminalPointerPhase::Down, 1);
    let release = pointer_event((31.0, 1.0), TerminalPointerPhase::Up, 1);
    for _ in 0..2 {
        pointer.handle_pointer(&mut screen, event, now);
        pointer.handle_pointer(&mut screen, release, now);
    }

    // Act
    pointer.handle_pointer(&mut screen, event, now);

    // Assert
    assert_eq!(
        pointer.bounds(),
        Some(SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 9,
            mode: crate::model::SelectionMode::Linear,
        })
    );
}

#[test]
fn should_activate_same_hyperlink_on_plain_click_and_suppress_drag_or_replacement() {
    let mut screen = Screen::new(2, 10);
    screen.open_hyperlink("https://example.test".to_owned(), None);
    screen.write_char('a');
    screen.write_char('b');
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();

    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 7),
        now,
    );
    let clicked = pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );
    assert_eq!(
        clicked.hyperlink_activation.as_deref(),
        Some("https://example.test")
    );

    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 70),
        now,
    );
    let non_primary_release = pointer.handle_pointer(
        &mut screen,
        TerminalPointerEvent::new(
            (11.0, 1.0),
            TerminalPointerPhase::Up,
            TerminalPointerButton::Right,
            70,
        ),
        now,
    );
    assert!(non_primary_release.hyperlink_activation.is_none());

    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 8),
        now,
    );
    pointer.handle_pointer(
        &mut screen,
        pointer_event((31.0, 1.0), TerminalPointerPhase::Move, 8),
        now,
    );
    let dragged = pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 8),
        now,
    );
    assert!(dragged.hyperlink_activation.is_none());

    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 9),
        now,
    );
    screen.set_cursor_position(1, 1);
    screen.write_char('x');
    let replaced = pointer.handle_pointer(
        &mut screen,
        pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 9),
        now,
    );
    assert!(replaced.hyperlink_activation.is_none());
}

#[test]
fn cancel_consumes_local_vt_and_pending_releases_in_precedence_order() {
    let mut pointer = PointerInteraction::new();
    pointer.capture.active = Some(ActivePointer::Scrollbar {
        pointer_id: 1,
        grab_offset: 0.0,
    });
    pointer.capture.vt_capture = Some(2);
    pointer.capture.pending_release = Some(3);
    pointer.capture.mouse_buttons = 7;

    assert_eq!(pointer.cancel().release_pointer, Some(1));
    assert_eq!(pointer.capture.mouse_buttons, 0);
    assert_eq!(pointer.cancel().release_pointer, Some(2));
    assert_eq!(pointer.cancel().release_pointer, Some(3));
    assert!(!pointer.has_active_pointer());
}

#[test]
fn pending_release_precedes_matching_vt_release() {
    let mut screen = Screen::new(2, 10);
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    pointer.capture.pending_release = Some(7);
    pointer.begin_vt_capture(7);
    let now = Instant::now();

    let pending = pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Up, 7),
        now,
    );
    assert_eq!(pending.release_pointer, Some(7));
    assert!(pointer.has_active_pointer());

    let vt = pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Cancel, 7),
        now,
    );
    assert_eq!(vt.release_pointer, Some(7));
    assert!(!pointer.has_active_pointer());
}

#[test]
fn wheel_interrupts_only_local_capture() {
    let mut screen = Screen::new(2, 10);
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();
    pointer.handle_pointer(
        &mut screen,
        pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 11),
        now,
    );
    pointer.begin_vt_capture(22);

    let wheel = pointer.handle_pointer(
        &mut screen,
        TerminalPointerEvent::new(
            (1.0, 1.0),
            TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
            TerminalPointerButton::None,
            33,
        ),
        now,
    );

    assert_eq!(wheel.release_pointer, Some(11));
    assert_eq!(pointer.cancel().release_pointer, Some(22));
}

#[test]
fn selection_invalidation_does_not_abort_active_scrollbar_drag() {
    let mut screen = Screen::new(2, 10);
    for _ in 0..4 {
        screen.write_char('a');
        screen.line_feed();
        screen.carriage_return();
    }
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();
    let snap = screen.terminal_snapshot();
    pointer.selection.press((0, 0), now, &snap);
    pointer.selection.drag_to((0, 3), &snap);
    pointer.selection.release();
    pointer.capture.active = Some(ActivePointer::Scrollbar {
        pointer_id: 42,
        grab_offset: 1.0,
    });

    let prepared = pointer.prepare_resize(&screen.prepare_resize(2, 5).unwrap());
    pointer.commit_resize(prepared);

    assert!(matches!(
        pointer.capture.active,
        Some(ActivePointer::Scrollbar { pointer_id: 42, .. })
    ));
}

fn ctrl_modifiers() -> crate::input::TerminalModifiers {
    crate::input::TerminalModifiers {
        ctrl: true,
        ..Default::default()
    }
}

#[test]
fn implicit_url_requires_ctrl_click_and_ignores_plain_click_drag_and_scroll() {
    let mut screen = Screen::new(3, 18);
    for ch in "(https://ex.te/a).".chars() {
        screen.write_char(ch);
    }
    screen.line_feed();
    screen.carriage_return();
    for ch in "https://wrap.test/".chars() {
        screen.write_char(ch);
    }
    for ch in "longpath".chars() {
        screen.write_char(ch);
    }
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let mut now = Instant::now();
    let gap = std::time::Duration::from_secs(1);

    // Plain click does not activate bare URL.
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1),
        now,
    );
    let plain = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1),
        now,
    );
    assert_eq!(plain.hyperlink_activation, None);

    // Ctrl+Click activates trimmed URL.
    now += gap;
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2).with_modifiers(ctrl_modifiers()),
        now,
    );
    let ctrl_click = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2).with_modifiers(ctrl_modifiers()),
        now,
    );
    assert_eq!(
        ctrl_click.hyperlink_activation.as_deref(),
        Some("https://ex.te/a")
    );

    // Releasing without Ctrl suppresses activation.
    now += gap;
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 3).with_modifiers(ctrl_modifiers()),
        now,
    );
    let released_no_ctrl = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 3),
        now,
    );
    assert_eq!(released_no_ctrl.hyperlink_activation, None);

    // Ctrl+drag suppresses activation.
    now += gap;
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 4).with_modifiers(ctrl_modifiers()),
        now,
    );
    pointer.handle_pointer(
        &mut screen,
        pointer_event((65.0, 1.0), TerminalPointerPhase::Move, 4).with_modifiers(ctrl_modifiers()),
        now,
    );
    let dragged = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 4).with_modifiers(ctrl_modifiers()),
        now,
    );
    assert_eq!(dragged.hyperlink_activation, None);

    // Soft-wrapped URL activates from either row.
    now += gap;
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 21.0), TerminalPointerPhase::Down, 5).with_modifiers(ctrl_modifiers()),
        now,
    );
    let wrapped = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 41.0), TerminalPointerPhase::Up, 5).with_modifiers(ctrl_modifiers()),
        now,
    );
    assert_eq!(
        wrapped.hyperlink_activation.as_deref(),
        Some("https://wrap.test/longpath")
    );

    // Scrolling between Ctrl+Down and Ctrl+Up suppresses activation.
    now += gap;
    screen.line_feed();
    screen.carriage_return();
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 6).with_modifiers(ctrl_modifiers()),
        now,
    );
    screen.scroll_up(1);
    let scrolled = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 6).with_modifiers(ctrl_modifiers()),
        now,
    );
    assert_eq!(scrolled.hyperlink_activation, None);
}

#[test]
fn osc8_hyperlink_takes_precedence_over_implicit_url_on_plain_click() {
    let mut screen = Screen::new(2, 24);
    screen.open_hyperlink("https://override.test".to_owned(), None);
    for ch in "https://text.test".chars() {
        screen.write_char(ch);
    }
    screen.close_hyperlink();
    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();
    let gap = std::time::Duration::from_secs(1);

    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1),
        now,
    );
    let plain = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1),
        now,
    );
    assert_eq!(
        plain.hyperlink_activation.as_deref(),
        Some("https://override.test")
    );

    // Even with Ctrl held, OSC 8 still wins over bare URL text.
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2).with_modifiers(ctrl_modifiers()),
        now + gap,
    );
    let ctrl = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2).with_modifiers(ctrl_modifiers()),
        now + gap,
    );
    assert_eq!(
        ctrl.hyperlink_activation.as_deref(),
        Some("https://override.test")
    );
}

#[test]
fn vt_mouse_reporting_suppresses_implicit_ctrl_click() {
    let mut terminal =
        crate::Terminal::new_headless_with_io(3, 24, std::io::empty(), std::io::sink(), || true);
    terminal.put_str("\x1b[?1000hhttps://example.test");
    let metrics = crate::render::TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 16.0,
        underline_position: 18.0,
        underline_thickness: 1.0,
        strikethrough_position: 10.0,
        strikethrough_thickness: 1.0,
    };
    let target = crate::render::RenderTarget::new((0.0, 0.0), (240, 60), (240, 60));
    terminal.set_input_geometry(target, &metrics);

    let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1).with_modifiers(ctrl_modifiers()),
    ));
    let outcome = terminal
        .handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1)
                .with_modifiers(ctrl_modifiers()),
        ))
        .expect("vt mouse event handled");
    assert_eq!(outcome.hyperlink_activation, None);
}

fn alt_modifiers() -> crate::input::TerminalModifiers {
    crate::input::TerminalModifiers {
        alt: true,
        ..crate::input::TerminalModifiers::default()
    }
}

#[test]
fn alt_left_down_latches_block_mode_through_alt_release_and_suppresses_hyperlinks() {
    let mut screen = Screen::new(3, 24);
    screen.open_hyperlink("https://override.test".to_owned(), None);
    for ch in "https://text.test".chars() {
        screen.write_char(ch);
    }
    screen.close_hyperlink();

    let mut pointer = PointerInteraction::new();
    pointer.set_viewport(viewport());
    let now = Instant::now();

    // Alt+left-down on an OSC 8 link latches Block mode.
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1).with_modifiers(alt_modifiers()),
        now,
    );
    // Releasing Alt mid-drag keeps Block mode active.
    pointer.handle_pointer(
        &mut screen,
        pointer_event((55.0, 41.0), TerminalPointerPhase::Move, 1),
        now,
    );
    assert_eq!(pointer.bounds(), Some(SelectionBounds::block(0, 1, 2, 5)));

    let released = pointer.handle_pointer(
        &mut screen,
        pointer_event((55.0, 41.0), TerminalPointerPhase::Up, 1),
        now,
    );
    assert_eq!(released.hyperlink_activation, None);
    assert_eq!(pointer.bounds(), Some(SelectionBounds::block(0, 1, 2, 5)));

    // Alt+click without drag also suppresses hyperlink activation and clears selection.
    let gap = std::time::Duration::from_secs(1);
    pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2).with_modifiers(alt_modifiers()),
        now + gap,
    );
    let clicked = pointer.handle_pointer(
        &mut screen,
        pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2).with_modifiers(alt_modifiers()),
        now + gap,
    );
    assert_eq!(clicked.hyperlink_activation, None);
    assert_eq!(pointer.bounds(), None);
}

#[test]
fn vt_mouse_reporting_takes_precedence_over_alt_drag_block_selection() {
    let mut terminal =
        crate::Terminal::new_headless_with_io(3, 24, std::io::empty(), std::io::sink(), || true);
    terminal.put_str("\x1b[?1000hhello world\r\nsecond line");
    let metrics = crate::render::TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 16.0,
        underline_position: 18.0,
        underline_thickness: 1.0,
        strikethrough_position: 10.0,
        strikethrough_thickness: 1.0,
    };
    let target = crate::render::RenderTarget::new((0.0, 0.0), (240, 60), (240, 60));
    terminal.set_input_geometry(target, &metrics);

    let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
        pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1).with_modifiers(alt_modifiers()),
    ));
    let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
        pointer_event((55.0, 21.0), TerminalPointerPhase::Move, 1).with_modifiers(alt_modifiers()),
    ));
    let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
        pointer_event((55.0, 21.0), TerminalPointerPhase::Up, 1).with_modifiers(alt_modifiers()),
    ));
    assert_eq!(terminal.pointer.bounds(), None);
}
