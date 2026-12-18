use super::*;
use harbor_app::command::{CommandSource, TabGroupCommand, command_availability};
use harbor_app::tab_manager::{RailItem, TabGroupId, TabGroupSnapshot};

fn grouped_snapshot(id: u64, group: Option<u64>, active: bool, unread: bool) -> TabSnapshot {
    let mut s = snapshot(id, active, unread);
    s.group_id = group.map(TabGroupId);
    s
}

fn find_keyed_rect(runtime: &Runtime, key: &str) -> Rect {
    fiber_ids(runtime)
        .into_iter()
        .find_map(|id| {
            let fiber = runtime.arena().get(id)?;
            if fiber.key().is_some_and(|k| k.text() == key) {
                fiber.layout_rect()
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("expected mounted keyed widget '{key}'"))
}

fn has_keyed(runtime: &Runtime, key: &str) -> bool {
    fiber_ids(runtime).into_iter().any(|id| {
        runtime
            .arena()
            .get(id)
            .and_then(|f| f.key())
            .is_some_and(|k| k.text() == key)
    })
}

fn click(runtime: &mut Runtime, point: Point, button: PointerButton) {
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(point, phase, button, 1)));
    }
    runtime.update(Instant::now());
}

fn key_tap(runtime: &mut Runtime, key: Key) {
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        key,
        Modifiers::default(),
    )));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        key,
        Modifiers::default(),
    )));
    runtime.update(Instant::now());
}

#[test]
fn expanded_and_collapsed_groups_render_alongside_ungrouped_tabs_and_plus_launches_in_group() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let g1 = TabGroupId(1);
    let g2 = TabGroupId(2);
    let snapshots = vec![
        grouped_snapshot(1, None, false, false),
        grouped_snapshot(2, Some(1), true, false),
        grouped_snapshot(3, Some(2), false, true),
    ];
    let groups = vec![
        TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: Some("~/repo".to_owned()),
            collapsed: false,
            persistent: true,
        },
        TabGroupSnapshot {
            id: g2,
            name: "Collapsed".to_owned(),
            default_directory: None,
            collapsed: true,
            persistent: false,
        },
    ];
    let rail_order = vec![
        RailItem::Tab(TabId(1)),
        RailItem::Group(g1),
        RailItem::Group(g2),
    ];
    ui.sync_remote_panes(
        snapshots,
        groups,
        rail_order,
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2), SessionId(3)],
        1200.0,
    );

    let mut rt = mount(ui.clone(), 1200, 720);
    assert!(has_keyed(&rt, "terminal-tab-1"));
    assert!(has_keyed(&rt, "tab-group-header-1"));
    assert!(has_keyed(&rt, "terminal-tab-2"));
    assert!(has_keyed(&rt, "tab-group-header-2"));
    assert!(
        !has_keyed(&rt, "terminal-tab-3"),
        "collapsed group must hide member tab rows"
    );

    // Clicking '+' on group 1 header dispatches TabCommand::NewInGroup(g1) without toggling collapse.
    let add_rect = find_keyed_rect(&rt, "tab-group-add-1");
    let center = Point::new(
        (add_rect.min.x + add_rect.max.x) * 0.5,
        (add_rect.min.y + add_rect.max.y) * 0.5,
    );
    click(&mut rt, center, PointerButton::Left);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Tab(TabCommand::NewInGroup(g1))
    );
}

#[test]
fn compact_rail_mode_keeps_group_headers_and_grouped_tabs_within_compact_width() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 640.0);
    let g1 = TabGroupId(1);
    ui.sync_remote_panes(
        vec![
            grouped_snapshot(1, None, false, false),
            grouped_snapshot(2, Some(1), true, true),
        ],
        vec![TabGroupSnapshot {
            id: g1,
            name: "VeryLongRepositoryGroupName".to_owned(),
            default_directory: Some("D:\\Code\\harbor".to_owned()),
            collapsed: false,
            persistent: true,
        }],
        vec![RailItem::Tab(TabId(1)), RailItem::Group(g1)],
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2)],
        640.0,
    );

    let rt = mount(ui, 640, 480);
    for key in ["terminal-tab-1", "tab-group-header-1", "terminal-tab-2"] {
        let rect = find_keyed_rect(&rt, key);
        assert!(
            rect.max.x <= COMPACT_RAIL_WIDTH + 4.5,
            "key '{key}' overflowed compact rail width {}: {:?}",
            COMPACT_RAIL_WIDTH,
            rect
        );
        assert!(rect.max.x > rect.min.x && rect.max.y > rect.min.y);
    }
}

