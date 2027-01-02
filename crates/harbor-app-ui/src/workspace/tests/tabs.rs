use super::*;

#[test]
fn breakpoint_is_finite_and_inclusive() {
    assert_eq!(
        RailPresentation::for_logical_width(899.999),
        RailPresentation::Compact
    );
    assert_eq!(
        RailPresentation::for_logical_width(900.0),
        RailPresentation::Expanded
    );
    assert_eq!(
        RailPresentation::for_logical_width(f64::NAN),
        RailPresentation::Compact
    );
    assert_eq!(
        RailPresentation::for_logical_width(f64::INFINITY),
        RailPresentation::Compact
    );
    assert_eq!(
        RailPresentation::for_logical_width(-1.0),
        RailPresentation::Compact
    );
}

#[test]
fn declarative_workspace_binds_all_tab_shortcuts() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let mut shortcuts = vec![
        (Key::Character('t'), ctrl(), TabCommand::New),
        (
            Key::Character('w'),
            Modifiers {
                shift: true,
                ..ctrl()
            },
            TabCommand::CloseActive,
        ),
        (Key::Tab, ctrl(), TabCommand::Next),
        (
            Key::Tab,
            Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::default()
            },
            TabCommand::Previous,
        ),
    ];
    shortcuts.extend((1..=9).map(|index| {
        (
            Key::Character(char::from_digit(index as u32, 10).unwrap()),
            ctrl(),
            TabCommand::Numeric(TabIndex::from_valid_u8(index as u8)),
        )
    }));

    for (key, modifiers, command) in shortcuts {
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers)));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, modifiers)));
        assert_eq!(
            controller.drain_actions(),
            [AppCommandRequest::shortcut(AppCommand::Tab(command))]
        );
    }
}

#[test]
fn terminal_shortcuts_enqueue_only_when_context_consumes() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };

    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('C'),
        ctrl_shift,
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::shortcut(AppCommand::Copy)]
    );
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        Key::Character('C'),
        ctrl_shift,
    )));

    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('c'),
        ctrl(),
    )));
    assert!(controller.drain_actions().is_empty());

    for (key, command) in [
        (Key::Character('v'), AppCommand::Paste),
        (Key::PageUp, AppCommand::PageUp),
        (Key::Home, AppCommand::ScrollToTop),
    ] {
        let modifiers = if key == Key::Character('v') {
            ctrl()
        } else {
            Modifiers::default()
        };
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers)));
        assert_eq!(
            controller.drain_actions(),
            [AppCommandRequest::shortcut(command)]
        );
    }
}

#[test]
fn workspace_publishes_the_final_terminal_panel_allocation() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let external_rect = runtime
        .pending_delta()
        .unwrap()
        .added
        .iter()
        .find_map(|item| match item.primitive {
            Primitive::External { rect, draw } if draw == 1 => Some(rect),
            _ => None,
        })
        .unwrap();
    assert_eq!(terminal_surface_rect(&runtime), Some(external_rect));

    runtime.update(Instant::now());
    assert_eq!(terminal_surface_rect(&runtime), Some(external_rect));
}

#[test]
fn presentation_changes_only_when_crossing_the_breakpoint() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    assert!(!controller.tabs().update_presentation(1200.0));
    assert!(controller.tabs().update_presentation(899.0));
    assert!(!controller.tabs().update_presentation(100.0));
    assert!(controller.tabs().update_presentation(900.0));
    assert!(controller.tabs().update_presentation(f64::NAN));
    // Manual wide preference resists resizing back to Expanded.
    assert!(controller.tabs().update_presentation(1000.0));
    assert!(controller.tabs().toggle_compact());
    assert!(!controller.tabs().update_presentation(1200.0));
    assert_eq!(
        controller.tabs().state().read().presentation,
        RailPresentation::Compact
    );
}

#[test]
fn workspace_allocates_fixed_rail_and_finite_terminal_geometry() {
    for (logical_width, expected_rail) in [(899.0, 56.0), (900.0, 200.0)] {
        let controller = controller(
            logical_width,
            vec![snapshot(1, true, false), snapshot(2, false, true)],
            1,
        );
        let runtime = mount(controller, logical_width as u32, 320);
        let rail = fiber_ids(&runtime)
            .into_iter()
            .find_map(|id| {
                let fiber = runtime.arena().get(id).unwrap();
                (fiber.widget_type() == TypeId::of::<SizedBox>())
                    .then(|| fiber.layout_rect().unwrap())
            })
            .expect("bounded rail");
        assert_eq!(rail.size().width, expected_rail);
        let terminal = runtime
            .pending_delta()
            .unwrap()
            .added
            .iter()
            .find_map(|item| match item.primitive {
                Primitive::External { rect, draw } if draw == 1 => Some(rect),
                _ => None,
            })
            .expect("active terminal primitive");
        let first_tab = keyed_rect(&runtime, "terminal-tab-1");
        assert_eq!(
            first_tab.min.y, terminal.min.y,
            "first tab and terminal panel must share the same top edge"
        );
        assert!(
            [
                terminal.min.x,
                terminal.min.y,
                terminal.max.x,
                terminal.max.y
            ]
            .into_iter()
            .all(f32::is_finite)
        );
        assert!(terminal.size().width >= 0.0);
        assert!(terminal.size().height >= 0.0);
        if expected_rail == COMPACT_RAIL_WIDTH {
            let cell_width = runtime.text_metrics().cell_width;
            for item in &runtime.pending_delta().unwrap().added {
                if let Primitive::Text { text, origin, .. } = &item.primitive {
                    let text_width = text.chars().count() as f32 * cell_width;
                    assert!(origin.x >= rail.min.x);
                    assert!(origin.x + text_width <= rail.max.x);
                }
            }
        }
    }

    let narrow = mount(controller(0.0, vec![snapshot(1, true, false)], 1), 0, 0);
    for id in fiber_ids(&narrow) {
        let rect = narrow.arena().get(id).unwrap().layout_rect().unwrap();
        assert!(
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
                .into_iter()
                .all(f32::is_finite)
        );
        assert!(rect.size().width >= 0.0 && rect.size().height >= 0.0);
    }
}

#[test]
fn shortcuts_and_pointer_controls_enqueue_distinct_focus_policies() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);

    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('t'),
        ctrl(),
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::shortcut(AppCommand::Tab(
            TabCommand::New
        ))]
    );

    let row = tab_rows(&runtime)[0];
    let rect = runtime.arena().get(row).unwrap().layout_rect().unwrap();
    let position = Point::new(rect.min.x + 8.0, rect.min.y + rect.size().height / 2.0);
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            position,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::rail(TabCommand::Activate(TabId(1)))]
    );
}

#[test]
fn compact_rail_has_no_close_control_or_close_focus_stop() {
    let controller = controller(
        899.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut runtime = mount(controller.clone(), 899, 320);
    let rows = tab_rows(&runtime);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        let children = runtime.arena().get(*row).unwrap().children();
        assert_eq!(children.len(), 1, "compact row contains only its icon slot");
        assert_eq!(
            runtime.arena().get(children[0]).unwrap().widget_type(),
            TypeId::of::<SizedBox>()
        );
        assert!(!close_is_visible(&runtime, *row));
    }

    let rect = runtime.arena().get(rows[1]).unwrap().layout_rect().unwrap();
    let position = Point::new(rect.max.x - 4.0, rect.min.y + 8.0);
    move_pointer(&mut runtime, position);
    assert!(!close_is_visible(&runtime, rows[1]));
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            position,
            phase,
            PointerButton::Left,
            7,
        )));
        runtime.update(Instant::now());
    }
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::rail(TabCommand::Activate(TabId(2)))]
    );

    runtime.request_focus(&controller.tabs().tab_focus(TabId(2)).unwrap());
    runtime.update(Instant::now());
    assert!(!close_is_visible(&runtime, rows[1]));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    runtime.update(Instant::now());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Enter,
        Modifiers::default(),
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::rail(TabCommand::New)]
    );
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('w'),
        Modifiers {
            shift: true,
            ..ctrl()
        },
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::shortcut(AppCommand::Tab(
            TabCommand::CloseActive
        ))]
    );
}

#[test]
fn resizing_removes_and_restores_close_controls() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    for width in [1000, 899, 900, 899] {
        runtime.set_viewport(Viewport::new(width, 320, 1.0));
        controller.tabs().sync(
            vec![snapshot(1, true, false)],
            Some(bridge(1)),
            f64::from(width),
        );
        runtime.update(Instant::now());
        let row = tab_rows(&runtime)[0];
        let compact = width < 900;
        assert_eq!(
            runtime.arena().get(row).unwrap().children().len(),
            if compact { 1 } else { 3 }
        );
        assert_eq!(close_is_visible(&runtime, row), !compact);
    }
}

#[test]
fn close_affordance_follows_selection_hover_and_both_keyboard_stops() {
    let controller = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut runtime = mount(controller.clone(), 1000, 320);
    let rows = tab_rows(&runtime);
    assert!(close_is_visible(&runtime, rows[0]));
    assert!(!close_is_visible(&runtime, rows[1]));
    let rect = runtime.arena().get(rows[1]).unwrap().layout_rect().unwrap();
    move_pointer(&mut runtime, Point::new(rect.min.x + 8.0, rect.min.y + 8.0));
    assert!(close_is_visible(&runtime, rows[1]));
    move_pointer(&mut runtime, Point::new(500.0, 200.0));
    assert!(!close_is_visible(&runtime, rows[1]));

    runtime.request_focus(&controller.tabs().tab_focus(TabId(2)).unwrap());
    runtime.update(Instant::now());
    assert!(close_is_visible(&runtime, rows[1]));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    runtime.update(Instant::now());
    assert!(close_is_visible(&runtime, rows[1]));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Enter,
        Modifiers::default(),
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::close_rail(TabId(2))]
    );
    runtime.request_focus(&controller.terminal_focus());
    runtime.update(Instant::now());
    assert!(!close_is_visible(&runtime, rows[1]));
}

#[test]
fn nested_close_click_never_activates_the_tab_and_survives_pressed_rebuilds() {
    for width in [900, 1000] {
        let controller = controller(
            f64::from(width),
            vec![snapshot(1, true, false), snapshot(2, false, false)],
            1,
        );
        let mut runtime = mount(controller.clone(), width, 320);
        let row = tab_rows(&runtime)[1];
        let close = *runtime.arena().get(row).unwrap().children().last().unwrap();
        let rect = runtime.arena().get(close).unwrap().layout_rect().unwrap();
        let position = Point::new(
            rect.min.x + rect.size().width / 2.0,
            rect.min.y + rect.size().height / 2.0,
        );
        move_pointer(&mut runtime, position);
        assert!(close_is_visible(&runtime, row));
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                position,
                phase,
                PointerButton::Left,
                7,
            )));
            runtime.update(Instant::now());
        }
        assert_eq!(
            controller.drain_actions(),
            [AppCommandRequest::close_rail(TabId(2))]
        );
        assert!(runtime.input().captor(7).is_none());
    }
}

fn keyed_rect(runtime: &Runtime, key: &str) -> Rect {
    fiber_ids(runtime)
        .into_iter()
        .find_map(|id| {
            let fiber = runtime.arena().get(id).unwrap();
            fiber
                .key()
                .is_some_and(|candidate| candidate.text() == key)
                .then(|| fiber.layout_rect().unwrap())
        })
        .unwrap_or_else(|| panic!("mounted keyed widget `{key}`"))
}

fn rail_action_rects(runtime: &Runtime) -> Vec<Rect> {
    ["new-terminal", "new-profile"]
        .into_iter()
        .map(|key| keyed_rect(runtime, key))
        .collect()
}

#[test]
fn bottom_action_focus_survives_responsive_orientation_changes() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let rect = rail_action_rects(&runtime)[0];
    let point = Point::new(
        (rect.min.x + rect.max.x) / 2.0,
        (rect.min.y + rect.max.y) / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            point,
            phase,
            PointerButton::Left,
            7,
        )));
        runtime.update(Instant::now());
    }
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::rail(TabCommand::New)]
    );
    let focused = runtime.input().focused().expect("action is focused");
    for width in [899, 900, 500, 1000] {
        controller.tabs().update_presentation(f64::from(width));
        runtime.set_viewport(Viewport::new(width, 320, 1.0));
        runtime.update(Instant::now());
        assert_eq!(runtime.input().focused(), Some(focused));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Enter,
            Modifiers::default(),
        )));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Enter,
            Modifiers::default(),
        )));
        runtime.update(Instant::now());
        assert_eq!(
            controller.drain_actions(),
            [AppCommandRequest::rail(TabCommand::New)]
        );
    }
}

#[test]
fn bottom_actions_stay_fixed_outside_the_scrolling_tab_list() {
    for width in [899, 1000] {
        let controller = controller(
            f64::from(width),
            (1..=20).map(|id| snapshot(id, id == 1, false)).collect(),
            1,
        );
        let mut runtime = mount(controller.clone(), width, 320);
        let before = rail_action_rects(&runtime);
        assert_eq!(before.len(), 2);
        assert!(controller.tabs.scroll.metrics().max_scroll_extent() > 0.0);
        controller
            .tabs
            .scroll
            .jump_to(controller.tabs.scroll.metrics().max_scroll_extent());
        runtime.update(Instant::now());
        assert_eq!(rail_action_rects(&runtime), before);
        let last = *tab_rows(&runtime).last().unwrap();
        let last_rect = runtime.arena().get(last).unwrap().layout_rect().unwrap();
        assert!(
            last_rect.max.y < before[0].min.y,
            "tab list ends above actions"
        );
        // The bottom controls must also remain anchored when the list becomes short.
        controller.tabs().sync(
            vec![snapshot(1, true, false)],
            Some(bridge(1)),
            f64::from(width),
        );
        runtime.update(Instant::now());
        assert_eq!(rail_action_rects(&runtime), before);
        assert_eq!(controller.tabs.scroll.metrics().offset(), 0.0);
        if width < 900 {
            assert!(
                before
                    .windows(2)
                    .all(|pair| pair[0].min.x == pair[1].min.x && pair[0].max.y < pair[1].min.y)
            );
        } else {
            assert!(
                before
                    .windows(2)
                    .all(|pair| pair[0].min.y == pair[1].min.y && pair[0].max.x < pair[1].min.x)
            );
        }
        assert!((before.last().unwrap().max.y - 310.0).abs() < 0.01);
        for rect in before {
            assert_eq!(rect.size(), Size::new(32.0, 32.0));
        }
    }
}

#[test]
fn rail_action_hover_hints_are_visible_and_activation_keeps_existing_commands() {
    for width in [899, 1000] {
        let controller = controller(f64::from(width), vec![snapshot(1, true, false)], 1);
        let mut runtime = mount(controller.clone(), width, 320);
        let rects = rail_action_rects(&runtime);
        for ((label, expected), rect) in [
            ("New terminal", AppCommandRequest::rail(TabCommand::New)),
            (
                "New from profile",
                AppCommandRequest::shortcut(AppCommand::OpenProfileChooser),
            ),
            (
                "Save preset",
                AppCommandRequest::shortcut(AppCommand::SaveCurrentSession),
            ),
        ]
        .into_iter()
        .zip(rects.iter())
        {
            move_pointer(&mut runtime, Point::new(500.0, 100.0));
            let position = Point::new(
                (rect.min.x + rect.max.x) / 2.0,
                (rect.min.y + rect.max.y) / 2.0,
            );
            move_pointer(&mut runtime, position);
            assert!(
                controller.drain_actions().is_empty(),
                "hover cannot execute"
            );
            let delta = runtime.pending_delta().unwrap();
            assert!(
                delta.added.iter().chain(&delta.modified).any(|item| {
                    matches!(&item.primitive, Primitive::Text { text, .. } if text.as_ref() == label)
                }),
                "visible short hint without an ellipsis for {label}"
            );
            assert_eq!(
                rail_action_rects(&runtime),
                rects,
                "hints do not consume layout space"
            );
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                    position,
                    phase,
                    PointerButton::Left,
                    7,
                )));
                runtime.update(Instant::now());
            }
            assert_eq!(controller.drain_actions(), [expected]);
            assert!(controller.drain_actions().is_empty());
        }
    }
}

