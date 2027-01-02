use super::*;
use harbor_app::command::{CommandSource, TabGroupCommand, command_availability};
use harbor_app::tab_model::{RailItem, TabGroupId, TabGroupSnapshot};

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
            color_tag: None,
            collapsed: false,
            persistent: true,
        },
        TabGroupSnapshot {
            id: g2,
            name: "Collapsed".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: true,
            persistent: false,
        },
    ];
    let rail_order = vec![
        RailItem::Tab(TabId(1)),
        RailItem::Group(g1),
        RailItem::Group(g2),
    ];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2), SessionId(3)],
        logical_width: 1200.0,
    });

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
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![
            grouped_snapshot(1, None, false, false),
            grouped_snapshot(2, Some(1), true, true),
        ],
        groups: vec![TabGroupSnapshot {
            id: g1,
            name: "VeryLongRepositoryGroupName".to_owned(),
            default_directory: Some("D:\\Code\\harbor".to_owned()),
            color_tag: None,
            collapsed: false,
            persistent: true,
        }],
        rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Group(g1)],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 640.0,
    });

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
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![grouped_snapshot(1, Some(1), true, false)],
        groups: vec![TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: Some("~/repo".to_owned()),
            color_tag: None,
            collapsed: false,
            persistent: true,
        }],
        rail_order: vec![RailItem::Group(g1)],
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1)],
        logical_width: 1200.0,
    });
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
    let (bridge1, _handle) = remote_bridge_with_terminal(ExternalDrawId::new(1), term);
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge1.clone()), 1200.0);
    let g1 = TabGroupId(1);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![grouped_snapshot(1, Some(1), true, false)],
        groups: vec![TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: false,
            persistent: false,
        }],
        rail_order: vec![RailItem::Group(g1)],
        active_bridge: Some(bridge1),
        layout: None,
        live_sessions: &[SessionId(1)],
        logical_width: 1200.0,
    });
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
        color_tag: None,
    }];
    let rail_order = vec![
        RailItem::Tab(TabId(1)),
        RailItem::Tab(TabId(2)),
        RailItem::Group(g1),
    ];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
        logical_width: 1200.0,
    });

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
        color_tag: None,
    }];
    let rail_order = vec![RailItem::Tab(TabId(1)), RailItem::Group(g1)];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });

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
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups: Vec::new(),
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });

    let mut rt = mount(ui.clone(), 1200, 720);
    let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));

    // Immediate release inside tab 2's center band (< 350ms dwell) emits MoveTab (reorder), not CreateFromTabs.
    drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
    drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
    assert!(
        matches!(
            *ui.tabs().drag().visual().read(),
            Some(harbor_app::tab_rail::drag::TabDragVisual {
                target: harbor_app::tab_rail::drag::TabDropTarget::UngroupedInsert { .. },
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
            + harbor_app::tab_rail::drag::HOVER_MERGE_DWELL
            + std::time::Duration::from_millis(25),
    );
    assert!(changed);
    assert!(next_deadline.is_none());
    assert_eq!(
        ui.tabs().drag().visual().read().map(|v| v.target),
        Some(harbor_app::tab_rail::drag::TabDropTarget::MergeWithTab {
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
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups: Vec::new(),
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });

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

#[test]
fn context_menu_clamps_near_bottom_right_edge_and_supports_keyboard_navigation() {
    let sink = Arc::new(Mutex::new(Vec::new()));
    let term = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(sink),
        || true,
    )));
    let (bridge1, _handle) = remote_bridge_with_terminal(ExternalDrawId::new(1), term);
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge1.clone()), 800.0);
    let g1 = TabGroupId(1);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![grouped_snapshot(1, Some(1), true, false)],
        groups: vec![TabGroupSnapshot {
            id: g1,
            name: "Repo".to_owned(),
            default_directory: None,
            color_tag: None,
            collapsed: false,
            persistent: false,
        }],
        rail_order: vec![RailItem::Group(g1)],
        active_bridge: Some(bridge1),
        layout: None,
        live_sessions: &[SessionId(1)],
        logical_width: 800.0,
    });
    let mut rt = mount(ui.clone(), 800, 600);

    // Anchor right against the bottom-right corner; menu must remain wholly inside viewport bounds.
    let focus = ui.open_group_context_menu(g1, (790.0, 590.0));
    rt.request_focus(&focus);
    rt.update(Instant::now());

    for key in [
        "group-menu-new-tab",
        "group-menu-edit",
        "group-menu-persist",
        "group-menu-collapse",
        "group-menu-delete",
    ] {
        let item_rect = find_keyed_rect(&rt, key);
        assert!(
            item_rect.min.x >= 8.0
                && item_rect.max.x <= 792.0
                && item_rect.min.y >= 8.0
                && item_rect.max.y <= 592.0,
            "context menu item '{key}' clipped outside viewport: {item_rect:?}"
        );
    }

    // ArrowDown twice selects "Rename / Edit directory" and Enter dispatches OpenEditEditor.
    key_tap(&mut rt, Key::ArrowDown);
    key_tap(&mut rt, Key::ArrowDown);
    key_tap(&mut rt, Key::Enter);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::OpenEditEditor(Some(g1)))
    );

    // End + Enter activates the last item ("Delete group").
    key_tap(&mut rt, Key::End);
    key_tap(&mut rt, Key::Enter);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::Delete(Some(g1)))
    );
}