#[test]
fn right_clicking_group_header_opens_context_menu_dismissing_palette_and_dispatches_all_actions() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let g1 = TabGroupId(1);
    ui.sync_remote_panes(
        vec![grouped_snapshot(1, Some(1), true, false)],
        vec![TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: Some("~/repo".to_owned()),
            collapsed: false,
            persistent: true,
        }],
        vec![RailItem::Group(g1)],
        Some(bridge(1)),
        None,
        &[SessionId(1)],
        1200.0,
    );
    let mut rt = mount(ui.clone(), 1200, 720);

    // 1. Right-click group header emits OpenContextMenu.
    let header_rect = find_keyed_rect(&rt, "tab-group-header-1");
    click(
        &mut rt,
        Point::new(header_rect.min.x + 30.0, header_rect.min.y + 15.0),
        PointerButton::Right,
    );
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert!(matches!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::OpenContextMenu { group_id, .. }) if group_id == g1
    ));

    // 2. Opening context menu while Command Palette is open dismisses Command Palette (PopupSlot exclusivity).
    let _ = ui.open_palette();
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "command-palette"));

    let focus = ui.open_group_context_menu(g1, (40.0, 50.0));
    rt.request_focus(&focus);
    rt.update(Instant::now());
    assert!(!has_keyed(&rt, "command-palette"));
    assert!(ui.group_popup_is_open());

    // 3. Click every menu item and verify the emitted popup-scoped command.
    let expected = [
        (
            "group-menu-new-tab",
            AppCommand::Tab(TabCommand::NewInGroup(g1)),
        ),
        (
            "group-menu-edit",
            AppCommand::Group(TabGroupCommand::OpenEditEditor(Some(g1))),
        ),
        (
            "group-menu-persist",
            AppCommand::Group(TabGroupCommand::TogglePersistent(Some(g1))),
        ),
        (
            "group-menu-collapse",
            AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(g1))),
        ),
        (
            "group-menu-delete",
            AppCommand::Group(TabGroupCommand::Delete(Some(g1))),
        ),
    ];
    for (key, expected_cmd) in expected {
        let rect = find_keyed_rect(&rt, key);
        click(
            &mut rt,
            Point::new(
                (rect.min.x + rect.max.x) * 0.5,
                (rect.min.y + rect.max.y) * 0.5,
            ),
            PointerButton::Left,
        );
        let emitted = ui.drain_actions();
        assert_eq!(emitted.len(), 1, "menu item '{key}'");
        assert_eq!(emitted[0].command, expected_cmd);
        assert!(matches!(emitted[0].source, CommandSource::Popup { .. }));
    }
}

#[test]
fn escape_and_outside_click_dismiss_context_menu_and_editor_without_leaking_to_terminal() {
    let sink = Arc::new(Mutex::new(Vec::new()));
    let term = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(sink.clone()),
        || true,
    )));
    let bridge1 = TerminalWidgetBridge::new(
        ExternalDrawId::new(1),
        term,
        Arc::new(AtomicBool::new(false)),
    );
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge1.clone()), 1200.0);
    let g1 = TabGroupId(1);
    ui.sync_remote_panes(
        vec![grouped_snapshot(1, Some(1), true, false)],
        vec![TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: None,
            collapsed: false,
            persistent: false,
        }],
        vec![RailItem::Group(g1)],
        Some(bridge1),
        None,
        &[SessionId(1)],
        1200.0,
    );
    let mut rt = mount(ui.clone(), 1200, 720);

    // Context menu: Escape dispatches ClosePopup without leaking Escape bytes to PTY.
    let focus = ui.open_group_context_menu(g1, (40.0, 50.0));
    rt.request_focus(&focus);
    rt.update(Instant::now());
    key_tap(&mut rt, Key::Escape);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ClosePopup)
    );
    let CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source");
    };
    assert!(ui.close_group_popup(generation));
    assert!(!ui.group_popup_is_open());
    assert!(sink.lock().unwrap().is_empty());

    // Context menu: Outside click dispatches ClosePopup via DismissiblePointerBarrier.
    let focus = ui.open_group_context_menu(g1, (40.0, 50.0));
    rt.request_focus(&focus);
    rt.update(Instant::now());
    click(&mut rt, Point::new(900.0, 500.0), PointerButton::Left);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ClosePopup)
    );
    let CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source");
    };
    assert!(ui.close_group_popup(generation));
    assert!(sink.lock().unwrap().is_empty());

    // Edit overlay: typing + Escape does not leak to PTY, and CommitEditor returns trimmed submission.
    let edit_focus = ui.open_edit_group_editor(g1).expect("edit editor opens");
    rt.request_focus(&edit_focus);
    rt.update(Instant::now());
    key_tap(&mut rt, Key::Character('x'));
    key_tap(&mut rt, Key::Escape);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ClosePopup)
    );
    assert!(
        sink.lock().unwrap().is_empty(),
        "keys typed while group editor open must never leak to PTY"
    );

    // Save button submits trimmed GroupEditorSubmission.
    let save_rect = find_keyed_rect(&rt, "group-editor-save");
    click(
        &mut rt,
        Point::new(
            (save_rect.min.x + save_rect.max.x) * 0.5,
            (save_rect.min.y + save_rect.max.y) * 0.5,
        ),
        PointerButton::Left,
    );
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::CommitEditor)
    );
    let CommandSource::Popup { generation } = actions[0].source else {
        panic!("expected popup source");
    };
    let sub = ui
        .take_group_editor_submission(generation)
        .expect("editor submission");
    assert_eq!(
        sub,
        harbor_app::workspace::GroupEditorSubmission::Update {
            group_id: g1,
            name: "Repox".to_owned(),
            default_directory: None,
        }
    );
    assert!(!ui.group_popup_is_open());
}