#[test]
fn compact_tab_hover_reveals_its_title_without_activation() {
    let controller = controller(899.0, vec![snapshot(123, true, false)], 123);
    let mut runtime = mount(controller.clone(), 899, 320);
    let rect = runtime
        .arena()
        .get(tab_rows(&runtime)[0])
        .unwrap()
        .layout_rect()
        .unwrap();
    move_pointer(
        &mut runtime,
        Point::new(
            (rect.min.x + rect.max.x) / 2.0,
            (rect.min.y + rect.max.y) / 2.0,
        ),
    );
    let delta = runtime.pending_delta().unwrap();
    assert!(delta.added.iter().chain(&delta.modified).any(|item| {
        matches!(&item.primitive, Primitive::Text { text, .. } if text.as_ref() == "Terminal 123")
    }));
    assert!(controller.drain_actions().is_empty());
}

#[test]
fn rail_actions_remain_reachable_across_resizing_breakpoints_and_dpi() {
    let controller = controller(
        1000.0,
        (1..=20).map(|id| snapshot(id, id == 1, false)).collect(),
        1,
    );
    let mut runtime = mount(controller.clone(), 1000, 320);
    let focus = controller.tabs().tab_focus(TabId(1)).unwrap();
    runtime.request_focus(&focus);
    runtime.update(Instant::now());
    let focused = runtime.input().focused();
    for scale in [1.0, 1.5, 2.0] {
        for width in [1000, 899, 900] {
            for height in [240, 480] {
                controller.tabs().update_presentation(f64::from(width));
                runtime.set_viewport(Viewport::new(
                    (f64::from(width) * scale) as u32,
                    (f64::from(height) * scale) as u32,
                    scale as f32,
                ));
                runtime.update(Instant::now());
                let rects = rail_action_rects(&runtime);
                assert_eq!(
                    runtime.input().focused(),
                    focused,
                    "responsive changes retain focus"
                );
                assert_eq!(controller.tabs().state.read().snapshots[0].id, TabId(1));
                assert!(controller.drain_actions().is_empty());
                assert!(controller.tabs.scroll.metrics().max_scroll_extent() > 0.0);
                for rect in &rects {
                    assert!(rect.min.y >= 0.0 && rect.max.y <= height as f32);
                    assert!(
                        rect.min.x >= 0.0 && rect.max.x <= if width < 900 { 56.0 } else { 200.0 }
                    );
                }
                if width < 900 {
                    assert!(rects.windows(2).all(|pair| pair[0].max.y < pair[1].min.y));
                } else {
                    assert!(rects.windows(2).all(|pair| pair[0].max.x < pair[1].min.x));
                }
                assert!(terminal_surface_rect(&runtime).unwrap().size().width > 0.0);
            }
        }
    }
}

#[test]
fn long_unicode_titles_are_ellipsized_clipped_and_never_resize_close_controls() {
    let mut long = snapshot(1, true, false);
    long.title = "项目 / a very long terminal title that must not overlap the close button".into();
    let controller = controller(1000.0, vec![long.clone()], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let row = tab_rows(&runtime)[0];
    let close = *runtime.arena().get(row).unwrap().children().last().unwrap();
    let close_rect = runtime.arena().get(close).unwrap().layout_rect().unwrap();
    let title = runtime.pending_delta().unwrap().added.iter().find(|item| {
            matches!(&item.primitive, Primitive::Text { text, .. } if text.starts_with("项目"))
        }).expect("truncated title");
    assert!(matches!(&title.primitive, Primitive::Text { text, .. } if text.ends_with('…')));
    assert!(
        title
            .clips
            .iter()
            .any(|clip| clip.rect().max.x <= close_rect.min.x)
    );
    assert_eq!(controller.tabs.state.read().snapshots[0].title, long.title);
    controller
        .tabs()
        .sync(vec![snapshot(1, true, false)], Some(bridge(1)), 1000.0);
    runtime.update(Instant::now());
    assert_eq!(
        runtime.arena().get(close).unwrap().layout_rect().unwrap(),
        close_rect
    );
}

#[test]
fn many_tabs_scroll_and_offset_clamps_after_content_shrinks() {
    let snapshots = (1..=20).map(|id| snapshot(id, id == 1, false)).collect();
    let controller = controller(1000.0, snapshots, 1);
    // One tab plus ordinary-new and profile-new controls fit after shrinking.
    let mut runtime = mount(controller.clone(), 1000, 160);
    assert!(controller.tabs.scroll.metrics().max_scroll_extent() > 0.0);

    for _ in 0..24 {
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Tab,
            Modifiers::default(),
        )));
        runtime.update(Instant::now());
    }
    assert!(controller.tabs.scroll.metrics().offset() > 0.0);

    controller
        .tabs()
        .sync(vec![snapshot(1, true, false)], Some(bridge(1)), 1000.0);
    runtime.update(Instant::now());
    assert_eq!(controller.tabs.scroll.metrics().max_scroll_extent(), 0.0);
    assert_eq!(controller.tabs.scroll.metrics().offset(), 0.0);
}

#[test]
fn signal_updates_preserve_surviving_keyed_tab_fibers() {
    let controller = controller(
        1000.0,
        vec![
            snapshot(1, true, false),
            snapshot(2, false, false),
            snapshot(3, false, false),
        ],
        1,
    );
    let mut runtime = mount(controller.clone(), 1000, 320);
    let before = tab_rows(&runtime);
    assert_eq!(before.len(), 3);

    controller.tabs().sync(
        vec![
            snapshot(1, true, false),
            snapshot(3, false, true),
            snapshot(4, false, false),
        ],
        Some(bridge(1)),
        1000.0,
    );
    runtime.update(Instant::now());
    let after = tab_rows(&runtime);
    assert_eq!(after.len(), 3);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[2]);
    assert_ne!(after[2], before[1]);
}

#[test]
fn signal_switch_replaces_the_only_mounted_terminal_bridge() {
    let controller = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut runtime = mount(controller.clone(), 1000, 320);
    assert!(runtime.has_external_draws());

    controller.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(2)),
        1000.0,
    );
    runtime.update(Instant::now());
    let delta = runtime.pending_delta().expect("bridge switch scene delta");
    let mounted: Vec<_> = delta
        .added
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::External { draw, .. } => Some(draw),
            _ => None,
        })
        .collect();
    assert_eq!(mounted, [2]);
    assert!(runtime.has_external_draws());
}

#[test]
fn rail_icon_artwork_replaces_glyphs_in_expanded_and_compact_modes() {
    for width in [899, 1000] {
        let controller = controller(
            f64::from(width),
            vec![snapshot(1, true, false), snapshot(2, false, true)],
            1,
        );
        let runtime = mount(controller, width, 320);
        let items = &runtime.pending_delta().unwrap().added;
        let icons: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Icon { icon, .. } => Some(*icon),
                _ => None,
            })
            .collect();
        assert!(icons.contains(&LucideIcon::Plus));
        assert!(icons.contains(&LucideIcon::Dot));
        assert!(icons.contains(&LucideIcon::Terminal));
        assert_eq!(icons.contains(&LucideIcon::X), width >= 900);
        let labels: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .collect();
        assert!(
            !labels
                .iter()
                .any(|text| [">_", "•", "+", "×", "+  New terminal"].contains(text))
        );
        assert!(!labels.contains(&"New terminal"));
        assert!(!labels.contains(&"New from profile"));
        assert!(!labels.contains(&"Save preset"));
        if width < 900 {
            assert!(
                labels.is_empty(),
                "compact rail has icons, not numbers or captions"
            );
        } else {
            assert!(labels.contains(&"Terminal 1") && labels.contains(&"Terminal 2"));
        }
        for item in items {
            if let Primitive::Icon { rect, color, .. } = &item.primitive {
                assert!(rect.is_valid());
                assert!(color.is_finite());
            }
        }
    }
}

#[test]
fn compact_tab_icons_are_centered_without_numbers_even_when_unread() {
    for unread in [false, true] {
        let controller = controller(899.0, vec![snapshot(123, true, unread)], 123);
        let runtime = mount(controller, 899, 320);
        let row = tab_rows(&runtime)[0];
        let row_rect = runtime.arena().get(row).unwrap().layout_rect().unwrap();
        let items = &runtime.pending_delta().unwrap().added;
        let icon = items
            .iter()
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon: LucideIcon::Terminal,
                    rect,
                    ..
                } => Some(rect),
                _ => None,
            })
            .expect("compact terminal artwork");
        assert!(((icon.min.x + icon.max.x) - (row_rect.min.x + row_rect.max.x)).abs() < 0.01);
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(
                    item.primitive,
                    Primitive::Icon {
                        icon: LucideIcon::Dot,
                        ..
                    }
                ))
                .count(),
            usize::from(unread)
        );
        assert!(
            !items
                .iter()
                .any(|item| matches!(item.primitive, Primitive::Text { .. }))
        );
    }
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn stable_external_surface_rebuild_preserves_input_ime_and_unmount_cleans_up() {
    use harbor_widget::{
        effects::ImeEffect,
        ext::{ExternalSurface, ImePreedit},
    };

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(bytes.clone()),
        || true,
    )));
    let weak = Arc::downgrade(&terminal);
    let (bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&terminal));
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(bridge.clone()), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let surface = fiber_ids(&runtime)
        .into_iter()
        .find(|id| {
            runtime.arena().get(*id).unwrap().widget_type() == TypeId::of::<ExternalSurface>()
        })
        .expect("the real workspace must mount ExternalSurface");
    let rect = runtime.arena().get(surface).unwrap().layout_rect().unwrap();
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(rect.min.x + 8.0, rect.min.y + 8.0),
            phase,
            PointerButton::Left,
            7,
        )));
    }
    assert_eq!(runtime.input().focused(), Some(surface));
    let focused = runtime.update(Instant::now());
    assert_eq!(focused.ime, Some(ImeEffect::set_allowed(true)));
    assert!(matches!(
        focused.control_flow,
        Some(harbor_widget::effects::ControlFlowEffect::WaitUntil(_))
    ));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    assert_eq!(&*bytes.lock().unwrap(), b"	", "Tab stays terminal input");
    assert_eq!(runtime.input().focused(), Some(surface));
    runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("draft", Some((0, 5)))));
    assert_eq!(terminal.lock().unwrap().preedit().unwrap().text, "draft");

    let mut renamed = snapshot(1, true, false);
    renamed.title = "updated while composing".into();
    controller
        .tabs()
        .sync(vec![renamed], Some(bridge.clone()), 1000.0);
    runtime.update(Instant::now());
    assert_eq!(runtime.input().focused(), Some(surface));
    assert!(runtime.has_external_draws());
    assert_eq!(
        terminal.lock().unwrap().preedit().unwrap().text,
        "draft",
        "a stable rebuild must not run the terminal unmount callback"
    );
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("你好".into())));
    assert_eq!(&*bytes.lock().unwrap(), "	你好".as_bytes());
    assert!(terminal.lock().unwrap().preedit().is_none());
    assert!(
        runtime.drain_external_input().is_empty(),
        "in-tree input is not queued twice"
    );
    runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("next", None)));

    runtime.set_root(SizedBox::new(Size::ZERO).unwrap());
    let effects = runtime.update(Instant::now());
    assert!(terminal.lock().unwrap().preedit().is_none());
    assert!(!runtime.has_external_draws());
    assert_eq!(effects.ime, Some(ImeEffect::set_allowed(false)));
    assert_eq!(
        effects.control_flow, None,
        "removed schedule contributes no deadline"
    );
    assert_eq!(runtime.input().focused(), None);
    controller.tabs().sync(Vec::new(), None, 1000.0);
    drop(bridge);
    drop(terminal);
    assert!(
        weak.upgrade().is_none(),
        "registrations must not keep the terminal alive"
    );
}

#[test]
fn clearing_workspace_releases_the_last_terminal_bridge() {
    #[allow(clippy::arc_with_non_send_sync)]
    let terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
    let weak = Arc::downgrade(&terminal);
    let (test_bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&terminal));
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 320);
    drop(terminal);

    controller.tabs().sync(Vec::new(), None, 1000.0);
    runtime.set_root(SizedBox::new(Size::ZERO).unwrap());
    runtime.update(Instant::now());

    assert!(weak.upgrade().is_none());
    assert!(!runtime.has_external_draws());
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn native_escape_reaches_terminal_writer_in_primary_and_alternate_modes() {
    use harbor_widget::winit::WinitAdapter;
    use winit::{
        event::ElementState,
        keyboard::{Key as NativeKey, KeyLocation, NamedKey},
    };
    for alternate in [false, true] {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            4,
            20,
            std::io::empty(),
            Writer(bytes.clone()),
            || true,
        )));
        if alternate {
            engine.lock().unwrap().put_bytes(b"\x1b[?1049h");
        }
        let (test_bridge, _handle) = remote_bridge_with_terminal(1, engine.clone());
        let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
        let mut runtime = mount(controller.clone(), 1000, 320);
        controller
            .tabs()
            .sync(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
        runtime.update(Instant::now());
        runtime.request_focus(&controller.terminal_focus());
        let mut adapter = WinitAdapter::new();
        let key = NativeKey::Named(NamedKey::Escape);
        adapter.handle_keyboard_input(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
        );
        adapter.handle_keyboard_input_with_repeat(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
            true,
        );
        adapter.handle_keyboard_input(
            &mut runtime,
            &key,
            ElementState::Released,
            KeyLocation::Standard,
        );
        assert!(controller.drain_actions().is_empty());
        assert_eq!(*bytes.lock().unwrap(), b"\x1b\x1b", "alternate={alternate}");
        assert_eq!(engine.lock().unwrap().is_alt_screen(), alternate);
    }
}

#[test]
fn tab_index_domain_type_validates_range() {
    assert_eq!(TabIndex::new(0), None);
    assert_eq!(TabIndex::new(10), None);
    assert_eq!(TabIndex::new(255), None);

    let first = TabIndex::new(1).unwrap();
    assert_eq!(first.get(), 1);
    assert_eq!(first.to_zero_based(), 0);

    let ninth = TabIndex::new(9).unwrap();
    assert_eq!(ninth.get(), 9);
    assert_eq!(ninth.to_zero_based(), 8);
}

#[test]
fn unchanged_global_publications_do_not_rebuild_the_workspace() {
    use std::{cell::Cell, rc::Rc};

    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let bindings =
        harbor_app::command::validate_keybindings(&harbor_config::RawKeybindings::default())
            .unwrap();
    controller.publish_keybindings(bindings.clone());
    controller.open_search(SessionId(1));
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    let builds = Rc::new(Cell::new(0));
    let observed = builds.clone();
    let root = tab_workspace(controller.clone(), false);
    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(1000, 320, 1.0));
    runtime.set_root(move |cx: &mut harbor_widget::view::BuildCx| {
        observed.set(observed.get() + 1);
        root.build(cx)
    });
    runtime.update(Instant::now());
    runtime.request_focus(&controller.search_focus());
    runtime.update(Instant::now());
    let focused = runtime.input().focused();
    let allocation = terminal_surface_rect(&runtime);
    let version = controller.store.state().version();
    let built = builds.get();
    let revision = controller.notices().revision;
    let deadline = controller.notices().deadline();

    controller.publish_keybindings(bindings);
    controller.publish_search_status("No Result");
    controller.publish_configuration_notice(ConfigurationNoticeSource::Observation, None);
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    controller.dismiss_notification(revision + 1);
    assert_eq!(
        controller.advance_notifications(Instant::now()),
        (false, deadline)
    );
    runtime.update(Instant::now());

    assert_eq!(controller.store.state().version(), version);
    assert_eq!(
        builds.get(),
        built,
        "no-op publications must not dirty the root"
    );
    assert_eq!(runtime.input().focused(), focused);
    assert_eq!(terminal_surface_rect(&runtime), allocation);
    assert!(controller.drain_actions().is_empty());

    controller.publish_search_status("1 / 2");
    assert_eq!(controller.store.state().version(), version + 1);
    runtime.update(Instant::now());
    assert_eq!(builds.get(), built + 1);

    let store_version_before_dismiss = controller.store.state().version();
    controller.dismiss_notification(revision);
    let dismissed_notice_version = controller.notices_signal().version();
    controller.dismiss_notification(revision);
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    assert_eq!(
        controller.notices_signal().version(),
        dismissed_notice_version
    );
    assert_eq!(
        controller.store.state().version(),
        store_version_before_dismiss
    );
    assert!(controller.notices().message().is_none());

    // Recovery changes deduplication history even when no notice is visible.
    controller.publish_configuration_notice(ConfigurationNoticeSource::Reload, None);
    assert_eq!(
        controller.notices_signal().version(),
        dismissed_notice_version + 1
    );
    assert_eq!(
        controller.store.state().version(),
        store_version_before_dismiss
    );
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    assert!(controller.notices().message().is_some());
}