#[cfg(test)]
mod gpu {
    use super::*;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::ext::{ExternalDrawGpu, FrameTarget, Viewport};

    fn render_workspace(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        runtime: &mut Runtime,
        viewport: Viewport,
    ) -> Vec<u8> {
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let (width, height) = viewport.physical_size;
        let target = crate::test_gpu::readback::target(
            device,
            "tab groups gpu regression",
            width,
            height,
            format,
        );
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        runtime.prepare_text(queue);
        runtime.encode_frame(
            ExternalDrawGpu::new(device, queue, format),
            &mut encoder,
            FrameTarget {
                view: &view,
                clear_color: wgpu::Color {
                    r: 0.08,
                    g: 0.09,
                    b: 0.12,
                    a: 1.0,
                },
                copy_source: None,
            },
            viewport,
            false,
        );
        crate::test_gpu::readback::read(
            device,
            queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        )
    }

    fn pixel_at(pixels: &[u8], width: u32, point: Point) -> [u8; 4] {
        let x = (point.x.max(0.0) as u32).min(width.saturating_sub(1));
        let y = point.y.max(0.0) as u32;
        let idx = ((y * width + x) * 4) as usize;
        [
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        ]
    }

    fn region_has_variance(pixels: &[u8], width: u32, rect: Rect) -> bool {
        let min_x = (rect.min.x.max(0.0) as u32) + 2;
        let max_x = ((rect.max.x as u32).min(width.saturating_sub(1))).saturating_sub(2);
        let min_y = (rect.min.y.max(0.0) as u32) + 2;
        let max_y = (rect.max.y as u32).saturating_sub(2);
        let first = pixel_at(pixels, width, Point::new(min_x as f32, min_y as f32));
        for y in (min_y..=max_y).step_by(2) {
            for x in (min_x..=max_x).step_by(3) {
                if pixel_at(pixels, width, Point::new(x as f32, y as f32)) != first {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    #[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
    fn tab_group_rail_context_menu_compact_and_hover_merge_render_across_presets() {
        let (device, queue) = crate::test_gpu::device();
        let g1 = TabGroupId(1);
        let g2 = TabGroupId(2);

        for mode in [
            AppearanceMode::Dark,
            AppearanceMode::Light,
            AppearanceMode::HighContrast,
        ] {
            let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
            ui.publish_appearance_config(AppearanceSettings {
                mode,
                reduced_transparency: if mode == AppearanceMode::HighContrast {
                    AccessibilityOverride::System
                } else {
                    AccessibilityOverride::Enabled
                },
                reduced_motion: AccessibilityOverride::Enabled,
            });
            ui.set_window_active(true);

            let snapshots = vec![
                grouped_snapshot(1, None, true, false),
                grouped_snapshot(2, None, false, false),
                grouped_snapshot(3, Some(1), false, false),
                grouped_snapshot(4, Some(2), false, true),
            ];
            let groups = vec![
                TabGroupSnapshot {
                    id: g1,
                    name: "Repo".to_owned(),
                    default_directory: None,
                    color_tag: None,
                    collapsed: false,
                    persistent: true,
                },
                TabGroupSnapshot {
                    id: g2,
                    name: "Logs".to_owned(),
                    default_directory: None,
                    color_tag: None,
                    collapsed: true,
                    persistent: false,
                },
            ];
            let rail_order = vec![
                RailItem::Tab(TabId(1)),
                RailItem::Tab(TabId(2)),
                RailItem::Group(g1),
                RailItem::Group(g2),
            ];
            ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots: snapshots.clone(),
                groups: groups.clone(),
                rail_order: rail_order.clone(),
                active_bridge: Some(bridge(1)),
                layout: None,
                live_sessions: &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
                logical_width: 1200.0,
            });

            // 1. Expanded rail with ungrouped tabs + expanded & collapsed groups.
            let expanded_vp = Viewport::new(1200, 720, 1.0);
            let mut rt = Runtime::new();
            rt.set_viewport(expanded_vp.clone());
            rt.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
            rt.set_root(tab_workspace(ui.clone(), false));
            rt.update(Instant::now());

            let header1_rect = find_keyed_rect(&rt, "tab-group-header-1");
            let tab1_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
            let tab2_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));
            let baseline = render_workspace(&device, &queue, &mut rt, expanded_vp.clone());
            assert!(
                region_has_variance(&baseline, 1200, header1_rect),
                "expanded group header must render visible content in {mode:?}"
            );

            // 2. Group context menu overlay alters rendered pixels over menu region.
            let menu_focus = ui.open_group_context_menu(g1, (48.0, 96.0));
            rt.request_focus(&menu_focus);
            rt.update(Instant::now());
            let menu_item_rect = find_keyed_rect(&rt, "group-menu-new-tab");
            let with_menu = render_workspace(&device, &queue, &mut rt, expanded_vp.clone());
            assert!(
                region_has_variance(&with_menu, 1200, menu_item_rect),
                "group context menu must render visible content in {mode:?}"
            );
            assert_ne!(
                pixel_at(&baseline, 1200, rect_point(menu_item_rect, 0.5, 0.5)),
                pixel_at(&with_menu, 1200, rect_point(menu_item_rect, 0.5, 0.5)),
                "group context menu must visibly paint over workspace in {mode:?}"
            );
            key_tap(&mut rt, Key::Escape);
            if let Some(CommandSource::Popup { generation }) =
                ui.drain_actions().first().map(|a| a.source)
            {
                assert!(ui.close_group_popup(generation));
            }
            rt.update(Instant::now());

            // 3. Hover-merge highlight changes target tab appearance when dwell expires.
            drag_press(&mut rt, rect_point(tab1_rect, 0.35, 0.5));
            drag_move(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
            let (changed, _) = ui.advance_tab_drag(
                Instant::now()
                    + harbor_app::tab_rail::drag::HOVER_MERGE_DWELL
                    + std::time::Duration::from_millis(25),
            );
            assert!(changed);
            rt.update(Instant::now());
            let with_merge = render_workspace(&device, &queue, &mut rt, expanded_vp);
            assert_ne!(
                pixel_at(&baseline, 1200, rect_point(tab2_rect, 0.5, 0.1)),
                pixel_at(&with_merge, 1200, rect_point(tab2_rect, 0.5, 0.1)),
                "hover-merge target accent border/fill must visibly render in {mode:?}"
            );
            key_tap(&mut rt, Key::Escape);
            drag_release(&mut rt, rect_point(tab2_rect, 0.35, 0.55));
            ui.drain_actions();

            // 4. Compact rail mode renders expanded & collapsed groups cleanly.
            ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots,
                groups,
                rail_order,
                active_bridge: Some(bridge(1)),
                layout: None,
                live_sessions: &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
                logical_width: 560.0,
            });
            let compact_vp = Viewport::new(560, 720, 1.0);
            rt.set_viewport(compact_vp.clone());
            rt.update(Instant::now());
            let compact_header = find_keyed_rect(&rt, "tab-group-header-1");
            let compact_pixels = render_workspace(&device, &queue, &mut rt, compact_vp);
            assert!(
                region_has_variance(&compact_pixels, 560, compact_header),
                "compact group header must render visible initials/chevron in {mode:?}"
            );
        }
    }
}