#[test]
fn command_palette_exposes_group_commands_with_source_aware_availability() {
    let ungrouped = vec![grouped_snapshot(1, None, true, false)];
    let grouped = vec![grouped_snapshot(1, Some(1), true, false)];
    let ctx = harbor_app::command::CommandContext::default();

    // New tab group is always available; active-group commands require active tab in a group.
    assert!(
        command_availability(
            AppCommand::Group(TabGroupCommand::OpenCreateEditor),
            &ungrouped,
            ctx,
        )
        .is_ok()
    );
    for cmd in [
        TabGroupCommand::OpenEditEditor(None),
        TabGroupCommand::ToggleCollapse(None),
        TabGroupCommand::TogglePersistent(None),
        TabGroupCommand::Delete(None),
    ] {
        assert!(command_availability(AppCommand::Group(cmd), &ungrouped, ctx).is_err());
        assert!(command_availability(AppCommand::Group(cmd), &grouped, ctx).is_ok());
    }
}

fn drag_press(runtime: &mut Runtime, point: Point) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        point,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());
}

fn drag_move(runtime: &mut Runtime, point: Point) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        point,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());
}

fn drag_release(runtime: &mut Runtime, point: Point) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        point,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());
}

fn rect_point(rect: Rect, rel_x: f32, rel_y: f32) -> Point {
    Point::new(
        rect.min.x + (rect.max.x - rect.min.x) * rel_x,
        rect.min.y + (rect.max.y - rect.min.y) * rel_y,
    )
}

#[test]
fn tab_drag_distinguishes_normal_click_from_reorder_and_in_group_reorder() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let g1 = TabGroupId(1);
    let snapshots = vec![
        grouped_snapshot(1, None, true, false),
        grouped_snapshot(2, None, false, false),
        grouped_snapshot(3, Some(1), false, false),
        grouped_snapshot(4, Some(1), false, false),
    ];
    let groups = vec![TabGroupSnapshot {
        id: g1,
        name: "Repo".to_owned(),
        collapsed: false,
        persistent: false,
        default_directory: None,
    }];
    let rail_order = vec![
        RailItem::Tab(TabId(1)),
        RailItem::Tab(TabId(2)),
        RailItem::Group(g1),
    ];
    ui.sync_remote_panes(
        snapshots,
        groups,
        rail_order,
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
        1200.0,
    );

    let mut rt = mount(ui.clone(), 1200, 720);
    let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));
    let tab3_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(3)));
    let tab4_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(4)));

    // 1. Small movement (< 6dp) acts as normal click (Activate), not drag.
    let t2_start = rect_point(tab2_rect, 0.35, 0.5);
    drag_press(&mut rt, t2_start);
    drag_move(&mut rt, Point::new(t2_start.x, t2_start.y + 3.0));
    drag_release(&mut rt, Point::new(t2_start.x, t2_start.y + 3.0));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Tab(TabCommand::Activate(TabId(2)))
    );
    assert!(!ui.tabs().drag().is_dragging());

    // 2. Drag ungrouped tab 1 below tab 2's bottom edge -> UngroupedInsert { index: 1 }.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.9));
    assert!(ui.tabs().drag().is_dragging());
    drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.9));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveTab {
            tab_id: TabId(1),
            group_id: None,
            index: Some(1),
        })
    );

    // 3. Drag grouped tab 3 below sibling tab 4 -> GroupInsert { group_id: Some(g1), index: Some(1) }.
    drag_press(&mut rt, rect_point(tab3_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab4_rect, 0.35, 0.85));
    drag_release(&mut rt, rect_point(tab4_rect, 0.35, 0.85));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveTab {
            tab_id: TabId(3),
            group_id: Some(g1),
            index: Some(1),
        })
    );

    // 4. Subsequent normal click on dragged tab 1 activates it cleanly (capture handoff cancelled child).
    click(
        &mut rt,
        rect_point(tab1_rect, 0.35, 0.5),
        PointerButton::Left,
    );
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Tab(TabCommand::Activate(TabId(1)))
    );
}