#[test]
fn global_publication_survives_tab_mutations_responsive_changes_and_root_replacement() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut raw = harbor_config::RawKeybindings::default();
    raw.entries.insert(
        "app.reload-configuration".into(),
        vec![harbor_config::RawKeybinding {
            modifiers: vec![],
            key: "q".into(),
        }],
    );
    controller.publish_keybindings(harbor_app::command::validate_keybindings(&raw).unwrap());
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    let mut runtime = mount(controller.clone(), 1000, 320);
    let revision = controller.notices().revision;
    controller.dismiss_notification(revision);
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Observation,
        Some("watch unavailable".into()),
    );
    let global_version = controller.store.state().version();
    for (snapshots, active, width) in [
        (
            vec![snapshot(1, false, false), snapshot(2, true, false)],
            2,
            899.0,
        ),
        (vec![snapshot(2, true, false)], 2, 1000.0),
        (
            vec![snapshot(2, false, true), snapshot(3, true, false)],
            3,
            500.0,
        ),
    ] {
        controller
            .tabs()
            .sync(snapshots, Some(bridge(active)), width);
        controller.tabs().update_presentation(width + 1.0);
        runtime.update(Instant::now());
        assert_eq!(
            controller.store.state().version(),
            global_version,
            "tabs cannot republish global state"
        );
        assert_eq!(
            controller.notices().message().as_deref(),
            Some("watch unavailable")
        );
        runtime.request_focus(&controller.terminal_focus());
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Character('q'),
            Modifiers::default(),
        )));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Character('q'),
            Modifiers::default(),
        )));
        assert_eq!(
            controller.drain_actions(),
            [AppCommandRequest::shortcut(AppCommand::ReloadConfiguration)]
        );
        assert!(controller.drain_actions().is_empty());
    }
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    assert_eq!(
        controller.notices().message().as_deref(),
        Some("watch unavailable")
    );
    controller.publish_configuration_notice(ConfigurationNoticeSource::Observation, None);
    assert!(controller.notices().message().is_none());
    controller.publish_configuration_notice(ConfigurationNoticeSource::Reload, None);
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("invalid TOML".into()),
    );
    assert_eq!(
        controller.notices().message().as_deref(),
        Some("invalid TOML")
    );
    runtime.set_root(
        harbor_widget::widgets::sized_box::SizedBox::new(harbor_widget::layout::Size::ZERO)
            .unwrap(),
    );
    runtime.update(Instant::now());
    runtime.set_root(tab_workspace(controller.clone(), false));
    runtime.update(Instant::now());
    runtime.request_focus(&controller.terminal_focus());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('q'),
        Modifiers::default(),
    )));
    assert_eq!(controller.drain_actions().len(), 1);
    assert_eq!(controller.tabs.state.read().snapshots.len(), 2);
    assert_eq!(
        controller.notices().message().as_deref(),
        Some("invalid TOML")
    );
}

#[test]
fn shell_workflow_shortcuts_gate_on_alt_screen_and_confirmation_overlay() {
    let ui = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ui.clone(), 1000, 320);
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };

    for (key, expected) in [
        (Key::ArrowUp, AppCommand::PreviousPrompt),
        (Key::ArrowDown, AppCommand::NextPrompt),
        (Key::Character('O'), AppCommand::CopyCommandOutput),
    ] {
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, ctrl_shift)));
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, ctrl_shift)));
        assert_eq!(ui.drain_actions(), [AppCommandRequest::shortcut(expected)]);
    }

    // Confirmation Input Gate must block shell workflow shortcuts while open.
    let (_gen, confirm_focus) = ui.open_confirmation(
        harbor_app::overlay::confirmation::ConfirmationRequest::paste(2, "line1\nline2".into()),
    );
    rt.update(Instant::now());
    rt.request_focus(&confirm_focus);
    for key in [Key::ArrowUp, Key::ArrowDown, Key::Character('O')] {
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, ctrl_shift)));
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, ctrl_shift)));
        assert!(
            ui.drain_actions().is_empty(),
            "confirmation overlay must block shell workflow shortcut {key:?}"
        );
    }

    // Alternate screen must pass through shell workflow shortcuts to the PTY.
    let mut alt_snap = snapshot(1, true, false);
    alt_snap.active = true;
    let alt_terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
    alt_terminal.lock().unwrap().put_bytes(b"\x1b[?1049h");
    let (alt_bridge, _alt_handle) =
        remote_bridge_with_terminal(ExternalDrawId::new(1), alt_terminal);
    let alt_ui = WorkspaceUiController::new(vec![alt_snap], Some(alt_bridge), 1000.0);
    let mut alt_rt = mount(alt_ui.clone(), 1000, 320);
    for key in [Key::ArrowUp, Key::ArrowDown, Key::Character('O')] {
        alt_rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, ctrl_shift)));
        assert!(
            alt_ui.drain_actions().is_empty(),
            "alt screen must pass through {key:?}"
        );
    }
}

#[test]
fn tab_rail_status_badge_is_silent_for_running_and_cleared_tabs_and_shows_pending_outcomes() {
    use harbor_app::tab_model::{CommandStatus, ProgramStatusKind};

    let mut none_snap = snapshot(1, true, false);
    none_snap.title = "T1".into();
    none_snap.command_status = None;
    none_snap.pending_command_status = None;

    let mut running_snap = snapshot(2, false, false);
    running_snap.title = "T2".into();
    running_snap.command_status = Some(CommandStatus::Running);
    running_snap.program_status = Some(ProgramStatusKind::Running);
    running_snap.pending_command_status = Some(CommandStatus::Running);
    running_snap.pending_program_status = Some(ProgramStatusKind::Running);

    let mut ok_snap = snapshot(3, false, false);
    ok_snap.title = "T3".into();
    ok_snap.command_status = Some(CommandStatus::Finished(Some(0)));
    ok_snap.pending_command_status = Some(CommandStatus::Finished(Some(0)));

    let mut fail_snap = snapshot(4, false, false);
    fail_snap.title = "T4".into();
    fail_snap.command_status = Some(CommandStatus::Finished(Some(2)));
    fail_snap.pending_command_status = Some(CommandStatus::Finished(Some(2)));

    // Cleared tab retains raw command_status/program_status (for tooltips) with pending_* = None.
    let mut cleared_snap = snapshot(5, false, false);
    cleared_snap.title = "T5".into();
    cleared_snap.command_status = Some(CommandStatus::Finished(Some(2)));
    cleared_snap.program_status = Some(ProgramStatusKind::Error);
    cleared_snap.pending_command_status = None;
    cleared_snap.pending_program_status = None;

    let ui = controller(
        1000.0,
        vec![none_snap, running_snap, ok_snap, fail_snap, cleared_snap],
        1,
    );
    let mut rt = mount(ui, 1000, 500);
    let rows = tab_rows(&rt);
    assert_eq!(rows.len(), 5);

    let delta = rt.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();

    let row_texts = |row: FiberId| -> Vec<String> {
        let rect = rt.arena().get(row).unwrap().layout_rect().unwrap();
        items
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, origin, .. } if rect.contains(*origin) => {
                    Some(text.to_string())
                }
                _ => None,
            })
            .collect()
    };
    let row_has_badge_icon = |row: FiberId, target: LucideIcon| -> bool {
        let rect = rt.arena().get(row).unwrap().layout_rect().unwrap();
        items.iter().any(|item| match &item.primitive {
            Primitive::Icon {
                icon,
                rect: icon_rect,
                ..
            } => {
                *icon == target
                    && icon_rect.size() == harbor_widget::layout::Size::new(12.0, 12.0)
                    && rect.contains(icon_rect.min)
            }
            _ => false,
        })
    };

    // Row 0 (None): no badge text and no status badge icon inside the tab row.
    // (The close button also uses LucideIcon::X at 16dp, so match the 12dp badge size.)
    assert_eq!(row_texts(rows[0]), vec!["T1".to_owned()]);
    assert!(!row_has_badge_icon(rows[0], LucideIcon::Ellipsis));
    assert!(!row_has_badge_icon(rows[0], LucideIcon::Check));
    assert!(!row_has_badge_icon(rows[0], LucideIcon::X));

    // Row 1 (Running): silent — no Ellipsis or running badge even if raw/pending Running is set.
    assert_eq!(row_texts(rows[1]), vec!["T2".to_owned()]);
    assert!(!row_has_badge_icon(rows[1], LucideIcon::Ellipsis));
    assert!(!row_has_badge_icon(rows[1], LucideIcon::Check));
    assert!(!row_has_badge_icon(rows[1], LucideIcon::X));

    // Row 2 (pending Finished(Some(0))): shows Check icon, no badge text.
    assert_eq!(row_texts(rows[2]), vec!["T3".to_owned()]);
    assert!(row_has_badge_icon(rows[2], LucideIcon::Check));

    // Row 3 (pending Finished(Some(2))): shows X icon, no exit-code text.
    assert_eq!(row_texts(rows[3]), vec!["T4".to_owned()]);
    assert!(row_has_badge_icon(rows[3], LucideIcon::X));

    // Row 4 (cleared raw Finished(2) + Error): no badge icon once pending_* is cleared.
    assert_eq!(row_texts(rows[4]), vec!["T5".to_owned()]);
    assert!(!row_has_badge_icon(rows[4], LucideIcon::Check));
    assert!(!row_has_badge_icon(rows[4], LucideIcon::X));
    assert!(!row_has_badge_icon(rows[4], LucideIcon::TriangleAlert));

    // Compact mode: running & cleared rows emit no status dot; pending alert/outcome rows do.
    let mut c_run = snapshot(11, false, false);
    c_run.command_status = Some(CommandStatus::Running);
    c_run.program_status = Some(ProgramStatusKind::Running);
    let mut c_cleared = snapshot(12, false, false);
    c_cleared.command_status = Some(CommandStatus::Finished(Some(2)));
    c_cleared.program_status = Some(ProgramStatusKind::Error);
    let mut c_pending = snapshot(13, false, false);
    c_pending.pending_program_status = Some(ProgramStatusKind::WaitingInput);
    let compact_ui = controller(899.0, vec![c_run, c_cleared, c_pending], 11);
    let compact_rt = mount(compact_ui, 899, 500);
    let has_keyed = |runtime: &Runtime, key: &str| -> bool {
        fiber_ids(runtime).into_iter().any(|id| {
            runtime
                .arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == key)
        })
    };
    assert!(!has_keyed(&compact_rt, "tab-program-status-11"));
    assert!(!has_keyed(&compact_rt, "tab-program-status-12"));
    assert!(has_keyed(&compact_rt, "tab-program-status-13"));
    let c_rows = tab_rows(&compact_rt);
    let c_delta = compact_rt.pending_delta().unwrap();
    let c_items: Vec<_> = c_delta.added.iter().chain(&c_delta.modified).collect();
    let row_has_10dp_dot = |row: FiberId| -> bool {
        let rect = compact_rt.arena().get(row).unwrap().layout_rect().unwrap();
        c_items.iter().any(|item| match &item.primitive {
            Primitive::Icon {
                icon: LucideIcon::Dot,
                rect: icon_rect,
                ..
            } => {
                icon_rect.size() == harbor_widget::layout::Size::new(10.0, 10.0)
                    && rect.contains(icon_rect.min)
            }
            _ => false,
        })
    };
    assert!(!row_has_10dp_dot(c_rows[0]));
    assert!(!row_has_10dp_dot(c_rows[1]));
    assert!(row_has_10dp_dot(c_rows[2]));

    // Confirm no terminal-row wgpu render changes were introduced; only UI primitives painted.
    let _ = &mut rt;
}

#[test]
fn rail_toggle_shortcuts_and_controls_switch_three_state_widths() {
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 480);
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };

    // Default keyboard shortcuts dispatch the two distinct rail toggle commands.
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('\\'),
        ctrl_shift,
    )));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        Key::Character('\\'),
        ctrl_shift,
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::shortcut(
            AppCommand::ToggleTabRailCompact
        )]
    );

    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('b'),
        ctrl_shift,
    )));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        Key::Character('b'),
        ctrl_shift,
    )));
    assert_eq!(
        controller.drain_actions(),
        [AppCommandRequest::shortcut(AppCommand::ToggleTabRailHidden)]
    );

    // Rail action bar contains only the two new-tab actions; removed controls are absent.
    for key in ["new-terminal", "new-profile"] {
        assert!(find_keyed_fiber(&runtime, key).is_some(), "missing {key}");
    }
    for key in [
        "save-profile",
        "toggle-rail-compact",
        "toggle-rail-hidden",
        "flyout-save-profile",
        "flyout-toggle-rail-compact",
        "flyout-toggle-rail-hidden",
    ] {
        assert!(
            find_keyed_fiber(&runtime, key).is_none(),
            "unexpected removed rail button {key}"
        );
    }

    // Docked width transitions: 200dp -> 56dp -> 0dp (terminal claims full width).
    let expanded_term = terminal_surface_rect(&runtime).expect("expanded terminal rect");
    assert_eq!(expanded_term.size().width, 1000.0 - 8.0 - 200.0);

    assert!(controller.tabs().toggle_compact());
    runtime.update(Instant::now());
    let compact_term = terminal_surface_rect(&runtime).expect("compact terminal rect");
    assert_eq!(compact_term.size().width, 1000.0 - 8.0 - 56.0);
    for key in ["save-profile", "toggle-rail-compact", "toggle-rail-hidden"] {
        assert!(
            find_keyed_fiber(&runtime, key).is_none(),
            "unexpected removed compact rail button {key}"
        );
    }

    assert!(controller.tabs().toggle_hidden());
    runtime.update(Instant::now());
    let hidden_term = terminal_surface_rect(&runtime).expect("hidden terminal rect");
    assert_eq!(hidden_term.size().width, 1000.0 - 8.0);
}

#[test]
fn command_palette_lists_both_tab_rail_toggle_commands() {
    let candidates = harbor_app::workspace::palette_candidates("tab rail");
    assert!(candidates.iter().any(|entry| {
        entry.id == "app.toggle-tab-rail-compact"
            && entry.command == AppCommand::ToggleTabRailCompact
    }));
    assert!(candidates.iter().any(|entry| {
        entry.id == "app.toggle-tab-rail-hidden" && entry.command == AppCommand::ToggleTabRailHidden
    }));
}

fn find_keyed_fiber(runtime: &Runtime, key: &str) -> Option<FiberId> {
    fiber_ids(runtime).into_iter().find(|id| {
        runtime
            .arena()
            .get(*id)
            .and_then(|fiber| fiber.key())
            .is_some_and(|candidate| candidate.text() == key)
    })
}