#[test]
fn tab_rail_osc7501_precedence_osc133_fallback_progress_and_non_focus_stealing_notice() {
    use harbor_app::tab_model::{CommandStatus, ProgramStatusKind, ProgressState};

    let mut t1 = grouped_snapshot(1, Some(1), true, false);
    t1.command_status = Some(CommandStatus::Finished(Some(0)));
    t1.program_status = Some(ProgramStatusKind::WaitingInput);
    t1.pending_command_status = Some(CommandStatus::Finished(Some(0)));
    t1.pending_program_status = Some(ProgramStatusKind::WaitingInput);
    t1.progress = ProgressState::Normal(Some(50));
    t1.needs_attention = true;

    let mut t2 = grouped_snapshot(2, Some(1), false, false);
    t2.command_status = Some(CommandStatus::Finished(Some(1)));
    t2.program_status = Some(ProgramStatusKind::Error);
    t2.pending_command_status = Some(CommandStatus::Finished(Some(1)));
    t2.pending_program_status = Some(ProgramStatusKind::Error);
    t2.progress = ProgressState::Hidden;

    let groups = vec![TabGroupSnapshot {
        id: TabGroupId(1),
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: false,
        persistent: false,
    }];
    let rail_order = vec![RailItem::Group(TabGroupId(1))];
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1.clone(), t2.clone()],
        groups: groups.clone(),
        rail_order: rail_order.clone(),
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    let mut rt = mount(ui.clone(), 1200, 720);

    // OSC 7501 badge and OSC 9;4 progress bar are rendered on t1; t2 has no progress bar.
    assert!(has_keyed(&rt, "tab-program-status-1"));
    assert!(has_keyed(&rt, "tab-attention-1"));
    assert!(has_keyed(&rt, "tab-progress-1"));
    assert!(has_keyed(&rt, "tab-program-status-2"));
    assert!(!has_keyed(&rt, "tab-progress-2"));

    let delta = rt.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let badge_1_rect = find_keyed_rect(&rt, "tab-program-status-1");
    let badge_2_rect = find_keyed_rect(&rt, "tab-program-status-2");
    assert!(items.iter().any(|item| matches!(
        item.primitive,
        Primitive::Icon {
            icon: LucideIcon::Bell,
            rect,
            ..
        } if badge_1_rect.contains(rect.min)
    )));
    assert!(items.iter().any(|item| matches!(
        item.primitive,
        Primitive::Icon {
            icon: LucideIcon::TriangleAlert,
            rect,
            ..
        } if badge_2_rect.contains(rect.min)
    )));
    assert!(!items.iter().any(|item| matches!(
        &item.primitive,
        Primitive::Text { text, .. } if matches!(text.as_ref(), "?" | "!")
    )));

    // Collapsed group rolls up waiting_input > error and surfaces attention indicator.
    let collapsed_groups = vec![TabGroupSnapshot {
        id: TabGroupId(1),
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: true,
        persistent: false,
    }];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1.clone(), t2.clone()],
        groups: collapsed_groups,
        rail_order: rail_order.clone(),
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "tab-group-program-status-1"));
    assert!(has_keyed(&rt, "tab-group-attention-1"));

    // Returning OSC 7501 to Idle/None and clearing pending badges stops them from bubbling up to
    // the collapsed group header while raw command_status stays intact for tooltips.
    t1.program_status = Some(ProgramStatusKind::Idle);
    t1.pending_program_status = None;
    t1.pending_command_status = None;
    t1.progress = ProgressState::Hidden;
    t1.needs_attention = false;
    t2.program_status = None;
    t2.pending_program_status = None;
    t2.pending_command_status = None;
    let collapsed_after_clear = vec![TabGroupSnapshot {
        id: TabGroupId(1),
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: None,
        collapsed: true,
        persistent: false,
    }];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1.clone(), t2.clone()],
        groups: collapsed_after_clear,
        rail_order: rail_order.clone(),
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt.update(Instant::now());
    assert!(!has_keyed(&rt, "tab-group-program-status-1"));
    assert!(!has_keyed(&rt, "tab-group-attention-1"));
    let cleared_group_delta = rt.pending_delta().unwrap();
    let cleared_group_items: Vec<_> = cleared_group_delta
        .added
        .iter()
        .chain(&cleared_group_delta.modified)
        .collect();
    assert!(!cleared_group_items.iter().any(|item| matches!(
        item.primitive,
        Primitive::Icon {
            icon: LucideIcon::X | LucideIcon::Check | LucideIcon::Ellipsis,
            rect,
            ..
        } if rect.size() == harbor_widget::layout::Size::new(12.0, 12.0)
    )));

    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1, t2],
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt.update(Instant::now());
    assert!(!has_keyed(&rt, "tab-program-status-1"));
    assert!(!has_keyed(&rt, "tab-program-status-2"));
    assert!(!has_keyed(&rt, "tab-progress-1"));
    assert!(!has_keyed(&rt, "tab-attention-1"));

    // Foreground terminal notification renders in NotificationCard without stealing focus.
    let focus_before = rt.input().focused();
    ui.publish_terminal_notification(Some("Agent".to_owned()), "Build succeeded".to_owned());
    rt.update(Instant::now());
    assert_eq!(rt.input().focused(), focus_before);
}