#[test]
fn tab_drag_moves_into_group_header_and_out_to_ungrouped() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let g1 = TabGroupId(1);
    let snapshots = vec![
        grouped_snapshot(1, None, true, false),
        grouped_snapshot(2, Some(1), false, false),
    ];
    let groups = vec![TabGroupSnapshot {
        id: g1,
        name: "Repo".to_owned(),
        collapsed: false,
        persistent: false,
        default_directory: None,
    }];
    let rail_order = vec![RailItem::Tab(TabId(1)), RailItem::Group(g1)];
    ui.sync_remote_panes(
        snapshots,
        groups,
        rail_order,
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2)],
        1200.0,
    );

    let mut rt = mount(ui.clone(), 1200, 720);
    let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));
    let g1_header_rect = find_keyed_rect(&rt, &format!("tab-group-header-{g1}"));

    // Drag ungrouped tab 1 onto group header 1 -> MoveTab into g1 with index: None.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(g1_header_rect, 0.35, 0.5));
    drag_release(&mut rt, rect_point(g1_header_rect, 0.35, 0.5));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveTab {
            tab_id: TabId(1),
            group_id: Some(g1),
            index: None,
        })
    );

    // Drag grouped tab 2 onto ungrouped tab 1's top edge -> MoveTab to ungrouped index 0.
    drag_press(&mut rt, rect_point(tab2_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab1_rect, 0.35, 0.2));
    drag_release(&mut rt, rect_point(tab1_rect, 0.35, 0.2));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveTab {
            tab_id: TabId(2),
            group_id: None,
            index: Some(0),
        })
    );
}

#[test]
fn tab_drag_dwell_switches_between_reorder_and_hover_to_group() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let snapshots = vec![
        grouped_snapshot(1, None, true, false),
        grouped_snapshot(2, None, false, false),
    ];
    let rail_order = vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))];
    ui.sync_remote_panes(
        snapshots,
        Vec::new(),
        rail_order,
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2)],
        1200.0,
    );

    let mut rt = mount(ui.clone(), 1200, 720);
    let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));

    // Immediate release inside tab 2's center band (< 350ms dwell) emits MoveTab (reorder), not CreateFromTabs.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
    assert!(
        matches!(
            *ui.tabs().drag().visual().read(),
            Some(harbor_app::tab_drag::TabDragVisual {
                target: harbor_app::tab_drag::TabDropTarget::UngroupedInsert { .. },
                ..
            })
        ),
        "before dwell expires, visual stays an insertion reorder target"
    );
    drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert!(matches!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveTab {
            tab_id: TabId(1),
            group_id: None,
            ..
        })
    ));

    // Dwell past threshold promotes visual to MergeWithTab and release emits CreateFromTabs.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
    let (changed, next_deadline) = ui.advance_tab_drag(
        Instant::now()
            + harbor_app::tab_drag::HOVER_MERGE_DWELL
            + std::time::Duration::from_millis(25),
    );
    assert!(changed);
    assert!(next_deadline.is_none());
    assert_eq!(
        ui.tabs().drag().visual().read().map(|v| v.target),
        Some(harbor_app::tab_drag::TabDropTarget::MergeWithTab {
            target_tab: TabId(2),
        })
    );
    rt.update(Instant::now());

    drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::CreateFromTabs {
            dragged_tab: TabId(1),
            target_tab: TabId(2),
        })
    );
}

#[test]
fn tab_drag_cancels_on_escape_and_window_deactivation_without_emitting() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let snapshots = vec![
        grouped_snapshot(1, None, true, false),
        grouped_snapshot(2, None, false, false),
    ];
    let rail_order = vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))];
    ui.sync_remote_panes(
        snapshots,
        Vec::new(),
        rail_order,
        Some(bridge(1)),
        None,
        &[SessionId(1), SessionId(2)],
        1200.0,
    );

    let mut rt = mount(ui.clone(), 1200, 720);
    rt.request_focus(&ui.terminal_focus());
    rt.update(Instant::now());
    let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));

    // 1. Escape cancels active drag even while terminal focus is active.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.5));
    assert!(ui.tabs().drag().is_dragging());
    key_tap(&mut rt, Key::Escape);
    assert!(!ui.tabs().drag().is_dragging());
    assert!(ui.tabs().drag().visual().read().is_none());
    drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.5));
    assert!(ui.drain_actions().is_empty());

    // 2. Window deactivation cancels active drag cleanly.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.5));
    assert!(ui.tabs().drag().is_dragging());
    ui.set_window_active(false);
    rt.update(Instant::now());
    assert!(!ui.tabs().drag().is_dragging());
    assert!(ui.tabs().drag().visual().read().is_none());
    drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.5));
    assert!(ui.drain_actions().is_empty());
}