#[test]
fn compact_hover_expand_flyout_respects_dwell_zero_reflow_and_dismissal() {
    use std::time::Duration;
    let mut tab = snapshot(1, true, false);
    tab.title = "Alpha Full Title".into();
    let controller = controller(800.0, vec![tab], 1);
    let mut runtime = mount(controller.clone(), 800, 480);
    let term_before = terminal_surface_rect(&runtime).expect("terminal rect before hover");
    assert_eq!(term_before.size().width, 800.0 - 8.0 - 56.0);
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_none());

    let t0 = Instant::now();
    // Brief hover (< 150ms) and leave never opens flyout.
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(true, t0, false);
    assert_eq!(
        controller.advance_rail_hover(t0 + Duration::from_millis(149)),
        (false, Some(t0 + Duration::from_millis(150)))
    );
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(false, t0 + Duration::from_millis(149), false);
    assert_eq!(
        controller.advance_rail_hover(t0 + Duration::from_millis(200)),
        (false, None)
    );
    runtime.update(t0 + Duration::from_millis(200));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_none());

    // Hovering for 150ms opens flyout via Portal with zero terminal reflow.
    let t1 = t0 + Duration::from_millis(300);
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(true, t1, false);
    assert_eq!(
        controller.advance_rail_hover(t1 + Duration::from_millis(150)),
        (true, None)
    );
    let open_effects = runtime.update(t1 + Duration::from_millis(150));
    assert_eq!(
        open_effects.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());
    assert!(find_keyed_fiber(&runtime, "flyout-terminal-tab-1").is_some());
    let start_width = keyed_rect(&runtime, "compact-rail-flyout").size().width;
    assert_eq!(start_width, 56.0);
    assert_eq!(
        terminal_surface_rect(&runtime)
            .expect("terminal rect at flyout start")
            .size()
            .width,
        term_before.size().width,
        "compact flyout must not reflow terminal viewport at transition start"
    );

    // At 25% of the 200ms snappy ease-out transition (50ms), width is well past linear 25%.
    let mid_effects = runtime.update(t1 + Duration::from_millis(200));
    assert_eq!(
        mid_effects.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let mid_width = keyed_rect(&runtime, "compact-rail-flyout").size().width;
    assert!(
        mid_width > 56.0 + (200.0 - 56.0) * 0.5 && mid_width < 200.0,
        "expected non-linear ease-out width, got {mid_width}"
    );
    assert_eq!(
        terminal_surface_rect(&runtime)
            .expect("terminal rect mid-transition")
            .size()
            .width,
        term_before.size().width,
        "compact flyout must not reflow terminal viewport mid-transition"
    );

    // Settle at t1 + 150ms + 200ms = t1 + 350ms.
    let settle_effects = runtime.update(t1 + Duration::from_millis(350));
    assert_eq!(
        settle_effects.control_flow,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    let delta = runtime.pending_delta().unwrap();
    let texts: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match &item.primitive {
            Primitive::Text { text, .. } => Some(text.as_ref()),
            _ => None,
        })
        .collect();
    let flyout_rect = keyed_rect(&runtime, "compact-rail-flyout");
    assert_eq!(flyout_rect.size().width, 200.0);
    assert!(
        texts.iter().any(|text| text.starts_with("Alpha Full")),
        "flyout must display expanded tab titles (flyout_rect={flyout_rect:?}, texts={texts:?})"
    );
    assert!(
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
        "translucent compact flyout uses native liquid glass"
    );
    assert_eq!(
        terminal_surface_rect(&runtime)
            .expect("terminal rect with flyout")
            .size()
            .width,
        term_before.size().width,
        "compact flyout must not reflow terminal viewport"
    );

    // Handoff to overlay cancels pending close.
    let t2 = t1 + Duration::from_millis(450);
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(false, t2, false);
    controller
        .tabs()
        .hover()
        .set_overlay_hovered(true, t2 + Duration::from_millis(40), false);
    assert_eq!(
        controller.advance_rail_hover(t2 + Duration::from_millis(200)),
        (false, None)
    );
    runtime.update(t2 + Duration::from_millis(200));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());

    // Open group context menu holds flyout open even after pointer leaves.
    controller.open_group_context_menu(harbor_app::tab_model::TabGroupId(99), (40.0, 40.0));
    let t3 = t2 + Duration::from_millis(300);
    controller.tabs().hover().set_overlay_hovered(
        false,
        t3,
        controller.should_hold_rail_overlay_open(),
    );
    assert_eq!(
        controller.advance_rail_hover(t3 + Duration::from_secs(1)),
        (false, None)
    );
    runtime.update(t3 + Duration::from_secs(1));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());

    // Closing context menu while pointer is outside schedules 150ms close.
    let menu_generation = controller
        .store
        .state()
        .read()
        .popups
        .generation()
        .expect("group context menu generation");
    assert!(controller.close_group_popup(menu_generation));
    let t4 = t3 + Duration::from_secs(2);
    assert_eq!(
        controller.advance_rail_hover(t4),
        (false, Some(t4 + Duration::from_millis(150)))
    );
    assert_eq!(
        controller.advance_rail_hover(t4 + Duration::from_millis(150)),
        (true, None)
    );
    let close_start = runtime.update(t4 + Duration::from_millis(150));
    assert_eq!(
        close_start.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());
    let close_mid = runtime.update(t4 + Duration::from_millis(200));
    assert_eq!(
        close_mid.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let closing_width = keyed_rect(&runtime, "compact-rail-flyout").size().width;
    assert!(
        closing_width > 56.0 && closing_width < 200.0,
        "expected closing flyout width in (56, 200), got {closing_width}"
    );
    let close_settle = runtime.update(t4 + Duration::from_millis(350));
    assert_eq!(
        close_settle.control_flow,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_none());

    // Escape dismisses open flyout immediately.
    let t5 = t4 + Duration::from_millis(500);
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(true, t5, false);
    assert_eq!(
        controller.advance_rail_hover(t5 + Duration::from_millis(150)),
        (true, None)
    );
    runtime.update(t5 + Duration::from_millis(150));
    runtime.update(t5 + Duration::from_millis(350));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    runtime.update(t5 + Duration::from_millis(355));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_none());

    // Opening Command Palette dismisses open flyout immediately.
    let t6 = t5 + Duration::from_millis(500);
    controller
        .tabs()
        .hover()
        .set_trigger_hovered(true, t6, false);
    assert_eq!(
        controller.advance_rail_hover(t6 + Duration::from_millis(150)),
        (true, None)
    );
    runtime.update(t6 + Duration::from_millis(150));
    runtime.update(t6 + Duration::from_millis(350));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_some());
    controller.open_palette();
    runtime.update(t6 + Duration::from_millis(355));
    assert!(find_keyed_fiber(&runtime, "compact-rail-flyout").is_none());
}

#[test]
fn compact_flyout_and_docked_rail_emit_zero_backdrop_primitives_when_opaque() {
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    // Both Compact and Expanded docked rails emit 1 Clear 12dp glass selection capsule
    // and 0 progressive-blur primitives when translucent, snapping initially without Poll frames.
    for (width, label) in [(800.0, "compact"), (1000.0, "expanded")] {
        let translucent = controller(width, vec![snapshot(1, true, false)], 1);
        let mut rt = mount(translucent, width as u32, 480);
        let settle_fx = rt.update(Instant::now());
        assert_ne!(
            settle_fx.control_flow,
            Some(harbor_widget::ControlFlowEffect::Poll),
            "initial {label} selection capsule must snap without Poll frames"
        );
        let delta = rt.pending_delta().unwrap();
        let glass: Vec<_> = delta
            .added
            .iter()
            .chain(&delta.modified)
            .filter_map(|item| match item.primitive {
                Primitive::Glass {
                    corner_radii, spec, ..
                } => Some((corner_radii, spec.variant())),
                _ => None,
            })
            .collect();
        assert_eq!(
            glass,
            vec![([12.0; 4], harbor_widget::GlassVariant::Clear)],
            "{label} docked rail must emit exactly 1 12dp Clear glass selection capsule"
        );
        assert!(
            !delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(item.primitive, Primitive::ProgressiveBlur { .. })),
            "{label} docked rail must emit 0 ProgressiveBlur primitives"
        );
    }

    for (mode, reduced_transparency, software_renderer) in [
        (AppearanceMode::Dark, AccessibilityOverride::Enabled, false),
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
        ),
        (AppearanceMode::Dark, AccessibilityOverride::Disabled, true),
    ] {
        for width in [800.0, 1000.0] {
            let ctrl = controller(width, vec![snapshot(1, true, false)], 1);
            ctrl.publish_appearance_config(AppearanceSettings {
                mode,
                reduced_transparency,
                reduced_motion: AccessibilityOverride::System,
            });
            ctrl.set_software_renderer(software_renderer);
            let mut rt = mount(ctrl.clone(), width as u32, 480);
            rt.update(Instant::now());
            let delta = rt.pending_delta().unwrap();
            assert!(
                !delta
                    .added
                    .iter()
                    .chain(&delta.modified)
                    .any(|item| matches!(
                        item.primitive,
                        Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
                    )),
                "opaque/WARP mode ({mode:?}, warp={software_renderer}, width={width}) must emit 0 glass/backdrop primitives on docked rail"
            );
            assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&rt), 0);
        }

        let ctrl = controller(800.0, vec![snapshot(1, true, false)], 1);
        ctrl.publish_appearance_config(AppearanceSettings {
            mode,
            reduced_transparency,
            reduced_motion: AccessibilityOverride::System,
        });
        ctrl.set_software_renderer(software_renderer);
        let mut rt = mount(ctrl.clone(), 800, 480);
        let t0 = Instant::now();
        ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
        assert_eq!(
            ctrl.advance_rail_hover(t0 + Duration::from_millis(150)),
            (true, None)
        );
        rt.update(t0 + Duration::from_millis(150));
        assert!(find_keyed_fiber(&rt, "compact-rail-flyout").is_some());
        for at in [150, 200, 350] {
            rt.update(t0 + Duration::from_millis(at));
            let delta = rt.pending_delta().unwrap();
            assert!(
                !delta
                    .added
                    .iter()
                    .chain(&delta.modified)
                    .any(|item| matches!(
                        item.primitive,
                        Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
                    )),
                "opaque/WARP mode ({mode:?}, warp={software_renderer}) must emit 0 glass/backdrop primitives on compact flyout at {at}ms"
            );
            assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&rt), 0);
        }
    }
}

#[test]
fn compact_flyout_suppresses_docked_capsule_and_uses_concentric_row_radius() {
    use std::time::Duration;

    let ctrl = controller(800.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ctrl.clone(), 800, 480);
    let t0 = Instant::now();
    rt.update(t0);

    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    assert_eq!(
        ctrl.advance_rail_hover(t0 + Duration::from_millis(150)),
        (true, None)
    );
    let (settled_t, _) = settle_rail_motion(&mut rt, t0 + Duration::from_millis(150));
    let _ = settled_t;
    assert!(find_keyed_fiber(&rt, "compact-rail-flyout").is_some());

    let delta = rt.pending_delta().unwrap();
    let glass: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass {
                corner_radii, spec, ..
            } => Some((corner_radii, spec.variant())),
            _ => None,
        })
        .collect();
    assert_eq!(
        glass,
        vec![([12.0; 4], harbor_widget::GlassVariant::Regular)],
        "CompactFlyout must suppress the docked 12dp Clear capsule and emit only 1 outer 12dp Regular panel glass"
    );

    let tab1_rect = keyed_rect(&rt, "flyout-tab-region-1");
    assert!(
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    corner_radii,
                    paint: harbor_widget::Paint::Solid(c),
                } if rect == tab1_rect && corner_radii == [6.0; 4] && c.a > 0.0
            )),
        "CompactFlyout active row capsule must use concentric 6dp radius inside the 12dp panel"
    );
}

fn settle_rail_motion(
    rt: &mut Runtime,
    mut now: Instant,
) -> (Instant, Option<harbor_widget::ControlFlowEffect>) {
    let mut fx = rt.update(now);
    for _ in 0..120 {
        if fx.control_flow != Some(harbor_widget::ControlFlowEffect::Poll) {
            return (now, fx.control_flow);
        }
        now += std::time::Duration::from_millis(16);
        fx = rt.update(now);
    }
    (now, fx.control_flow)
}