#[test]
fn color_tagged_group_header_and_member_tab_accept_clicks() {
    use harbor_app::tab_model::TabColorTag;

    let gid = TabGroupId(1);
    let t1 = grouped_snapshot(1, Some(1), true, false);
    let t2 = grouped_snapshot(2, Some(1), false, false);
    let groups = vec![TabGroupSnapshot {
        id: gid,
        name: "Agents".to_owned(),
        default_directory: None,
        color_tag: Some(TabColorTag::Blue),
        collapsed: false,
        persistent: false,
    }];
    let rail_order = vec![RailItem::Group(gid)];
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![t1, t2],
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    let mut rt = mount(ui.clone(), 1200, 720);
    rt.update(Instant::now());

    let header = find_keyed_rect(&rt, "tab-group-header-1");
    let header_center = Point::new(
        header.min.x + header.size().width / 2.0,
        header.min.y + header.size().height / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            header_center,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    assert_eq!(
        ui.drain_actions(),
        [AppCommandRequest {
            command: AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(gid))),
            focus: TabFocusPolicy::PreserveRail,
            source: CommandSource::Direct,
        }],
        "clicking color-tagged group header must toggle collapse"
    );

    let member = find_keyed_rect(&rt, "terminal-tab-2");
    let member_center = Point::new(
        member.min.x + member.size().width / 2.0,
        member.min.y + member.size().height / 2.0,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            member_center,
            phase,
            PointerButton::Left,
            2,
        )));
    }
    assert_eq!(
        ui.drain_actions(),
        [AppCommandRequest::rail(TabCommand::Activate(TabId(2)))],
        "clicking group member tab inheriting group color tag must activate it"
    );
}

#[test]
fn group_drag_reorders_groups_and_preserves_header_interactions() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 1200.0);
    let g1 = TabGroupId(1);
    let g2 = TabGroupId(2);
    let mut pinned = grouped_snapshot(1, None, true, false);
    pinned.pinned = true;
    let snapshots = vec![
        pinned,
        grouped_snapshot(2, Some(1), false, false),
        grouped_snapshot(3, Some(1), false, false),
        grouped_snapshot(4, Some(2), false, false),
    ];
    let groups = vec![
        TabGroupSnapshot {
            id: g1,
            name: "Alpha".to_owned(),
            collapsed: false,
            persistent: false,
            default_directory: None,
            color_tag: None,
        },
        TabGroupSnapshot {
            id: g2,
            name: "Beta".to_owned(),
            collapsed: true,
            persistent: false,
            default_directory: None,
            color_tag: None,
        },
    ];
    let rail_order = vec![
        RailItem::Tab(TabId(1)),
        RailItem::Group(g1),
        RailItem::Group(g2),
    ];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
        logical_width: 1200.0,
    });

    let mut rt = mount(ui.clone(), 1200, 720);
    let pinned_rect = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(1)));
    let g1_header = find_keyed_rect(&rt, &format!("tab-group-header-{g1}"));
    let g1_tab2 = find_keyed_rect(&rt, &format!("terminal-tab-{}", TabId(2)));
    let g1_add = find_keyed_rect(&rt, &format!("tab-group-add-{g1}"));
    let g2_header = find_keyed_rect(&rt, &format!("tab-group-header-{g2}"));

    // 1. Small movement (< 6dp) toggles collapse instead of dragging.
    let g1_start = rect_point(g1_header, 0.35, 0.5);
    drag_press(&mut rt, g1_start);
    drag_move(&mut rt, Point::new(g1_start.x, g1_start.y + 3.0));
    drag_release(&mut rt, Point::new(g1_start.x, g1_start.y + 3.0));
    assert!(!ui.tabs().drag().is_dragging());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(g1)))
    );

    // 2. Dragging from '+' zone does not initiate drag, and clicking '+' dispatches NewInGroup.
    let add_center = rect_point(g1_add, 0.5, 0.5);
    drag_press(&mut rt, add_center);
    drag_move(&mut rt, Point::new(add_center.x, add_center.y + 12.0));
    assert!(!ui.tabs().drag().is_dragging());
    drag_release(&mut rt, Point::new(add_center.x, add_center.y + 12.0));
    assert!(ui.drain_actions().is_empty());
    click(&mut rt, add_center, PointerButton::Left);
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Tab(TabCommand::NewInGroup(g1))
    );

    // 3. Right-click on group header opens group context menu.
    click(
        &mut rt,
        rect_point(g2_header, 0.35, 0.5),
        PointerButton::Right,
    );
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert!(matches!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::OpenContextMenu { group_id, .. }) if group_id == g2
    ));

    // 4. Dragging g2 over g1's expanded member tab 2 (upper half of g1 block) targets index 1 with g1 top indicator.
    drag_press(&mut rt, rect_point(g2_header, 0.35, 0.5));
    drag_move(&mut rt, rect_point(g1_tab2, 0.35, 0.2));
    assert!(ui.tabs().drag().is_dragging());
    let visual = ui.tabs().drag().visual().read().expect("drag visual");
    assert_eq!(
        visual.dragged,
        harbor_app::tab_rail::drag::DraggedRailItem::Group(g2)
    );
    assert_eq!(
        visual.target,
        harbor_app::tab_rail::drag::TabDropTarget::GroupReorder { index: 1 }
    );
    assert_eq!(visual.indicator_y, Some(g1_header.min.y));
    drag_release(&mut rt, rect_point(g1_tab2, 0.35, 0.2));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveGroup {
            group_id: g2,
            index: 1,
        })
    );

    // 5. Dragging g2 above pinned ungrouped tab 1 clamps to index 1 (below pinned zone).
    drag_press(&mut rt, rect_point(g2_header, 0.35, 0.5));
    drag_move(&mut rt, rect_point(pinned_rect, 0.35, 0.1));
    assert_eq!(
        ui.tabs().drag().visual().read().map(|v| v.target),
        Some(harbor_app::tab_rail::drag::TabDropTarget::GroupReorder { index: 1 })
    );
    drag_release(&mut rt, rect_point(pinned_rect, 0.35, 0.1));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveGroup {
            group_id: g2,
            index: 1,
        })
    );

    // 6. Subsequent click on g2 still toggles collapse cleanly.
    click(
        &mut rt,
        rect_point(g2_header, 0.35, 0.5),
        PointerButton::Left,
    );
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(g2)))
    );
}