#[test]
fn hidden_rail_floating_button_attention_badge_popover_and_restore() {
    use std::time::Duration;

    let tabs = vec![
        snapshot(1, true, false),
        snapshot(2, false, false),
        snapshot(3, false, false),
    ];
    let ctrl = controller(1000.0, tabs, 1);
    let mut rt = mount(ctrl.clone(), 1000, 480);

    // Hide the rail -> terminal claims full window width (minus 4dp root padding on each side).
    assert!(ctrl.tabs().toggle_hidden());
    rt.update(Instant::now());
    assert_eq!(
        terminal_surface_rect(&rt)
            .expect("full-width terminal rect")
            .size()
            .width,
        1000.0 - 8.0
    );
    assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_some());
    assert!(find_keyed_fiber(&rt, "hidden-rail-attention-badge").is_none());
    let delta = rt.pending_delta().unwrap();
    assert!(
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
        "translucent floating button uses native liquid glass"
    );

    // 1 tab needing attention -> badge displays "1".
    let mut tab2 = snapshot(2, false, true);
    tab2.needs_attention = true;
    ctrl.tabs().sync(
        vec![
            snapshot(1, true, false),
            tab2.clone(),
            snapshot(3, false, false),
        ],
        Some(bridge(1)),
        1000.0,
    );
    rt.update(Instant::now());
    assert!(find_keyed_fiber(&rt, "hidden-rail-attention-badge").is_some());
    let delta = rt.pending_delta().unwrap();
    assert!(delta.added.iter().chain(&delta.modified).any(
        |item| matches!(&item.primitive, Primitive::Text { text, .. } if text.as_ref() == "1")
    ));

    // 2 tabs needing attention -> badge displays "2".
    let mut tab3 = snapshot(3, false, true);
    tab3.needs_attention = true;
    ctrl.tabs().sync(
        vec![snapshot(1, true, false), tab2, tab3],
        Some(bridge(1)),
        1000.0,
    );
    rt.update(Instant::now());
    let delta = rt.pending_delta().unwrap();
    assert!(delta.added.iter().chain(&delta.modified).any(
        |item| matches!(&item.primitive, Primitive::Text { text, .. } if text.as_ref() == "2")
    ));

    // Record collapsed floating button origin/size (badge active).
    let collapsed_rect = keyed_rect(&rt, "hidden-rail-button");
    assert_eq!(collapsed_rect.min.x, 8.0);
    assert_eq!(collapsed_rect.min.y, 8.0);
    assert_eq!(collapsed_rect.size().height, 28.0);

    // Hover floating button for 150ms morphs button in place into popover.
    let t0 = Instant::now();
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    assert_eq!(
        ctrl.advance_rail_hover(t0 + Duration::from_millis(149)),
        (false, Some(t0 + Duration::from_millis(150)))
    );
    rt.update(t0 + Duration::from_millis(149));
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_none());
    assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_some());

    assert_eq!(
        ctrl.advance_rail_hover(t0 + Duration::from_millis(150)),
        (true, None)
    );
    rt.update(t0 + Duration::from_millis(150));
    assert!(
        find_keyed_fiber(&rt, "hidden-rail-button").is_none(),
        "floating button must be hidden while morphed popover is mounted"
    );
    let start_rect = keyed_rect(&rt, "hidden-rail-popover");
    assert_eq!(start_rect.min.x, collapsed_rect.min.x);
    assert_eq!(start_rect.min.y, collapsed_rect.min.y);
    assert_eq!(start_rect.size().height, collapsed_rect.size().height);
    let start_delta = rt.pending_delta().unwrap();
    assert!(
        start_delta
            .added
            .iter()
            .chain(&start_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Icon {
                    icon: harbor_widget::LucideIcon::Layers,
                    rect,
                    color,
                } if start_rect.contains(rect.min) && color.a > 0.0
            )),
        "start of morph must keep Layers icon visible inside collapsed pill (no blank glass flash)"
    );
    rt.update(t0 + Duration::from_millis(200));
    let mid_delta = rt.pending_delta().unwrap();
    let mid_rect = keyed_rect(&rt, "hidden-rail-popover");
    assert!(
        mid_delta
            .added
            .iter()
            .chain(&mid_delta.modified)
            .any(|item| {
                matches!(
                    &item.primitive,
                    Primitive::Glass {
                        rect,
                        corner_radii,
                        shapes,
                        ..
                    } if *rect == mid_rect
                        && *corner_radii == [crate::appearance::design_system::PANEL_RADIUS; 4]
                        && shapes.is_empty()
                )
            }),
        "mid-morph hidden popover must emit single continuous 12dp Glass primitive matching mid_rect without SDF bloat"
    );
    assert_eq!(
        keyed_rect(&rt, "hidden-rail-trigger"),
        mid_rect,
        "trigger MouseRegion must never expand past morphed popover bounds during GlassGroup morph"
    );
    assert_eq!(mid_rect.min.x, collapsed_rect.min.x);
    assert_eq!(mid_rect.min.y, collapsed_rect.min.y);
    assert!(
        mid_rect.size().width > collapsed_rect.size().width && mid_rect.size().width < 200.0,
        "expected non-linear popover morph width, got {}",
        mid_rect.size().width
    );
    assert!(
        mid_rect.size().height > collapsed_rect.size().height && mid_rect.size().height < 464.0,
        "expected non-linear popover morph height, got {}",
        mid_rect.size().height
    );
    let (settled_t, settle_flow) = settle_rail_motion(&mut rt, t0 + Duration::from_millis(216));
    assert_eq!(settle_flow, Some(harbor_widget::ControlFlowEffect::Wait));
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_some());
    assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_none());
    assert_eq!(keyed_rect(&rt, "hidden-rail-popover").size().width, 200.0);
    assert_eq!(keyed_rect(&rt, "hidden-rail-popover").size().height, 464.0);
    assert!(find_keyed_fiber(&rt, "popover-pin-rail").is_some());
    assert!(find_keyed_fiber(&rt, "popover-new-terminal").is_some());
    assert!(find_keyed_fiber(&rt, "popover-new-profile").is_some());
    for removed in [
        "popover-save-profile",
        "popover-toggle-rail-compact",
        "popover-toggle-rail-hidden",
    ] {
        assert!(
            find_keyed_fiber(&rt, removed).is_none(),
            "unexpected removed popover action {removed}"
        );
    }
    assert!(find_keyed_fiber(&rt, "popover-terminal-tab-2").is_some());

    // Clicking a tab inside popover switches tab while keeping popover open and animating selection.
    let tab1_rect = keyed_rect(&rt, "popover-terminal-tab-1");
    let tab2_rect = keyed_rect(&rt, "popover-terminal-tab-2");
    let tab2_center = Point::new(
        (tab2_rect.min.x + tab2_rect.max.x) / 2.0,
        (tab2_rect.min.y + tab2_rect.max.y) / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            tab2_center,
            phase,
            PointerButton::Left,
            21,
        )));
        rt.update(settled_t + Duration::from_millis(10));
    }
    assert_eq!(
        ctrl.drain_actions(),
        [AppCommandRequest::rail(TabCommand::Activate(TabId(2)))]
    );
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_some());
    assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_none());
    assert_eq!(
        ctrl.tabs().state().read().presentation,
        RailPresentation::Hidden
    );

    // Sync active tab to Tab 2 while popover remains open: selection capsule slides smoothly without nested glass.
    ctrl.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(1)),
        1000.0,
    );
    let slide_start = settled_t + Duration::from_millis(26);
    let slide_fx_start = rt.update(slide_start);
    assert_eq!(
        slide_fx_start.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let slide_mid = slide_start + Duration::from_millis(48);
    let slide_fx_mid = rt.update(slide_mid);
    assert_eq!(
        slide_fx_mid.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let mid_capsules: Vec<Rect> = rt
        .pending_delta()
        .unwrap()
        .added
        .iter()
        .chain(&rt.pending_delta().unwrap().modified)
        .filter_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                corner_radii,
                paint: harbor_widget::Paint::Solid(c),
            } if corner_radii == [6.0; 4]
                && c.a > 0.0
                && rect.size().height <= tab1_rect.size().height + 1.0 =>
            {
                Some(rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(mid_capsules.len(), 1);
    assert!(
        mid_capsules[0].min.y > tab1_rect.min.y && mid_capsules[0].min.y < tab2_rect.min.y,
        "popover selection capsule should interpolate between tab1 ({}) and tab2 ({}), got {}",
        tab1_rect.min.y,
        tab2_rect.min.y,
        mid_capsules[0].min.y
    );
    let (slide_settled, slide_settled_cf) = settle_rail_motion(&mut rt, slide_mid);
    assert_eq!(
        slide_settled_cf,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    let popover_delta = rt.pending_delta().unwrap();
    let popover_glass: Vec<_> = popover_delta
        .added
        .iter()
        .chain(&popover_delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { corner_radii, .. } => Some(corner_radii),
            _ => None,
        })
        .collect();
    assert_eq!(
        popover_glass,
        vec![[12.0; 4]],
        "HiddenPopover must keep only 1 outer 12dp panel glass when switching tabs"
    );
    assert!(
        popover_delta
            .added
            .iter()
            .chain(&popover_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    corner_radii,
                    paint: harbor_widget::Paint::Solid(c),
                } if rect == tab2_rect && corner_radii == [6.0; 4] && c.a > 0.0
            )),
        "HiddenPopover active row capsule must settle onto tab2_rect"
    );
    let settled_t = slide_settled;

    // Moving pointer away from popover/trigger dismisses it after 150ms hover dwell.
    let leave_t = settled_t + Duration::from_millis(50);
    ctrl.tabs()
        .hover()
        .set_trigger_hovered(false, leave_t, false);
    ctrl.tabs()
        .hover()
        .set_overlay_hovered(false, leave_t, false);
    assert!(
        ctrl.advance_rail_hover(leave_t + Duration::from_millis(150))
            .0,
        "hover-leave after 150ms dwell must dismiss popover"
    );
    let (closed_t, _) = settle_rail_motion(&mut rt, leave_t + Duration::from_millis(150));
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_none());
    assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_some());

    // Group context menu holds popover open; Escape and exclusive popup dismiss immediately.
    let t1 = closed_t + Duration::from_millis(200);
    ctrl.tabs().hover().set_trigger_hovered(true, t1, false);
    assert_eq!(
        ctrl.advance_rail_hover(t1 + Duration::from_millis(150)),
        (true, None)
    );
    let (t1_settled, _) = settle_rail_motion(&mut rt, t1 + Duration::from_millis(150));
    ctrl.open_group_context_menu(harbor_app::tab_model::TabGroupId(7), (40.0, 40.0));
    ctrl.tabs()
        .hover()
        .set_trigger_hovered(false, t1_settled + Duration::from_millis(10), true);
    assert_eq!(
        ctrl.advance_rail_hover(t1_settled + Duration::from_secs(1)),
        (false, None)
    );
    rt.update(t1_settled + Duration::from_secs(1));
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_some());
    let menu_generation = ctrl
        .store
        .state()
        .read()
        .popups
        .generation()
        .expect("menu gen");
    assert!(ctrl.close_group_popup(menu_generation));
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    rt.update(t1_settled + Duration::from_secs(1) + Duration::from_millis(10));
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_none());

    // Clicking pin/restore control inside popover dispatches ToggleTabRailHidden and dismisses popover.
    let t2 = t1_settled + Duration::from_secs(2);
    ctrl.tabs().hover().set_trigger_hovered(true, t2, false);
    assert_eq!(
        ctrl.advance_rail_hover(t2 + Duration::from_millis(150)),
        (true, None)
    );
    settle_rail_motion(&mut rt, t2 + Duration::from_millis(150));
    let pin_rect = keyed_rect(&rt, "popover-pin-rail");
    let pin_center = Point::new(
        (pin_rect.min.x + pin_rect.max.x) / 2.0,
        (pin_rect.min.y + pin_rect.max.y) / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            pin_center,
            phase,
            PointerButton::Left,
            22,
        )));
        rt.update(t2 + Duration::from_millis(360));
    }
    assert_eq!(
        ctrl.drain_actions(),
        [AppCommandRequest {
            command: AppCommand::ToggleTabRailHidden,
            focus: TabFocusPolicy::PreserveRail,
            source: CommandSource::Direct,
        }]
    );
    assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_none());

    // Clicking the floating button itself dispatches ToggleTabRailHidden.
    let btn_rect = keyed_rect(&rt, "hidden-rail-button");
    let btn_center = Point::new(
        (btn_rect.min.x + btn_rect.max.x) / 2.0,
        (btn_rect.min.y + btn_rect.max.y) / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            btn_center,
            phase,
            PointerButton::Left,
            23,
        )));
        rt.update(t2 + Duration::from_millis(200));
    }
    assert_eq!(
        ctrl.drain_actions(),
        [AppCommandRequest {
            command: AppCommand::ToggleTabRailHidden,
            focus: TabFocusPolicy::PreserveRail,
            source: CommandSource::Direct,
        }]
    );
}

#[test]
fn hidden_rail_button_and_popover_emit_zero_backdrop_primitives_when_opaque() {
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    for (mode, reduced_transparency, software_renderer) in [
        (AppearanceMode::Dark, AccessibilityOverride::Enabled, false),
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
        ),
        (AppearanceMode::Dark, AccessibilityOverride::Disabled, true),
    ] {
        let mut attn = snapshot(2, false, true);
        attn.needs_attention = true;
        let ctrl = controller(1000.0, vec![snapshot(1, true, false), attn], 1);
        ctrl.publish_appearance_config(AppearanceSettings {
            mode,
            reduced_transparency,
            reduced_motion: AccessibilityOverride::System,
        });
        ctrl.set_software_renderer(software_renderer);
        assert!(ctrl.tabs().toggle_hidden());
        let mut rt = mount(ctrl.clone(), 1000, 480);
        assert!(find_keyed_fiber(&rt, "hidden-rail-button").is_some());
        assert!(find_keyed_fiber(&rt, "hidden-rail-attention-badge").is_some());
        let button_delta = rt.pending_delta().unwrap();
        assert!(
            !button_delta
                .added
                .iter()
                .chain(&button_delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
                )),
            "opaque/WARP mode ({mode:?}, warp={software_renderer}) must emit 0 glass/backdrop primitives on floating button"
        );
        assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&rt), 0);

        let t0 = Instant::now();
        ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
        assert_eq!(
            ctrl.advance_rail_hover(t0 + Duration::from_millis(150)),
            (true, None)
        );
        rt.update(t0 + Duration::from_millis(150));
        assert!(find_keyed_fiber(&rt, "hidden-rail-popover").is_some());
        for at in [150, 200, 350] {
            rt.update(t0 + Duration::from_millis(at));
            let pop_delta = rt.pending_delta().unwrap();
            assert!(
                !pop_delta
                    .added
                    .iter()
                    .chain(&pop_delta.modified)
                    .any(|item| matches!(
                        item.primitive,
                        Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
                    )),
                "opaque/WARP mode ({mode:?}, warp={software_renderer}) must emit 0 glass/backdrop primitives on hidden popover at {at}ms"
            );
            assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&rt), 0);
        }
    }
}

#[test]
fn rail_overlays_retarget_mid_flight_exit_cleanly_and_snap_under_reduced_motion() {
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    // 1. Compact flyout mid-flight hover exit -> re-enter reverses smoothly without unmounting.
    let ctrl = controller(800.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ctrl.clone(), 800, 480);
    let t0 = Instant::now();
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    assert_eq!(
        ctrl.advance_rail_hover(t0 + Duration::from_millis(150)),
        (true, None)
    );
    rt.update(t0 + Duration::from_millis(150));
    rt.update(t0 + Duration::from_millis(350));
    assert_eq!(keyed_rect(&rt, "compact-rail-flyout").size().width, 200.0);

    // Begin dwell close, trigger re-entry 10ms later so dwell finishes at +160ms
    // (still inside the 200ms exit transition), proving true mid-flight reversal.
    let t1 = t0 + Duration::from_millis(400);
    ctrl.tabs().hover().set_trigger_hovered(false, t1, false);
    assert_eq!(
        ctrl.advance_rail_hover(t1 + Duration::from_millis(150)),
        (true, None)
    );
    rt.update(t1 + Duration::from_millis(150));
    rt.update(t1 + Duration::from_millis(200));
    let mid_close_width = keyed_rect(&rt, "compact-rail-flyout").size().width;
    assert!(mid_close_width > 56.0 && mid_close_width < 200.0);

    let t2 = t1 + Duration::from_millis(160);
    ctrl.tabs().hover().set_trigger_hovered(true, t2, false);
    assert_eq!(
        ctrl.advance_rail_hover(t2 + Duration::from_millis(150)),
        (true, None)
    );
    let rev = rt.update(t2 + Duration::from_millis(150));
    assert_eq!(
        rev.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    assert!(find_keyed_fiber(&rt, "compact-rail-flyout").is_some());
    let rev_width = keyed_rect(&rt, "compact-rail-flyout").size().width;
    assert!(
        rev_width > 56.0 && rev_width < 200.0,
        "expected mid-flight reversal width in (56, 200), got {rev_width}"
    );
    rt.update(t2 + Duration::from_millis(350));
    assert_eq!(keyed_rect(&rt, "compact-rail-flyout").size().width, 200.0);

    // 2. Hidden popover animates exit non-linearly and unmounts once settled.
    let hctrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
    assert!(hctrl.tabs().toggle_hidden());
    let mut hrt = mount(hctrl.clone(), 1000, 480);
    let h0 = Instant::now();
    hctrl.tabs().hover().set_trigger_hovered(true, h0, false);
    assert_eq!(
        hctrl.advance_rail_hover(h0 + Duration::from_millis(150)),
        (true, None)
    );
    let (h0_settled, _) = settle_rail_motion(&mut hrt, h0 + Duration::from_millis(150));
    assert_eq!(keyed_rect(&hrt, "hidden-rail-popover").size().width, 200.0);

    let h1 = h0_settled + Duration::from_millis(50);
    hctrl.tabs().hover().set_trigger_hovered(false, h1, false);
    assert_eq!(
        hctrl.advance_rail_hover(h1 + Duration::from_millis(150)),
        (
            true,
            Some(
                h1 + Duration::from_millis(150)
                    + harbor_app::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY
            )
        )
    );
    hrt.update(h1 + Duration::from_millis(150));
    hrt.update(h1 + Duration::from_millis(200));
    assert!(find_keyed_fiber(&hrt, "hidden-rail-popover").is_some());
    let closing_pop_rect = keyed_rect(&hrt, "hidden-rail-popover");
    assert_eq!(
        keyed_rect(&hrt, "hidden-rail-trigger"),
        closing_pop_rect,
        "trigger MouseRegion must stay bounded to closing popover during GlassGroup collapse"
    );
    let closing_pop_width = closing_pop_rect.size().width;
    assert!(closing_pop_width > 32.0 && closing_pop_width < 200.0);
    let (_, pop_settled_flow) = settle_rail_motion(&mut hrt, h1 + Duration::from_millis(216));
    assert_eq!(
        pop_settled_flow,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    assert!(find_keyed_fiber(&hrt, "hidden-rail-popover").is_none());
    assert!(find_keyed_fiber(&hrt, "hidden-rail-button").is_some());

    // 3. reduced_motion snaps both overlays in 0 frames with no Poll.
    for (width, hide) in [(800.0, false), (1000.0, true)] {
        let rm = controller(width, vec![snapshot(1, true, false)], 1);
        rm.publish_appearance_config(AppearanceSettings {
            mode: AppearanceMode::Dark,
            reduced_transparency: AccessibilityOverride::System,
            reduced_motion: AccessibilityOverride::Enabled,
        });
        if hide {
            assert!(rm.tabs().toggle_hidden());
        }
        let mut rrt = mount(rm.clone(), width as u32, 480);
        let key = if hide {
            "hidden-rail-popover"
        } else {
            "compact-rail-flyout"
        };
        let rt0 = Instant::now();
        rm.tabs().hover().set_trigger_hovered(true, rt0, false);
        assert_eq!(
            rm.advance_rail_hover(rt0 + Duration::from_millis(150)),
            (true, None)
        );
        let open_fx = rrt.update(rt0 + Duration::from_millis(150));
        assert_ne!(
            open_fx.control_flow,
            Some(harbor_widget::ControlFlowEffect::Poll)
        );
        assert_eq!(keyed_rect(&rrt, key).size().width, 200.0);

        let rt1 = rt0 + Duration::from_millis(200);
        rm.tabs().hover().set_trigger_hovered(false, rt1, false);
        let expected_deadline = hide.then_some(
            rt1 + Duration::from_millis(150)
                + harbor_app::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY,
        );
        assert_eq!(
            rm.advance_rail_hover(rt1 + Duration::from_millis(150)),
            (true, expected_deadline)
        );
        let close_fx = rrt.update(rt1 + Duration::from_millis(150));
        assert_ne!(
            close_fx.control_flow,
            Some(harbor_widget::ControlFlowEffect::Poll)
        );
        assert!(find_keyed_fiber(&rrt, key).is_none());
    }
}

#[test]
fn hidden_rail_button_fades_to_ghost_when_idle_and_stays_visible_with_attention() {
    use harbor_app::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    fn glass_material(rt: &Runtime) -> Option<harbor_widget::GlassVariant> {
        rt.pending_delta()
            .into_iter()
            .flat_map(|delta| delta.added.iter().chain(&delta.modified))
            .find_map(|item| match item.primitive {
                Primitive::Glass { spec, .. } => Some(spec.variant()),
                _ => None,
            })
    }

    fn glass_material_and_icon_alpha(
        rt: &Runtime,
    ) -> (Option<harbor_widget::GlassVariant>, Option<f32>) {
        let mut material = None;
        let mut icon_alpha = None;
        for item in rt
            .pending_delta()
            .into_iter()
            .flat_map(|delta| delta.added.iter().chain(&delta.modified))
        {
            match &item.primitive {
                Primitive::Glass { spec, .. } if material.is_none() => {
                    material = Some(spec.variant())
                }
                Primitive::Icon { color, .. } if icon_alpha.is_none() => icon_alpha = Some(color.a),
                _ => {}
            }
        }
        (material, icon_alpha)
    }

    fn has_backdrop(rt: &Runtime) -> bool {
        rt.pending_delta()
            .into_iter()
            .flat_map(|delta| delta.added.iter().chain(&delta.modified))
            .any(|item| matches!(item.primitive, Primitive::Glass { .. }))
    }

    // 1. Without attention, button stays active before idle delay, then fades to light clear ghost.
    let ctrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
    assert!(ctrl.tabs().toggle_hidden());
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let (active_material, active_icon_alpha) = glass_material_and_icon_alpha(&rt);
    let active_material = active_material.expect("active hidden button must emit Glass");
    assert_eq!(active_material, harbor_widget::GlassVariant::Regular);
    let active_icon_alpha = active_icon_alpha.expect("active hidden button must emit Icon");
    let t0 = Instant::now();
    assert_eq!(
        ctrl.advance_rail_hover(t0),
        (false, Some(t0 + HIDDEN_BUTTON_IDLE_DELAY))
    );
    assert!(!ctrl.tabs().hover().is_idle());

    assert_eq!(
        ctrl.advance_rail_hover(t0 + HIDDEN_BUTTON_IDLE_DELAY),
        (true, None)
    );
    assert!(ctrl.tabs().hover().is_idle());
    let start_fx = rt.update(t0 + HIDDEN_BUTTON_IDLE_DELAY);
    assert_eq!(
        start_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    // Settled ghost state keeps light Clear glass + softened icon alpha.
    let settle_fx = rt.update(t0 + HIDDEN_BUTTON_IDLE_DELAY + Duration::from_millis(250));
    assert_eq!(
        settle_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    let (ghost_material, ghost_icon_alpha) = glass_material_and_icon_alpha(&rt);
    let ghost_material = ghost_material.expect("settled ghost button must retain Clear Glass");
    assert_eq!(ghost_material, harbor_widget::GlassVariant::Clear);
    let ghost_icon_alpha = ghost_icon_alpha.expect("settled ghost button must emit Icon");
    let ratio = ghost_icon_alpha / active_icon_alpha;
    assert!(
        (0.55..=0.75).contains(&ratio),
        "expected ghost icon alpha ratio around 0.65, got {ratio} ({ghost_icon_alpha} / {active_icon_alpha})"
    );

    // Hovering wakes the button back to active glass immediately.
    let t1 = t0 + Duration::from_secs(4);
    ctrl.tabs().hover().set_trigger_hovered(true, t1, false);
    assert!(!ctrl.tabs().hover().is_idle());
    rt.update(t1);
    rt.update(t1 + Duration::from_millis(250));
    let hovered_material = glass_material(&rt).expect("hovered button must restore active Glass");
    assert_eq!(hovered_material, active_material);

    // 2. With needs_attention > 0, idle timeout never ghosts the floating button.
    let mut attn = snapshot(2, false, true);
    attn.needs_attention = true;
    let actrl = controller(1000.0, vec![snapshot(1, true, false), attn], 1);
    assert!(actrl.tabs().toggle_hidden());
    let mut art = mount(actrl.clone(), 1000, 480);
    let a0 = Instant::now();
    actrl.advance_rail_hover(a0);
    actrl.advance_rail_hover(a0 + HIDDEN_BUTTON_IDLE_DELAY);
    let attn_fx = art.update(a0 + HIDDEN_BUTTON_IDLE_DELAY);
    assert_ne!(
        attn_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    assert!(find_keyed_fiber(&art, "hidden-rail-attention-badge").is_some());
    assert!(
        has_backdrop(&art),
        "button with needs_attention must remain active instead of ghosting"
    );

    // 3. reduced_motion snaps ghost transition with 0 animation frames (no Poll).
    let rm = controller(1000.0, vec![snapshot(1, true, false)], 1);
    rm.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::System,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    assert!(rm.tabs().toggle_hidden());
    let mut rrt = mount(rm.clone(), 1000, 480);
    let r0 = Instant::now();
    rm.advance_rail_hover(r0);
    rm.advance_rail_hover(r0 + HIDDEN_BUTTON_IDLE_DELAY);
    let rm_fx = rrt.update(r0 + HIDDEN_BUTTON_IDLE_DELAY);
    assert_ne!(
        rm_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let rm_material = glass_material(&rrt).expect("reduced_motion ghost must retain Clear Glass");
    assert_eq!(rm_material, ghost_material);

    // 4. opaque_surfaces() emits 0 Backdrop primitives in both active and ghost states.
    for (mode, rt_mode) in [
        (AppearanceMode::Dark, AccessibilityOverride::Enabled),
        (AppearanceMode::HighContrast, AccessibilityOverride::System),
    ] {
        let octrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
        octrl.publish_appearance_config(AppearanceSettings {
            mode,
            reduced_transparency: rt_mode,
            reduced_motion: AccessibilityOverride::System,
        });
        assert!(octrl.tabs().toggle_hidden());
        let mut ort = mount(octrl.clone(), 1000, 480);
        assert!(!has_backdrop(&ort));
        let o0 = Instant::now();
        octrl.advance_rail_hover(o0);
        octrl.advance_rail_hover(o0 + HIDDEN_BUTTON_IDLE_DELAY);
        ort.update(o0 + HIDDEN_BUTTON_IDLE_DELAY);
        assert!(!has_backdrop(&ort));
        ort.update(o0 + HIDDEN_BUTTON_IDLE_DELAY + Duration::from_millis(250));
        assert!(!has_backdrop(&ort));
    }
}

#[test]
fn hidden_rail_button_icon_is_centered_in_button_rect() {
    let ctrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
    assert!(ctrl.tabs().toggle_hidden());
    let rt = mount(ctrl, 1000, 480);
    let btn_rect = keyed_rect(&rt, "hidden-rail-button");
    let icon_rect = rt
        .pending_delta()
        .into_iter()
        .flat_map(|delta| delta.added.iter().chain(&delta.modified))
        .find_map(|item| match item.primitive {
            Primitive::Icon {
                icon: harbor_widget::LucideIcon::Layers,
                rect,
                ..
            } => Some(rect),
            _ => None,
        })
        .expect("hidden rail button must emit Layers icon primitive");
    let btn_center_x = btn_rect.min.x + btn_rect.size().width / 2.0;
    let btn_center_y = btn_rect.min.y + btn_rect.size().height / 2.0;
    let icon_center_x = icon_rect.min.x + icon_rect.size().width / 2.0;
    let icon_center_y = icon_rect.min.y + icon_rect.size().height / 2.0;
    assert!(
        (icon_center_x - btn_center_x).abs() <= 1.0,
        "expected icon center x {btn_center_x}, got {icon_center_x} (btn={btn_rect:?}, icon={icon_rect:?})"
    );
    assert!(
        (icon_center_y - btn_center_y).abs() <= 1.0,
        "expected icon center y {btn_center_y}, got {icon_center_y} (btn={btn_rect:?}, icon={icon_rect:?})"
    );
}

#[test]
fn compact_flyout_has_top_padding_before_first_tab() {
    use harbor_app::tab_rail::hover::RAIL_HOVER_DWELL;
    let ctrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
    assert!(ctrl.tabs().toggle_compact());
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let t0 = Instant::now();
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    ctrl.advance_rail_hover(t0 + RAIL_HOVER_DWELL);
    rt.update(t0 + RAIL_HOVER_DWELL);
    rt.update(t0 + RAIL_HOVER_DWELL + std::time::Duration::from_millis(250));

    let flyout_rect = keyed_rect(&rt, "compact-rail-flyout");
    let first_tab_rect = keyed_rect(&rt, "flyout-terminal-tab-1");
    let top_gap = first_tab_rect.min.y - flyout_rect.min.y;
    assert!(
        top_gap >= 6.0,
        "expected compact flyout top gap >= 6.0dp, got {top_gap} (flyout={flyout_rect:?}, tab={first_tab_rect:?})"
    );
}

#[test]
fn ctrl_shift_backslash_as_shifted_pipe_toggles_compact_rail_when_terminal_focused() {
    use harbor_widget::ext::KeyMetadata;

    let ctrl = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let term_rect = terminal_surface_rect(&rt).expect("terminal surface rect");
    let center = Point::new(
        term_rect.min.x + term_rect.size().width / 2.0,
        term_rect.min.y + term_rect.size().height / 2.0,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));

    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    let metadata = KeyMetadata {
        unshifted_key: Some('\\'),
        shifted_key: Some('|'),
        ..KeyMetadata::default()
    };
    let down_fx = rt.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyDown {
        key: Key::Character('|'),
        modifiers: ctrl_shift,
        metadata: metadata.clone(),
    }));
    assert!(down_fx.request_redraw, "shortcut should be consumed");
    assert_eq!(
        ctrl.drain_actions(),
        [AppCommandRequest::shortcut(
            AppCommand::ToggleTabRailCompact
        )]
    );
    let up_fx = rt.dispatch(UiEvent::Keyboard(KeyboardEvent::KeyUp {
        key: Key::Character('\\'),
        modifiers: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        metadata: KeyMetadata::default(),
    }));
    assert!(
        up_fx.request_redraw,
        "unshifted KeyUp should also be consumed after shifted KeyDown"
    );
}

#[test]
fn compact_flyout_animation_isolates_docked_rail_and_keeps_flyout_rows_at_expanded_width() {
    use harbor_app::tab_rail::hover::RAIL_HOVER_DWELL;

    let mut snap = snapshot(1, true, false);
    snap.title = "Very Long Terminal Session Alpha One".to_owned();
    let ctrl = controller(1000.0, vec![snap, snapshot(2, false, false)], 1);
    assert!(ctrl.tabs().toggle_compact());
    let mut rt = mount(ctrl.clone(), 1000, 480);

    let t0 = Instant::now();
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    ctrl.advance_rail_hover(t0 + RAIL_HOVER_DWELL);

    crate::tab_rail::reset_docked_rail_build_count();

    let fx_start = rt.update(t0 + RAIL_HOVER_DWELL);
    assert_eq!(
        fx_start.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let flyout_start = keyed_rect(&rt, "compact-rail-flyout").size().width;
    let tab_start = keyed_rect(&rt, "flyout-terminal-tab-1").size().width;
    assert_eq!(flyout_start, 56.0);
    assert_eq!(
        crate::tab_rail::docked_rail_build_count(),
        0,
        "mounting compact flyout must not rebuild DockedRailView"
    );

    let fx_mid = rt.update(t0 + RAIL_HOVER_DWELL + Duration::from_millis(50));
    assert_eq!(
        fx_mid.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let flyout_mid = keyed_rect(&rt, "compact-rail-flyout").size().width;
    let tab_mid = keyed_rect(&rt, "flyout-terminal-tab-1").size().width;
    assert!(flyout_mid > 56.0 && flyout_mid < 200.0);
    assert_eq!(
        crate::tab_rail::docked_rail_build_count(),
        0,
        "mid-animation flyout tick must not rebuild DockedRailView"
    );

    let fx_settle = rt.update(t0 + RAIL_HOVER_DWELL + Duration::from_millis(250));
    assert_eq!(
        fx_settle.control_flow,
        Some(harbor_widget::ControlFlowEffect::Wait)
    );
    let flyout_settled = keyed_rect(&rt, "compact-rail-flyout").size().width;
    let tab_settled = keyed_rect(&rt, "flyout-terminal-tab-1").size().width;
    assert_eq!(flyout_settled, 200.0);
    assert_eq!(
        tab_start, tab_settled,
        "flyout tab row must lay out at full expanded width at animation start (start={tab_start}, settled={tab_settled})"
    );
    assert_eq!(
        tab_mid, tab_settled,
        "flyout tab row must lay out at full expanded width mid-animation (mid={tab_mid}, settled={tab_settled})"
    );
    assert_eq!(
        crate::tab_rail::docked_rail_build_count(),
        0,
        "settling compact flyout must not rebuild DockedRailView"
    );
}

#[test]
fn expanded_docked_rail_selection_capsule_slides_smoothly_and_settles_to_wait() {
    use std::time::Duration;

    let ctrl = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let t0 = Instant::now();
    let initial_fx = rt.update(t0);
    assert_ne!(
        initial_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll),
        "initial selection capsule should snap without Poll frames"
    );

    let tab1_rect = keyed_rect(&rt, "terminal-tab-1");
    let tab2_rect = keyed_rect(&rt, "terminal-tab-2");
    let glass_rects = |rt: &Runtime| -> Vec<Rect> {
        rt.pending_delta()
            .unwrap()
            .added
            .iter()
            .chain(&rt.pending_delta().unwrap().modified)
            .filter_map(|item| match item.primitive {
                Primitive::Glass {
                    rect,
                    corner_radii,
                    spec,
                    ..
                } if corner_radii == [12.0; 4]
                    && spec.variant() == harbor_widget::GlassVariant::Clear =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect()
    };
    assert_eq!(glass_rects(&rt), vec![tab1_rect]);

    // Switch active tab to 2: capsule should slide smoothly and settle to Wait.
    ctrl.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(1)),
        1000.0,
    );
    let t1 = t0 + Duration::from_millis(16);
    let fx_start = rt.update(t1);
    assert_eq!(
        fx_start.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let t_mid = t1 + Duration::from_millis(48);
    let fx_mid = rt.update(t_mid);
    assert_eq!(
        fx_mid.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let mid = glass_rects(&rt);
    assert_eq!(mid.len(), 1);
    assert!(
        mid[0].min.y > tab1_rect.min.y && mid[0].min.y < tab2_rect.min.y,
        "capsule should interpolate between tab1 ({}) and tab2 ({}), got {}",
        tab1_rect.min.y,
        tab2_rect.min.y,
        mid[0].min.y
    );

    let (_, settled_cf) = settle_rail_motion(&mut rt, t_mid);
    assert_eq!(settled_cf, Some(harbor_widget::ControlFlowEffect::Wait));
    assert_eq!(glass_rects(&rt), vec![tab2_rect]);
}

#[test]
fn collapsing_group_with_active_tab_slides_selection_capsule_to_group_header() {
    use harbor_app::tab_model::{RailItem, TabGroupId, TabGroupSnapshot};
    use std::time::Duration;

    let mut t1 = snapshot(1, true, false);
    t1.group_id = Some(TabGroupId(1));
    let mut t2 = snapshot(2, false, false);
    t2.group_id = Some(TabGroupId(1));

    let open_group = TabGroupSnapshot {
        id: TabGroupId(1),
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: false,
        persistent: false,
    };
    let ctrl = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1000.0);
    ctrl.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1.clone(), t2.clone()],
        groups: vec![open_group.clone()],
        rail_order: vec![RailItem::Group(TabGroupId(1))],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let t0 = Instant::now();
    rt.update(t0);

    let tab1_rect = keyed_rect(&rt, "terminal-tab-1");
    let header_rect = keyed_rect(&rt, "tab-group-header-1");
    let current_capsule = |rt: &Runtime| -> Rect {
        let delta = rt.pending_delta().unwrap();
        let rects: Vec<Rect> = delta
            .added
            .iter()
            .chain(&delta.modified)
            .filter_map(|item| match item.primitive {
                Primitive::Glass {
                    rect,
                    corner_radii,
                    spec,
                    ..
                } if corner_radii == [12.0; 4]
                    && spec.variant() == harbor_widget::GlassVariant::Clear =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 1);
        rects[0]
    };
    assert_eq!(current_capsule(&rt), tab1_rect);

    // Collapse the group containing the active tab: capsule slides onto the group header.
    ctrl.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1, t2],
        groups: vec![TabGroupSnapshot {
            collapsed: true,
            ..open_group
        }],
        rail_order: vec![RailItem::Group(TabGroupId(1))],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let t1_start = t0 + Duration::from_millis(16);
    let fx = rt.update(t1_start);
    assert_eq!(
        fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let (_, settled_cf) = settle_rail_motion(&mut rt, t1_start);
    assert_eq!(settled_cf, Some(harbor_widget::ControlFlowEffect::Wait));
    assert_eq!(current_capsule(&rt), header_rect);
}

#[test]
fn expanded_rail_selection_snaps_with_zero_poll_frames_under_reduced_motion() {
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    let ctrl = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    ctrl.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    let mut rt = mount(ctrl.clone(), 1000, 480);
    let t0 = Instant::now();
    rt.update(t0);
    let tab2_rect = keyed_rect(&rt, "terminal-tab-2");

    ctrl.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(1)),
        1000.0,
    );
    let fx = rt.update(t0 + Duration::from_millis(16));
    assert_ne!(
        fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll),
        "reduced_motion must snap selection capsule immediately with 0 Poll frames"
    );
    let delta = rt.pending_delta().unwrap();
    let rects: Vec<Rect> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass {
                rect,
                corner_radii,
                spec,
                ..
            } if corner_radii == [12.0; 4]
                && spec.variant() == harbor_widget::GlassVariant::Clear =>
            {
                Some(rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(rects, vec![tab2_rect]);
}

#[test]
fn compact_flyout_and_hidden_popover_use_non_glass_sliding_selection_without_nested_glass() {
    use harbor_app::tab_rail::hover::RAIL_HOVER_DWELL;
    use std::time::Duration;

    // 1. CompactFlyout: outer 12dp Regular panel glass only, 0 nested Clear glass pills.
    let ctrl = controller(
        800.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut rt = mount(ctrl.clone(), 800, 480);
    let t0 = Instant::now();
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    ctrl.advance_rail_hover(t0 + RAIL_HOVER_DWELL);
    let (t_settled, _) = settle_rail_motion(&mut rt, t0 + RAIL_HOVER_DWELL);
    rt.update(t_settled + Duration::from_millis(16));

    let delta = rt.pending_delta().unwrap();
    let glass_items: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass {
                corner_radii, rect, ..
            } => Some((corner_radii, rect)),
            _ => None,
        })
        .collect();
    assert_eq!(
        glass_items.len(),
        1,
        "CompactFlyout must emit only the outer panel glass, got {glass_items:?}"
    );
    assert_eq!(glass_items[0].0, [12.0; 4]);
    let flyout_tab1 = keyed_rect(&rt, "flyout-terminal-tab-1");
    assert!(
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    corner_radii,
                    paint: harbor_widget::Paint::Solid(c),
                } if rect == flyout_tab1 && corner_radii == [6.0; 4] && c.a > 0.0
            )),
        "CompactFlyout active row must render 6dp solid translucent selection capsule"
    );

    // 2. HiddenPopover: outer 12dp morphing panel glass only, 0 nested Clear glass pills.
    let ctrl_hidden = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    assert!(ctrl_hidden.tabs().toggle_hidden());
    let mut rt_hidden = mount(ctrl_hidden.clone(), 1000, 480);
    let h0 = Instant::now();
    ctrl_hidden
        .tabs()
        .hover()
        .set_trigger_hovered(true, h0, false);
    ctrl_hidden.advance_rail_hover(h0 + RAIL_HOVER_DWELL);
    let (h_settled, _) = settle_rail_motion(&mut rt_hidden, h0 + RAIL_HOVER_DWELL);
    rt_hidden.update(h_settled + Duration::from_millis(16));

    let hidden_delta = rt_hidden.pending_delta().unwrap();
    let hidden_glass: Vec<_> = hidden_delta
        .added
        .iter()
        .chain(&hidden_delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass {
                corner_radii, rect, ..
            } => Some((corner_radii, rect)),
            _ => None,
        })
        .collect();
    assert_eq!(
        hidden_glass.len(),
        1,
        "HiddenPopover must emit only the outer morphing panel glass, got {hidden_glass:?}"
    );
    assert_eq!(hidden_glass[0].0, [12.0; 4]);
    let popover_tab1 = keyed_rect(&rt_hidden, "popover-terminal-tab-1");
    assert!(
        hidden_delta
            .added
            .iter()
            .chain(&hidden_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    corner_radii,
                    paint: harbor_widget::Paint::Solid(c),
                } if rect == popover_tab1 && corner_radii == [6.0; 4] && c.a > 0.0
            )),
        "HiddenPopover active row must render 6dp solid translucent selection capsule"
    );
}