#[test]
fn group_drag_works_in_compact_flyout() {
    let ui = WorkspaceUiController::new(Vec::new(), Some(bridge(1)), 700.0);
    let g1 = TabGroupId(1);
    let g2 = TabGroupId(2);
    let snapshots = vec![
        grouped_snapshot(1, Some(1), true, false),
        grouped_snapshot(2, Some(2), false, false),
    ];
    let groups = vec![
        TabGroupSnapshot {
            id: g1,
            name: "Alpha".to_owned(),
            collapsed: true,
            persistent: false,
            default_directory: None,
            color_tag: None,
        },
        TabGroupSnapshot {
            id: g2,
            name: "Beta".to_owned(),
            collapsed: true,
            persistent: false,
            default_directory: None,
            color_tag: None,
        },
    ];
    let rail_order = vec![RailItem::Group(g1), RailItem::Group(g2)];
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots,
        groups,
        rail_order,
        active_bridge: Some(bridge(1)),
        layout: None,
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 700.0,
    });

    let mut rt = mount(ui.clone(), 700, 600);
    let t0 = Instant::now();
    ui.tabs().hover().set_trigger_hovered(true, t0, false);
    assert_eq!(
        ui.advance_rail_hover(t0 + Duration::from_millis(150)),
        (true, None)
    );
    rt.update(t0 + Duration::from_millis(150));
    rt.update(t0 + Duration::from_millis(400));

    let g1_flyout = find_keyed_rect(&rt, &format!("flyout-tab-group-header-{g1}"));
    let g2_flyout = find_keyed_rect(&rt, &format!("flyout-tab-group-header-{g2}"));

    drag_press(&mut rt, rect_point(g2_flyout, 0.35, 0.5));
    drag_move(&mut rt, rect_point(g1_flyout, 0.35, 0.2));
    assert!(ui.tabs().drag().is_dragging());
    assert_eq!(
        ui.tabs().drag().visual().read().map(|v| v.target),
        Some(harbor_app::tab_rail::drag::TabDropTarget::GroupReorder { index: 0 })
    );
    drag_release(&mut rt, rect_point(g1_flyout, 0.35, 0.2));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Group(TabGroupCommand::MoveGroup {
            group_id: g2,
            index: 0,
        })
    );
}