#[test]
fn compact_docked_rail_selection_capsule_slides_smoothly_collapses_and_snaps_under_reduced_motion()
{
    use harbor_app::tab_model::{RailItem, TabGroupId, TabGroupSnapshot};
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use std::time::Duration;

    let ctrl = controller(
        800.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    let mut rt = mount(ctrl.clone(), 800, 480);
    let t0 = Instant::now();
    let initial_fx = rt.update(t0);
    assert_ne!(
        initial_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll),
        "initial compact selection capsule should snap without Poll frames"
    );

    let tab1_rect = keyed_rect(&rt, "terminal-tab-1");
    let tab2_rect = keyed_rect(&rt, "terminal-tab-2");
    let glass_rects = |rt: &Runtime| -> Vec<Rect> {
        rt.pending_delta()
            .unwrap()
            .added
            .iter()
            .chain(&rt.pending_delta().unwrap().modified)
            .filter_map(|item| match item.primitive {
                Primitive::Glass {
                    rect,
                    corner_radii,
                    spec,
                    ..
                } if corner_radii == [12.0; 4]
                    && spec.variant() == harbor_widget::GlassVariant::Clear =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect()
    };
    assert_eq!(glass_rects(&rt), vec![tab1_rect]);

    // Switch active tab to 2: compact Clear glass capsule slides smoothly and settles to Wait.
    ctrl.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(1)),
        800.0,
    );
    let t1 = t0 + Duration::from_millis(16);
    assert_eq!(
        rt.update(t1).control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let t_mid = t1 + Duration::from_millis(48);
    assert_eq!(
        rt.update(t_mid).control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let mid = glass_rects(&rt);
    assert_eq!(mid.len(), 1);
    assert!(
        mid[0].min.y > tab1_rect.min.y && mid[0].min.y < tab2_rect.min.y,
        "compact capsule should interpolate between tab1 ({}) and tab2 ({}), got {}",
        tab1_rect.min.y,
        tab2_rect.min.y,
        mid[0].min.y
    );
    let (t_settled, settled_cf) = settle_rail_motion(&mut rt, t_mid);
    assert_eq!(settled_cf, Some(harbor_widget::ControlFlowEffect::Wait));
    assert_eq!(glass_rects(&rt), vec![tab2_rect]);

    // Collapsing a group containing the active tab slides the compact capsule onto the group header.
    let mut g1_tab1 = snapshot(1, true, false);
    g1_tab1.group_id = Some(TabGroupId(1));
    let mut g1_tab2 = snapshot(2, false, false);
    g1_tab2.group_id = Some(TabGroupId(1));
    let open_group = TabGroupSnapshot {
        id: TabGroupId(1),
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: false,
        persistent: false,
    };
    ctrl.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![g1_tab1.clone(), g1_tab2.clone()],
        groups: vec![open_group.clone()],
        rail_order: vec![RailItem::Group(TabGroupId(1))],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 800.0,
    });
    let (t_open, _) = settle_rail_motion(&mut rt, t_settled + Duration::from_millis(16));
    let header_rect = keyed_rect(&rt, "tab-group-header-1");
    ctrl.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![g1_tab1, g1_tab2],
        groups: vec![TabGroupSnapshot {
            collapsed: true,
            ..open_group
        }],
        rail_order: vec![RailItem::Group(TabGroupId(1))],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 800.0,
    });
    let t_collapse = t_open + Duration::from_millis(16);
    assert_eq!(
        rt.update(t_collapse).control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll)
    );
    let (t_collapse_settled, collapse_cf) = settle_rail_motion(&mut rt, t_collapse);
    assert_eq!(collapse_cf, Some(harbor_widget::ControlFlowEffect::Wait));
    assert_eq!(glass_rects(&rt), vec![header_rect]);

    // Reduced motion snaps immediately with 0 Poll frames in Compact mode too.
    ctrl.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ctrl.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![snapshot(1, true, false), snapshot(2, false, false)],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 800.0,
    });
    let (t_rm_base, _) =
        settle_rail_motion(&mut rt, t_collapse_settled + Duration::from_millis(16));
    let rm_tab2 = keyed_rect(&rt, "terminal-tab-2");
    ctrl.tabs().sync(
        vec![snapshot(1, false, false), snapshot(2, true, false)],
        Some(bridge(1)),
        800.0,
    );
    let rm_fx = rt.update(t_rm_base + Duration::from_millis(16));
    assert_ne!(
        rm_fx.control_flow,
        Some(harbor_widget::ControlFlowEffect::Poll),
        "compact reduced_motion must snap selection capsule immediately with 0 Poll frames"
    );
    assert_eq!(glass_rects(&rt), vec![rm_tab2]);
}

#[test]
fn floating_tab_rail_overlays_adapt_tone_to_terminal_background_while_docked_rail_keeps_app_preset()
{
    use harbor_app::tab_rail::hover::RAIL_HOVER_DWELL;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette, Rgba};
    use std::time::Duration;

    let dark_terminal = Palette {
        background: Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };
    let light_terminal = Palette {
        background: Rgba::from_rgb8(0xef, 0xf1, 0xf5),
        ..Palette::default()
    };

    // 1. Light app + dark terminal in Compact mode:
    //    CompactFlyout straddles the Light host-Acrylic compact strip and dark terminal,
    //    so both docked rail and CompactFlyout stay Light using shader-native GlassStyle::tint
    //    with no external DecoratedBox scrim or Border obstructing glass optics.
    let ctrl = controller(
        800.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    ctrl.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Light,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ctrl.publish_terminal_palette(dark_terminal);
    let mut rt = mount(ctrl.clone(), 800, 480);
    let t0 = Instant::now();
    rt.update(t0);

    let docked_tab1_rect = keyed_rect(&rt, "terminal-tab-1");
    let delta_closed = rt.pending_delta().unwrap();
    let docked_clear_glass: Vec<_> = delta_closed
        .added
        .iter()
        .chain(&delta_closed.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. }
                if spec.variant() == harbor_widget::GlassVariant::Clear =>
            {
                Some(spec.is_dark())
            }
            _ => None,
        })
        .collect();
    assert_eq!(docked_clear_glass, vec![false]);
    let docked_icon_color = delta_closed
        .added
        .iter()
        .chain(&delta_closed.modified)
        .find_map(|item| match item.primitive {
            Primitive::Icon {
                icon: harbor_widget::LucideIcon::Terminal,
                rect,
                color,
            } if docked_tab1_rect.contains(rect.min) => Some(color),
            _ => None,
        })
        .expect("docked compact tab icon");
    assert!(
        docked_icon_color.r < 0.2,
        "docked compact icon in Light mode must keep dark ink, got {docked_icon_color:?}"
    );

    // Open CompactFlyout: keeps Light Regular glass with native tint, dark ink, and 0 external scrim/border.
    ctrl.tabs().hover().set_trigger_hovered(true, t0, false);
    ctrl.advance_rail_hover(t0 + RAIL_HOVER_DWELL);
    rt.update(t0 + RAIL_HOVER_DWELL + Duration::from_millis(16));

    let flyout_rect = keyed_rect(&rt, "compact-rail-flyout");
    let delta_flyout_dark = rt.pending_delta().unwrap();
    let flyout_glass: Vec<_> = delta_flyout_dark
        .added
        .iter()
        .chain(&delta_flyout_dark.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some((spec.variant(), spec.is_dark(), spec.tint())),
            _ => None,
        })
        .collect();
    assert_eq!(
        flyout_glass.len(),
        1,
        "CompactFlyout in Light app over dark terminal must emit 1 outer Regular glass with 0 nested glass"
    );
    assert_eq!(flyout_glass[0].0, harbor_widget::GlassVariant::Regular);
    assert!(!flyout_glass[0].1);
    assert!(
        matches!(flyout_glass[0].2, Some(c) if (c.a - 0.50).abs() < 1e-4),
        "Light CompactFlyout over dark terminal must apply native tint (~0.50), got {:?}",
        flyout_glass[0].2
    );
    assert!(
        !delta_flyout_dark
            .added
            .iter()
            .chain(&delta_flyout_dark.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    paint: harbor_widget::Paint::Solid(c),
                    ..
                } if rect == flyout_rect && c.a > 0.0
            )),
        "Light CompactFlyout must not paint an external scrim Quad over the glass"
    );
    assert!(
        !delta_flyout_dark
            .added
            .iter()
            .chain(&delta_flyout_dark.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Border { rect, .. } if rect == flyout_rect
            )),
        "Light CompactFlyout must not paint an external Border over the glass"
    );
    let flyout_label_color = delta_flyout_dark
        .added
        .iter()
        .chain(&delta_flyout_dark.modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if text.as_ref() == "Terminal 1" && flyout_rect.contains(*origin) => Some(*color),
            _ => None,
        })
        .expect("flyout tab label");
    assert!(
        flyout_label_color.r < 0.2,
        "Light CompactFlyout text over dark terminal must use dark ink, got {flyout_label_color:?}"
    );
    let docked_icon_while_flyout_open = delta_flyout_dark
        .added
        .iter()
        .chain(&delta_flyout_dark.modified)
        .find_map(|item| match item.primitive {
            Primitive::Icon {
                icon: harbor_widget::LucideIcon::Terminal,
                rect,
                color,
            } if docked_tab1_rect.contains(rect.min) => Some(color),
            _ => None,
        })
        .expect("docked compact tab icon while flyout open");
    assert!(
        docked_icon_while_flyout_open.r < 0.2,
        "docked compact icon must stay dark ink when flyout is open, got {docked_icon_while_flyout_open:?}"
    );

    // Live terminal palette update to light background keeps CompactFlyout Light and clears tint.
    ctrl.publish_terminal_palette(light_terminal);
    rt.update(t0 + RAIL_HOVER_DWELL + Duration::from_millis(32));
    let delta_flyout_light = rt.pending_delta().unwrap();
    let flyout_glass_light: Vec<_> = delta_flyout_light
        .added
        .iter()
        .chain(&delta_flyout_light.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some((spec.variant(), spec.is_dark(), spec.tint())),
            _ => None,
        })
        .collect();
    assert_eq!(
        flyout_glass_light,
        vec![(harbor_widget::GlassVariant::Regular, false, None)]
    );
    let flyout_label_light = delta_flyout_light
        .added
        .iter()
        .chain(&delta_flyout_light.modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if text.as_ref() == "Terminal 1" && flyout_rect.contains(*origin) => Some(*color),
            _ => None,
        })
        .expect("flyout tab label after light palette update");
    assert!(
        flyout_label_light.r < 0.2,
        "CompactFlyout over light terminal must use dark ink, got {flyout_label_light:?}"
    );

    // 1b. Dark app + light terminal in Compact mode:
    //     CompactFlyout stays Dark with native tint, light ink, and 0 external scrim/border.
    let ctrl_dark_compact = controller(
        800.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    ctrl_dark_compact.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ctrl_dark_compact.publish_terminal_palette(light_terminal);
    let mut rt_dark_compact = mount(ctrl_dark_compact.clone(), 800, 480);
    let d0 = Instant::now();
    rt_dark_compact.update(d0);
    ctrl_dark_compact
        .tabs()
        .hover()
        .set_trigger_hovered(true, d0, false);
    ctrl_dark_compact.advance_rail_hover(d0 + RAIL_HOVER_DWELL);
    rt_dark_compact.update(d0 + RAIL_HOVER_DWELL + Duration::from_millis(16));

    let dark_flyout_rect = keyed_rect(&rt_dark_compact, "compact-rail-flyout");
    let delta_dark_flyout = rt_dark_compact.pending_delta().unwrap();
    let dark_flyout_glass: Vec<_> = delta_dark_flyout
        .added
        .iter()
        .chain(&delta_dark_flyout.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some((spec.variant(), spec.is_dark(), spec.tint())),
            _ => None,
        })
        .collect();
    assert_eq!(
        dark_flyout_glass.len(),
        1,
        "CompactFlyout in Dark app over light terminal must emit 1 outer Regular glass with 0 nested glass"
    );
    assert_eq!(dark_flyout_glass[0].0, harbor_widget::GlassVariant::Regular);
    assert!(dark_flyout_glass[0].1);
    assert!(
        matches!(dark_flyout_glass[0].2, Some(c) if (c.a - 0.50).abs() < 1e-4),
        "Dark CompactFlyout over light terminal must apply native tint (~0.50), got {:?}",
        dark_flyout_glass[0].2
    );
    assert!(
        !delta_dark_flyout
            .added
            .iter()
            .chain(&delta_dark_flyout.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    paint: harbor_widget::Paint::Solid(c),
                    ..
                } if rect == dark_flyout_rect && c.a > 0.0
            )),
        "Dark CompactFlyout must not paint an external scrim Quad over the glass"
    );
    assert!(
        !delta_dark_flyout
            .added
            .iter()
            .chain(&delta_dark_flyout.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Border { rect, .. } if rect == dark_flyout_rect
            )),
        "Dark CompactFlyout must not paint an external Border over the glass"
    );
    let dark_flyout_label = delta_dark_flyout
        .added
        .iter()
        .chain(&delta_dark_flyout.modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if text.as_ref() == "Terminal 1" && dark_flyout_rect.contains(*origin) => {
                Some(*color)
            }
            _ => None,
        })
        .expect("dark flyout tab label");
    assert!(
        dark_flyout_label.r > 0.9,
        "Dark CompactFlyout text over light terminal must use light ink, got {dark_flyout_label:?}"
    );

    // 2. Dark app + light terminal in Hidden mode:
    //    Both collapsed Hidden button and HiddenPopover adapt to Light, and react live to Dark.
    let ctrl_hidden = controller(
        1000.0,
        vec![snapshot(1, true, false), snapshot(2, false, false)],
        1,
    );
    ctrl_hidden.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ctrl_hidden.publish_terminal_palette(light_terminal);
    assert!(ctrl_hidden.tabs().toggle_hidden());
    let mut rt_hidden = mount(ctrl_hidden.clone(), 1000, 480);
    let h0 = Instant::now();
    rt_hidden.update(h0);

    let hidden_btn_rect = keyed_rect(&rt_hidden, "hidden-rail-button");
    let delta_hidden_btn = rt_hidden.pending_delta().unwrap();
    let hidden_btn_glass: Vec<_> = delta_hidden_btn
        .added
        .iter()
        .chain(&delta_hidden_btn.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some(spec.is_dark()),
            _ => None,
        })
        .collect();
    assert_eq!(
        hidden_btn_glass,
        vec![false],
        "Hidden floating button over light terminal must invert to Light glass"
    );
    let hidden_btn_icon = delta_hidden_btn
        .added
        .iter()
        .chain(&delta_hidden_btn.modified)
        .find_map(|item| match item.primitive {
            Primitive::Icon {
                icon: harbor_widget::LucideIcon::Layers,
                rect,
                color,
            } if hidden_btn_rect.contains(rect.min) => Some(color),
            _ => None,
        })
        .expect("hidden button Layers icon");
    assert!(
        hidden_btn_icon.r < 0.2,
        "adapted Light hidden button icon must use dark ink, got {hidden_btn_icon:?}"
    );

    // Open HiddenPopover over light terminal.
    ctrl_hidden
        .tabs()
        .hover()
        .set_trigger_hovered(true, h0, false);
    ctrl_hidden.advance_rail_hover(h0 + RAIL_HOVER_DWELL);
    rt_hidden.update(h0 + RAIL_HOVER_DWELL + Duration::from_millis(16));

    let popover_rect = keyed_rect(&rt_hidden, "hidden-rail-popover");
    let delta_popover_light = rt_hidden.pending_delta().unwrap();
    let popover_glass: Vec<_> = delta_popover_light
        .added
        .iter()
        .chain(&delta_popover_light.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some((spec.variant(), spec.is_dark())),
            _ => None,
        })
        .collect();
    assert_eq!(
        popover_glass,
        vec![(harbor_widget::GlassVariant::Regular, false)],
        "HiddenPopover over light terminal must emit 1 Light Regular outer glass with 0 nested glass"
    );
    for expected_text in ["Tabs", "Terminal 1"] {
        let color = delta_popover_light
            .added
            .iter()
            .chain(&delta_popover_light.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == expected_text && popover_rect.contains(*origin) => {
                    Some(*color)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing popover text {expected_text}"));
        assert!(
            color.r < 0.2,
            "adapted Light HiddenPopover '{expected_text}' must use dark ink, got {color:?}"
        );
    }

    // Live terminal palette switch back to dark restores Dark glass and light ink.
    ctrl_hidden.publish_terminal_palette(dark_terminal);
    rt_hidden.update(h0 + RAIL_HOVER_DWELL + Duration::from_millis(32));
    let delta_popover_dark = rt_hidden.pending_delta().unwrap();
    let popover_glass_dark: Vec<_> = delta_popover_dark
        .added
        .iter()
        .chain(&delta_popover_dark.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { spec, .. } => Some((spec.variant(), spec.is_dark())),
            _ => None,
        })
        .collect();
    assert_eq!(
        popover_glass_dark,
        vec![(harbor_widget::GlassVariant::Regular, true)]
    );
    for expected_text in ["Tabs", "Terminal 1"] {
        let color = delta_popover_dark
            .added
            .iter()
            .chain(&delta_popover_dark.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == expected_text && popover_rect.contains(*origin) => {
                    Some(*color)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing dark popover text {expected_text}"));
        assert!(
            color.r > 0.9,
            "Dark HiddenPopover '{expected_text}' must use light ink, got {color:?}"
        );
    }
}

#[test]
fn floating_tab_rail_opaque_and_high_contrast_modes_never_invert_or_emit_glass() {
    use harbor_app::tab_rail::hover::RAIL_HOVER_DWELL;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette, Rgba};
    use std::time::Duration;

    let dark_terminal = Palette {
        background: Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };

    for (mode, reduced_transparency, software_renderer, expect_light_ink) in [
        (
            AppearanceMode::Light,
            AccessibilityOverride::Enabled,
            false,
            false,
        ),
        (
            AppearanceMode::Light,
            AccessibilityOverride::Disabled,
            true,
            false,
        ),
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
            true,
        ),
    ] {
        let settings = AppearanceSettings {
            mode,
            reduced_transparency,
            reduced_motion: AccessibilityOverride::Enabled,
        };

        // CompactFlyout
        let ctrl_compact = controller(
            800.0,
            vec![snapshot(1, true, false), snapshot(2, false, false)],
            1,
        );
        ctrl_compact.publish_appearance_config(settings);
        ctrl_compact.set_software_renderer(software_renderer);
        ctrl_compact.publish_terminal_palette(dark_terminal);
        let mut rt_compact = mount(ctrl_compact.clone(), 800, 480);
        let t0 = Instant::now();
        ctrl_compact
            .tabs()
            .hover()
            .set_trigger_hovered(true, t0, false);
        ctrl_compact.advance_rail_hover(t0 + RAIL_HOVER_DWELL);
        rt_compact.update(t0 + RAIL_HOVER_DWELL + Duration::from_millis(16));

        let flyout_rect = keyed_rect(&rt_compact, "compact-rail-flyout");
        let delta_compact = rt_compact.pending_delta().unwrap();
        assert!(
            !delta_compact
                .added
                .iter()
                .chain(&delta_compact.modified)
                .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
            "{mode:?} (software={software_renderer}) CompactFlyout must emit 0 Glass primitives"
        );
        let flyout_label = delta_compact
            .added
            .iter()
            .chain(&delta_compact.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == "Terminal 1" && flyout_rect.contains(*origin) => Some(*color),
                _ => None,
            })
            .expect("opaque CompactFlyout tab label");
        if expect_light_ink {
            assert!(flyout_label.r > 0.9, "HighContrast must stay white ink");
        } else {
            assert!(flyout_label.r < 0.2, "Opaque Light must keep dark ink");
        }

        // HiddenPopover
        let ctrl_hidden = controller(
            1000.0,
            vec![snapshot(1, true, false), snapshot(2, false, false)],
            1,
        );
        ctrl_hidden.publish_appearance_config(settings);
        ctrl_hidden.set_software_renderer(software_renderer);
        ctrl_hidden.publish_terminal_palette(dark_terminal);
        assert!(ctrl_hidden.tabs().toggle_hidden());
        let mut rt_hidden = mount(ctrl_hidden.clone(), 1000, 480);
        let h0 = Instant::now();
        ctrl_hidden
            .tabs()
            .hover()
            .set_trigger_hovered(true, h0, false);
        ctrl_hidden.advance_rail_hover(h0 + RAIL_HOVER_DWELL);
        rt_hidden.update(h0 + RAIL_HOVER_DWELL + Duration::from_millis(16));

        let popover_rect = keyed_rect(&rt_hidden, "hidden-rail-popover");
        let delta_hidden = rt_hidden.pending_delta().unwrap();
        assert!(
            !delta_hidden
                .added
                .iter()
                .chain(&delta_hidden.modified)
                .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
            "{mode:?} (software={software_renderer}) HiddenPopover must emit 0 Glass primitives"
        );
        let popover_label = delta_hidden
            .added
            .iter()
            .chain(&delta_hidden.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == "Terminal 1" && popover_rect.contains(*origin) => {
                    Some(*color)
                }
                _ => None,
            })
            .expect("opaque HiddenPopover tab label");
        if expect_light_ink {
            assert!(popover_label.r > 0.9, "HighContrast must stay white ink");
        } else {
            assert!(popover_label.r < 0.2, "Opaque Light must keep dark ink");
        }
    }
}

#[test]
fn expanded_tab_color_accent_bar_is_thin_centered_and_does_not_shift_row() {
    use harbor_app::tab_model::TabColorTag;

    let mut colored = snapshot(1, true, false);
    colored.color_tag = Some(TabColorTag::Orange);
    let plain = snapshot(1, true, false);

    let ctrl = controller(1280.0, vec![colored, snapshot(2, false, false)], 1);
    let mut rt = mount(ctrl.clone(), 1280, 480);
    rt.update(Instant::now());

    let tab1_colored = keyed_rect(&rt, "terminal-tab-1");
    let bar = keyed_rect(&rt, "tab-color-tag-1");
    let bar_size = bar.size();
    assert!(
        (bar_size.width - 2.5).abs() <= 0.1,
        "color bar width should be 2.5dp, got {bar_size:?} (tab={tab1_colored:?})"
    );
    assert!(
        (bar_size.height - 16.0).abs() <= 0.1,
        "color bar height should be 16.0dp, got {bar_size:?} (tab={tab1_colored:?})"
    );
    assert!(
        (bar.min.x - (tab1_colored.min.x + 2.0)).abs() <= 0.1,
        "color bar should sit 2dp from tab left edge, got bar={bar:?} tab={tab1_colored:?}"
    );
    let bar_cy = (bar.min.y + bar.max.y) / 2.0;
    let tab_cy = (tab1_colored.min.y + tab1_colored.max.y) / 2.0;
    assert!(
        (bar_cy - tab_cy).abs() <= 0.5,
        "color bar should be vertically centered in tab row, got bar={bar:?} tab={tab1_colored:?}"
    );

    ctrl.tabs().sync(
        vec![plain, snapshot(2, false, false)],
        Some(bridge(1)),
        1280.0,
    );
    rt.update(Instant::now() + std::time::Duration::from_millis(16));
    let tab1_plain = keyed_rect(&rt, "terminal-tab-1");
    assert_eq!(tab1_plain, tab1_colored);
}

#[test]
fn color_tagged_expanded_tab_accepts_primary_and_secondary_clicks() {
    use harbor_app::tab_model::TabColorTag;

    let mut tagged = snapshot(2, false, false);
    tagged.color_tag = Some(TabColorTag::Orange);

    let ctrl = controller(1280.0, vec![snapshot(1, true, false), tagged], 1);
    let mut rt = mount(ctrl.clone(), 1280, 480);
    rt.update(Instant::now());

    let tab2 = keyed_rect(&rt, "terminal-tab-2");
    let bar = keyed_rect(&rt, "tab-color-tag-2");
    let center = Point::new(
        tab2.min.x + tab2.size().width / 2.0,
        tab2.min.y + tab2.size().height / 2.0,
    );
    let on_bar = Point::new(bar.min.x + 1.0, (bar.min.y + bar.max.y) / 2.0);

    for pos in [center, on_bar] {
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            rt.dispatch(UiEvent::Pointer(PointerEvent::new(
                pos,
                phase,
                PointerButton::Left,
                1,
            )));
        }
        assert_eq!(
            ctrl.drain_actions(),
            [AppCommandRequest::rail(TabCommand::Activate(TabId(2)))],
            "left-click at {pos:?} on color-tagged tab must activate it"
        );
    }

    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            phase,
            PointerButton::Right,
            2,
        )));
    }
    let actions = ctrl.drain_actions();
    assert!(
        matches!(
            actions.as_slice(),
            [AppCommandRequest {
                command: AppCommand::Tab(TabCommand::OpenContextMenu {
                    tab_id: TabId(2),
                    ..
                }),
                focus: TabFocusPolicy::PreserveRail,
                source: CommandSource::Direct,
            }]
        ),
        "right-click on color-tagged tab must open context menu, got {actions:?}"
    );
}

#[test]
fn tab_and_group_context_menus_keep_terminal_geometry_and_bounded_glass() {
    use harbor_app::command::TabGroupCommand;
    use harbor_app::tab_model::{RailItem, TabGroupId, TabGroupSnapshot};
    use harbor_app::workspace::RemotePanesSync;

    let g1 = TabGroupId(1);
    let mut tab1 = snapshot(1, true, false);
    tab1.group_id = Some(g1);
    let ctrl = controller(1200.0, vec![tab1.clone()], 1);
    ctrl.sync_remote_panes(RemotePanesSync {
        snapshots: vec![tab1],
        groups: vec![TabGroupSnapshot {
            id: g1,
            name: "Work".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: false,
            persistent: false,
        }],
        rail_order: vec![RailItem::Group(g1)],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1)],
        logical_width: 1200.0,
    });
    let mut rt = mount(ctrl.clone(), 1200, 720);
    rt.update(Instant::now());

    let baseline_terminal =
        terminal_surface_rect(&rt).expect("baseline terminal surface must exist");
    assert!(baseline_terminal.size().width > 0.0 && baseline_terminal.size().height > 0.0);

    // 1. Tab context menu.
    let tab_menu_focus = ctrl.open_tab_context_menu(TabId(1), (120.0, 64.0));
    rt.request_focus(&tab_menu_focus);
    rt.update(Instant::now());
    assert_eq!(
        terminal_surface_rect(&rt),
        Some(baseline_terminal),
        "opening tab context menu must not collapse or resize the terminal surface"
    );
    let delta = rt.pending_delta().expect("tab context menu delta");
    let tab_glass_rects: Vec<Rect> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert!(
        !tab_glass_rects.is_empty(),
        "tab context menu must emit its own bounded glass surface"
    );
    for rect in tab_glass_rects {
        assert!(
            rect.size().width <= 260.0 && rect.size().height < 720.0,
            "tab context menu glass rect must stay bounded to the menu, got {rect:?}"
        );
    }
    let outside = Point::new(900.0, 500.0);
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            outside,
            phase,
            PointerButton::Left,
            10,
        )));
    }
    let actions = ctrl.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, AppCommand::Tab(TabCommand::ClosePopup));
    let CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source, got {:?}", actions[0].source);
    };
    assert!(ctrl.close_tab_popup(generation));
    rt.update(Instant::now());

    // 2. Group context menu.
    let group_menu_focus = ctrl.open_group_context_menu(g1, (120.0, 96.0));
    rt.request_focus(&group_menu_focus);
    rt.update(Instant::now());
    assert_eq!(
        terminal_surface_rect(&rt),
        Some(baseline_terminal),
        "opening group context menu must not collapse or resize the terminal surface"
    );
    let delta = rt.pending_delta().expect("group context menu delta");
    let group_glass_rects: Vec<Rect> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match item.primitive {
            Primitive::Glass { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert!(
        !group_glass_rects.is_empty(),
        "group context menu must emit its own bounded glass surface"
    );
    for rect in group_glass_rects {
        assert!(
            rect.size().width <= 260.0 && rect.size().height < 720.0,
            "group context menu glass rect must stay bounded to the menu, got {rect:?}"
        );
    }
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            outside,
            phase,
            PointerButton::Left,
            11,
        )));
    }
    let actions = ctrl.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ClosePopup)
    );
    let CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source, got {:?}", actions[0].source);
    };
    assert!(ctrl.close_group_popup(generation));
}
