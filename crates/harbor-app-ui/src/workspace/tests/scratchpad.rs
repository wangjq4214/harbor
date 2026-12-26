use super::*;
use harbor_app::confirmation::ConfirmationRequest;
use harbor_app::scratchpad::{ScratchpadMetadata, ScratchpadRect, ScratchpadVisibility};
use harbor_app::tab_view::RailPresentation;
use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
use harbor_widget::CursorEffect;
use harbor_widget::CursorShape;

fn fiber_rect(runtime: &Runtime, key: &str) -> Option<Rect> {
    fiber_ids(runtime).into_iter().find_map(|id| {
        let f = runtime.arena().get(id)?;
        f.key()
            .is_some_and(|k| k.text() == key)
            .then(|| f.layout_rect())
            .flatten()
    })
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
}

fn fiber_index(runtime: &Runtime, key: &str) -> Option<usize> {
    fiber_ids(runtime).into_iter().position(|id| {
        runtime
            .arena()
            .get(id)
            .and_then(|f| f.key())
            .is_some_and(|k| k.text() == key)
    })
}

type CapturedBytes = Arc<Mutex<Vec<u8>>>;

fn scratchpad_fixture(
    viewport_w: u32,
    viewport_h: u32,
) -> (WorkspaceUiController, Runtime, CapturedBytes, CapturedBytes) {
    let ws_bytes = Arc::new(Mutex::new(Vec::new()));
    #[allow(clippy::arc_with_non_send_sync)]
    let ws_term = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        8,
        40,
        std::io::empty(),
        Writer(Arc::clone(&ws_bytes)),
        || true,
    )));
    let (ws_bridge, ws_handle) = remote_bridge_with_terminal(1, Arc::clone(&ws_term));
    sync_remote_projection(&ws_term, &ws_handle, 1);

    let sp_bytes = Arc::new(Mutex::new(Vec::new()));
    #[allow(clippy::arc_with_non_send_sync)]
    let sp_term = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        8,
        40,
        std::io::empty(),
        Writer(Arc::clone(&sp_bytes)),
        || true,
    )));
    let (sp_bridge, sp_handle) = remote_bridge_with_terminal(99, Arc::clone(&sp_term));
    sync_remote_projection(&sp_term, &sp_handle, 1);

    let controller = WorkspaceUiController::new(
        vec![snapshot(1, true, false)],
        Some(ws_bridge),
        viewport_w as f64,
    );
    controller.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Disabled,
    });
    controller.set_window_active(true);

    let t0 = Instant::now();
    controller.scratchpad().request_open_on_attach();
    controller.scratchpad().sync_session(
        Some(ScratchpadMetadata {
            session_id: SessionId(99),
            title: "pwsh".to_owned(),
            unread: false,
            needs_attention: false,
        }),
        Some(sp_bridge),
        t0,
    );

    let mut runtime = mount(controller.clone(), viewport_w, viewport_h);
    let fx = runtime.request_focus(&controller.scratchpad().focus_handle());
    assert!(fx.request_redraw, "scratchpad focus must resolve");
    assert!(
        runtime.input().focused().is_some(),
        "scratchpad fiber must be focused"
    );
    runtime.update(t0);
    (controller, runtime, ws_bytes, sp_bytes)
}

#[test]
fn expanded_scratchpad_layers_below_popups_routes_escape_to_pty_and_collapses_on_outside_click() {
    let (ui, mut runtime, ws_bytes, sp_bytes) = scratchpad_fixture(1000, 640);
    assert!(ui.scratchpad().is_expanded());
    assert!(fiber_rect(&runtime, "scratchpad-floating-window").is_some());
    assert!(fiber_rect(&runtime, "scratchpad-corner-pill-glass").is_none());

    // Pressing Esc while focused routes directly to the scratchpad PTY without collapsing or leaking.
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    assert!(ui.scratchpad().is_expanded());
    assert_eq!(*sp_bytes.lock().unwrap(), b"\x1b");
    assert!(ws_bytes.lock().unwrap().is_empty());
    assert!(ui.drain_actions().is_empty());

    // Opening Command Palette and Confirmation Overlay mounts above the scratchpad without collapsing it.
    let palette_focus = ui.open_palette();
    runtime.request_focus(&palette_focus);
    runtime.update(Instant::now());
    assert!(ui.scratchpad().is_expanded());
    assert!(ui.palette_is_open());
    let sp_idx = fiber_index(&runtime, "scratchpad-expanded-portal").expect("scratchpad portal");
    let palette_idx = fiber_index(&runtime, "command-palette").expect("command palette");
    // `fiber_ids` pops children in reverse declaration order, so an earlier index means later/higher paint order.
    assert!(
        palette_idx < sp_idx,
        "PopupSlot modal must mount after/above scratchpad portal (palette_idx={palette_idx}, sp_idx={sp_idx})"
    );
    // Clicking outside the palette while open over the scratchpad hits the palette barrier (closing palette),
    // never collapsing the scratchpad underneath.
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(10.0, 10.0),
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    let palette_actions = ui.drain_actions();
    assert!(
        palette_actions
            .iter()
            .all(|a| a.command != AppCommand::MinimizeScratchpad),
        "Modal barrier above scratchpad must intercept outside clicks without minimizing scratchpad: {palette_actions:?}"
    );
    assert!(ui.scratchpad().is_expanded());
    let palette_gen = ui.store.state().read().popups.generation().unwrap();
    ui.close_palette(palette_gen);

    let (conf_gen, conf_focus) =
        ui.open_confirmation(ConfirmationRequest::paste(2, "line1\nline2".into()));
    runtime.request_focus(&conf_focus);
    runtime.update(Instant::now());
    assert!(ui.scratchpad().is_expanded());
    assert!(ui.confirmation_is_open());
    ui.close_confirmation(conf_gen);
    runtime.request_focus(&ui.scratchpad().focus_handle());
    runtime.update(Instant::now());

    // Clicking inside the floating window padding must NOT collapse the scratchpad.
    let win_rect = fiber_rect(&runtime, "scratchpad-floating-window").expect("window rect");
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(win_rect.min.x + 12.0, win_rect.min.y + 12.0),
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(win_rect.min.x + 12.0, win_rect.min.y + 12.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    assert!(ui.drain_actions().is_empty());

    // Clicking outside the floating window on the underlying workspace triggers MinimizeScratchpad.
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(10.0, 10.0),
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, AppCommand::MinimizeScratchpad);
}

#[test]
fn header_buttons_drag_and_8way_resize_cursors_clamp_to_viewport() {
    let (ui, mut runtime, _ws_bytes, _sp_bytes) = scratchpad_fixture(1000, 640);

    // Header buttons dispatch Minimize, Promote, Close.
    for (key, expected_cmd) in [
        ("scratchpad-minimize-button", AppCommand::MinimizeScratchpad),
        (
            "scratchpad-promote-button",
            AppCommand::PromoteScratchpadToTab,
        ),
        ("scratchpad-close-button", AppCommand::CloseScratchpad),
    ] {
        let rect = fiber_rect(&runtime, key).expect(key);
        let center = Point::new(
            (rect.min.x + rect.max.x) * 0.5,
            (rect.min.y + rect.max.y) * 0.5,
        );
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1, "expected click action for {key}");
        assert_eq!(actions[0].command, expected_cmd);
    }

    // Hovering drag bar shows Grab cursor; dragging updates rect clamped to window.
    let drag_rect = fiber_rect(&runtime, "scratchpad-drag-bar").expect("drag bar rect");
    let drag_start = Point::new(
        (drag_rect.min.x + drag_rect.max.x) * 0.5,
        (drag_rect.min.y + drag_rect.max.y) * 0.5,
    );
    let hover_fx = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        drag_start,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    assert_eq!(hover_fx.cursor, Some(CursorEffect::Set(CursorShape::Grab)));

    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        drag_start,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(drag_start.x + 2000.0, drag_start.y + 2000.0),
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(drag_start.x + 2000.0, drag_start.y + 2000.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());
    let clamped = ui.scratchpad().effective_rect(1000.0, 640.0);
    assert!(clamped.x + clamped.width <= 1000.0 - 8.0 + 0.1);
    assert!(clamped.y + clamped.height <= 640.0 - 8.0 + 0.1);

    // Reset to centered bounds so all 8 resize edges are accessible inside viewport.
    ui.scratchpad().set_rect(
        ScratchpadRect {
            x: 200.0,
            y: 120.0,
            width: 500.0,
            height: 300.0,
        },
        1000.0,
        640.0,
    );
    runtime.update(Instant::now());

    for (tag, expected_cursor) in [
        ("n", CursorShape::ResizeVertical),
        ("s", CursorShape::ResizeVertical),
        ("w", CursorShape::ResizeHorizontal),
        ("e", CursorShape::ResizeHorizontal),
        ("nw", CursorShape::ResizeNwse),
        ("se", CursorShape::ResizeNwse),
        ("ne", CursorShape::ResizeNesw),
        ("sw", CursorShape::ResizeNesw),
    ] {
        // Move over the neutral terminal body first so identical adjacent cursors (e.g. n -> s)
        // emit a fresh CursorEffect::Set transition.
        let _ = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(450.0, 270.0),
            PointerPhase::Move,
            PointerButton::Left,
            0,
        )));
        let key = format!("scratchpad-resize-region-{tag}");
        let rect = fiber_rect(&runtime, &key).expect(&key);
        let center = Point::new(
            (rect.min.x + rect.max.x) * 0.5,
            (rect.min.y + rect.max.y) * 0.5,
        );
        let fx = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Move,
            PointerButton::Left,
            0,
        )));
        assert_eq!(
            fx.cursor,
            Some(CursorEffect::Set(expected_cursor)),
            "resize handle {tag} cursor mismatch"
        );
    }

    // Drag SouthEast corner to resize and verify bounds update.
    let se_rect = fiber_rect(&runtime, "scratchpad-resize-region-se").expect("se rect");
    let se_center = Point::new(
        (se_rect.min.x + se_rect.max.x) * 0.5,
        (se_rect.min.y + se_rect.max.y) * 0.5,
    );
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        se_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(se_center.x + 80.0, se_center.y + 40.0),
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(se_center.x + 80.0, se_center.y + 40.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());
    let resized = ui.scratchpad().effective_rect(1000.0, 640.0);
    assert!((resized.width - 580.0).abs() < 1.0);
    assert!((resized.height - 340.0).abs() < 1.0);
}

#[test]
fn minimized_bottom_right_pill_coexists_with_hidden_rail_fades_on_idle_and_restores_on_click() {
    let (ui, mut runtime, _ws_bytes, _sp_bytes) = scratchpad_fixture(1000, 640);
    let t0 = Instant::now();

    // Put Tab Rail into Hidden mode (top-left) and minimize scratchpad (bottom-right).
    assert!(ui.tabs().toggle_hidden());
    assert_eq!(
        ui.tabs().state().read().presentation,
        RailPresentation::Hidden
    );
    assert!(ui.scratchpad().minimize(t0));
    assert_eq!(
        ui.scratchpad().state().read().visibility,
        ScratchpadVisibility::Minimized
    );
    runtime.update(t0);

    let rail_btn = fiber_rect(&runtime, "hidden-rail-button").expect("hidden rail button");
    let sp_pill = fiber_rect(&runtime, "scratchpad-corner-pill-glass").expect("scratchpad pill");
    assert!(rail_btn.max.x < 100.0 && rail_btn.max.y < 100.0);
    assert!(
        (sp_pill.max.x - 992.0).abs() < 1.0 && (sp_pill.max.y - 632.0).abs() < 1.0,
        "corner pill must sit at bottom-right (End, End, 8dp): {sp_pill:?}"
    );
    assert!(!rects_overlap(rail_btn, sp_pill));

    // Even when Hidden Tab Rail expands into its left-edge popover, it never overlaps the bottom-right pill.
    ui.tabs().hover().set_trigger_hovered(true, t0, false);
    let (_changed, _) = ui.advance_rail_hover(t0 + Duration::from_millis(200));
    runtime.update(t0 + Duration::from_millis(450));
    if let Some(popover) = fiber_rect(&runtime, "hidden-rail-popover") {
        assert!(!rects_overlap(popover, sp_pill));
    }
    ui.tabs().hover().dismiss_immediately();

    // After 2500ms idle, corner pill transitions to idle ghost (220ms EaseInOut).
    let (idle_changed, _) = ui
        .scratchpad()
        .advance_idle(t0 + harbor_app::rail_hover::HIDDEN_BUTTON_IDLE_DELAY);
    assert!(idle_changed);
    assert!(ui.scratchpad().is_idle());
    runtime.update(t0 + Duration::from_millis(2800));

    // Activity/unread wakes the corner pill and shows the activity dot.
    let t_wake = t0 + Duration::from_millis(3000);
    ui.scratchpad().sync_session(
        Some(ScratchpadMetadata {
            session_id: SessionId(99),
            title: "pwsh".to_owned(),
            unread: true,
            needs_attention: false,
        }),
        ui.scratchpad().bridge(),
        t_wake,
    );
    assert!(!ui.scratchpad().is_idle());
    runtime.update(t_wake);
    assert!(fiber_rect(&runtime, "scratchpad-pill-activity-dot").is_some());

    // Clicking the bottom-right pill dispatches ToggleScratchpad.
    let sp_pill = fiber_rect(&runtime, "scratchpad-corner-pill-glass").expect("scratchpad pill");
    let pill_center = Point::new(
        (sp_pill.min.x + sp_pill.max.x) * 0.5,
        (sp_pill.min.y + sp_pill.max.y) * 0.5,
    );
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        pill_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        pill_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, AppCommand::ToggleScratchpad);

    // Opaque / HighContrast / reduced_motion fallbacks degrade cleanly without BackdropMaterial.
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::HighContrast,
        reduced_transparency: AccessibilityOverride::Enabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    runtime.update(t_wake + Duration::from_millis(10));
    let delta = runtime.pending_delta().unwrap();
    assert!(
        !delta
            .added
            .iter()
            .chain(&delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Backdrop {
                    material: Some(_),
                    ..
                }
            )),
        "HighContrast/opaque mode must not emit BackdropMaterial on corner pill"
    );
}

#[test]
fn multi_frame_rebuild_drag_and_resize_preserve_cumulative_delta() {
    let (ui, mut runtime, _ws_bytes, _sp_bytes) = scratchpad_fixture(1000, 640);
    let initial = ScratchpadRect {
        x: 200.0,
        y: 120.0,
        width: 500.0,
        height: 300.0,
    };
    ui.scratchpad().set_rect(initial, 1000.0, 640.0);
    runtime.update(Instant::now());

    // Drag from the expanded top header padding area (below the 5dp north resize strip and
    // right of the 10dp north-west corner handle) across multiple Move frames with
    // runtime.update() on every frame, simulating touchpad input.
    let drag_rect = fiber_rect(&runtime, "scratchpad-drag-bar").expect("drag bar rect");
    let drag_start = Point::new(drag_rect.min.x + 12.0, drag_rect.min.y + 5.5);
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        drag_start,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    for (dx, dy) in [(12.0, 8.0), (24.0, 16.0), (36.0, 24.0), (48.0, 32.0)] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(drag_start.x + dx, drag_start.y + dy),
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
    }
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(drag_start.x + 48.0, drag_start.y + 32.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());

    let moved = ui.scratchpad().effective_rect(1000.0, 640.0);
    assert!(
        (moved.x - (initial.x + 48.0)).abs() < 0.5 && (moved.y - (initial.y + 32.0)).abs() < 0.5,
        "multi-frame rebuild drag lost delta: expected ({}, {}), got ({}, {})",
        initial.x + 48.0,
        initial.y + 32.0,
        moved.x,
        moved.y
    );

    // Resize SouthEast across multiple Move frames with runtime.update() after every move.
    let se_rect = fiber_rect(&runtime, "scratchpad-resize-region-se").expect("se resize rect");
    let se_start = Point::new(
        (se_rect.min.x + se_rect.max.x) * 0.5,
        (se_rect.min.y + se_rect.max.y) * 0.5,
    );
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        se_start,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    for (dx, dy) in [(20.0, 10.0), (40.0, 20.0), (60.0, 30.0)] {
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(se_start.x + dx, se_start.y + dy),
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
    }
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(se_start.x + 60.0, se_start.y + 30.0),
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    runtime.update(Instant::now());

    let resized = ui.scratchpad().effective_rect(1000.0, 640.0);
    assert!(
        (resized.width - (initial.width + 60.0)).abs() < 0.5
            && (resized.height - (initial.height + 30.0)).abs() < 0.5,
        "multi-frame rebuild resize lost delta: expected ({}, {}), got ({}, {})",
        initial.width + 60.0,
        initial.height + 30.0,
        resized.width,
        resized.height
    );
}

#[test]
fn inner_terminal_card_clips_concentric_rounded_corners_and_inherits_terminal_palette() {
    use harbor_config::{Palette, Rgba};
    use harbor_widget::{ClipBehavior, Paint, scene::primitive::Color};

    let (ui, mut runtime, _ws_bytes, _sp_bytes) = scratchpad_fixture(1000, 640);
    let card_rect = fiber_rect(&runtime, "scratchpad-terminal-card").expect("terminal card rect");
    let init_delta = runtime.pending_delta().expect("initial scene delta");

    // Verify concentric 6dp AntiAlias rounded clip around the scratchpad External surface.
    let external = init_delta
        .added
        .iter()
        .find(|item| matches!(item.primitive, Primitive::External { draw, .. } if draw == 99))
        .expect("scratchpad External primitive");
    let innermost_clip = external.clips.last().expect("terminal card clip");
    assert_eq!(innermost_clip.behavior(), ClipBehavior::AntiAlias);
    assert_eq!(innermost_clip.radii().as_array(), [6.0, 6.0, 6.0, 6.0]);
    assert_eq!(innermost_clip.rect(), card_rect);

    // Switch to Light appearance and publish a custom translucent terminal palette;
    // the inner card must emit an opaque backing Quad matching the terminal RGB (not washed-out glass).
    let palette_a = Palette {
        background: Rgba::from_rgba8(0x12, 0x34, 0x56, 0xD9),
        ..Palette::default()
    };
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Light,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Disabled,
    });
    ui.publish_terminal_palette(palette_a);
    runtime.update(Instant::now());

    let expected_a = Color::from_srgb_u8(0x12, 0x34, 0x56, 0xFF);
    let light_delta = runtime.pending_delta().expect("light palette scene delta");
    assert!(
        light_delta
            .added
            .iter()
            .chain(&light_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    paint: Paint::Solid(color),
                    corner_radii,
                } if rect == card_rect
                    && corner_radii == [6.0, 6.0, 6.0, 6.0]
                    && (color.r - expected_a.r).abs() < 1e-5
                    && (color.g - expected_a.g).abs() < 1e-5
                    && (color.b - expected_a.b).abs() < 1e-5
                    && (color.a - 1.0).abs() < 1e-5
            )),
        "expected opaque 6dp rounded backing Quad matching terminal palette_a under Light glass"
    );

    // Hot-reloading terminal palette updates the inner card backing immediately.
    let palette_b = Palette {
        background: Rgba::from_rgba8(0xAB, 0xCD, 0xEF, 0x80),
        ..Palette::default()
    };
    ui.publish_terminal_palette(palette_b);
    runtime.update(Instant::now());

    let expected_b = Color::from_srgb_u8(0xAB, 0xCD, 0xEF, 0xFF);
    let reload_delta = runtime
        .pending_delta()
        .expect("reloaded palette scene delta");
    assert!(
        reload_delta
            .added
            .iter()
            .chain(&reload_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Quad {
                    rect,
                    paint: Paint::Solid(color),
                    corner_radii,
                } if rect == card_rect
                    && corner_radii == [6.0, 6.0, 6.0, 6.0]
                    && (color.r - expected_b.r).abs() < 1e-5
                    && (color.g - expected_b.g).abs() < 1e-5
                    && (color.b - expected_b.b).abs() < 1e-5
                    && (color.a - 1.0).abs() < 1e-5
            )),
        "expected hot-reloaded terminal palette_b backing Quad"
    );
}

mod gpu {
    use super::*;
    use harbor_widget::renderer::FrameTarget;
    use harbor_widget::scene::primitive::ExternalDrawGpu;

    #[test]
    #[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
    fn scratchpad_expanded_portal_and_minimized_pill_render_across_appearance_presets() {
        let (device, queue) = crate::test_gpu::device();
        let viewport = Viewport::new(1000, 700, 1.0);
        let format = wgpu::TextureFormat::Bgra8Unorm;

        for (mode, reduced_transparency) in [
            (AppearanceMode::Dark, AccessibilityOverride::Disabled),
            (AppearanceMode::Light, AccessibilityOverride::Disabled),
            (AppearanceMode::HighContrast, AccessibilityOverride::Enabled),
            (AppearanceMode::Dark, AccessibilityOverride::Enabled),
        ] {
            for minimized in [false, true] {
                let b1 = bridge(1);
                let sp_bridge = bridge(99);
                let ui =
                    WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(b1), 1000.0);
                ui.publish_appearance_config(AppearanceSettings {
                    mode,
                    reduced_transparency,
                    reduced_motion: AccessibilityOverride::Enabled,
                });
                ui.set_window_active(true);

                let t0 = Instant::now();
                ui.scratchpad().request_open_on_attach();
                ui.scratchpad().sync_session(
                    Some(ScratchpadMetadata {
                        session_id: SessionId(99),
                        title: "Scratchpad".to_owned(),
                        unread: minimized,
                        needs_attention: false,
                    }),
                    Some(sp_bridge),
                    t0,
                );
                if minimized {
                    assert!(ui.scratchpad().minimize(t0));
                }

                let mut rt = Runtime::new();
                rt.set_viewport(viewport.clone());
                rt.init_renderer(&device, format);
                rt.set_root(tab_workspace(ui.clone(), false));
                rt.update(t0);

                let target_key = if minimized {
                    "scratchpad-corner-pill-glass"
                } else {
                    "scratchpad-floating-window"
                };
                let target_rect = fiber_rect(&rt, target_key).expect(target_key);

                let target = crate::test_gpu::readback::target(
                    &device,
                    "scratchpad render",
                    1000,
                    700,
                    format,
                );
                let view = target.create_view(&Default::default());
                let mut encoder = device.create_command_encoder(&Default::default());
                rt.prepare_text(&queue);
                rt.encode_frame(
                    ExternalDrawGpu::new(&device, &queue, format),
                    &mut encoder,
                    FrameTarget {
                        view: &view,
                        clear_color: wgpu::Color::BLACK,
                        copy_source: None,
                    },
                    viewport.clone(),
                    false,
                );
                let pixels = crate::test_gpu::readback::read(
                    &device,
                    &queue,
                    encoder,
                    &target,
                    crate::test_gpu::readback::Rows::Tight,
                );

                let min_x = (target_rect.min.x.max(0.0) as u32) + 2;
                let max_x = (target_rect.max.x as u32).min(998);
                let min_y = (target_rect.min.y.max(0.0) as u32) + 2;
                let max_y = (target_rect.max.y as u32).min(698);
                let pixel_at = |x: u32, y: u32| -> [u8; 4] {
                    let idx = ((y * 1000 + x) * 4) as usize;
                    [
                        pixels[idx],
                        pixels[idx + 1],
                        pixels[idx + 2],
                        pixels[idx + 3],
                    ]
                };
                let first = pixel_at(min_x, min_y);
                let has_variance = (min_y..=max_y)
                    .step_by(2)
                    .any(|y| (min_x..=max_x).step_by(2).any(|x| pixel_at(x, y) != first));
                assert!(
                    has_variance,
                    "expected visible pixels for {target_key} in {mode:?} / reduced_transparency={reduced_transparency:?}"
                );
            }
        }
    }
}

#[test]
fn scratchpad_search_bar_isolation_non_collapse_and_narrow_bounds() {
    let (ui, mut runtime, _ws_bytes, sp_bytes) = scratchpad_fixture(1000, 640);

    // Open a main workspace search in PopupSlot before opening scratchpad search.
    ui.open_search(SessionId(1));
    ui.store
        .state()
        .read()
        .popups
        .get::<harbor_app::workspace::SearchUiState>()
        .expect("main search open")
        .input
        .set_text("main-query");
    ui.publish_search_status("2 / 5");
    runtime.request_focus(&ui.scratchpad().focus_handle());
    runtime.update(Instant::now());

    // Ctrl+F while expanded and focused dispatches SearchOpen (not leaking to PTY).
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('f'),
        Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        },
    )));
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, AppCommand::SearchOpen);
    assert!(sp_bytes.lock().unwrap().is_empty());

    // Open scratchpad search and verify main workspace PopupSlot search is undisturbed.
    let sp_search_focus = ui
        .scratchpad()
        .open_search()
        .expect("open scratchpad search");
    runtime.request_focus(&sp_search_focus);
    runtime.update(Instant::now());
    assert!(ui.scratchpad().is_search_open());
    assert_eq!(ui.search_query(), Some((SessionId(1), "main-query".into())));
    assert_eq!(
        ui.store
            .state()
            .read()
            .popups
            .get::<harbor_app::workspace::SearchUiState>()
            .unwrap()
            .status,
        "2 / 5"
    );

    // Search bar renders top-right inside floating window with no scope cycle button.
    let win_rect = fiber_rect(&runtime, "scratchpad-floating-window").expect("window rect");
    let bar_rect = fiber_rect(&runtime, "scratchpad-search-bar").expect("search bar rect");
    assert!(bar_rect.min.x >= win_rect.min.x - 0.5);
    assert!(bar_rect.max.x <= win_rect.max.x + 0.5);
    assert!(bar_rect.min.y >= win_rect.min.y - 0.5);
    assert!(bar_rect.max.y <= win_rect.max.y + 0.5);
    assert!(
        fiber_rect(&runtime, "scratchpad-search-scope-button").is_none(),
        "scope cycle button must be hidden in scratchpad search"
    );
    let sp_bar_idx = fiber_index(&runtime, "scratchpad-search-bar").expect("bar idx");
    let sp_term_idx = fiber_index(&runtime, "scratchpad-terminal-card").expect("terminal card idx");
    assert!(
        sp_bar_idx < sp_term_idx,
        "search bar must paint above scratchpad terminal card"
    );

    // Clicking inside search input, toggles, prev, next, and close must NEVER trigger MinimizeScratchpad.
    for (key, expected_cmd) in [
        ("scratchpad-search-input", None),
        (
            "scratchpad-search-case-button",
            Some(AppCommand::SearchToggleCaseSensitive),
        ),
        (
            "scratchpad-search-regex-button",
            Some(AppCommand::SearchToggleRegex),
        ),
        (
            "scratchpad-search-prev-button",
            Some(AppCommand::SearchPrevious),
        ),
        (
            "scratchpad-search-next-button",
            Some(AppCommand::SearchNext),
        ),
        (
            "scratchpad-search-close-button",
            Some(AppCommand::SearchClose),
        ),
    ] {
        let rect = fiber_rect(&runtime, key).expect(key);
        let center = Point::new(
            (rect.min.x + rect.max.x) * 0.5,
            (rect.min.y + rect.max.y) * 0.5,
        );
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        let clicked = ui.drain_actions();
        assert!(
            clicked
                .iter()
                .all(|a| a.command != AppCommand::MinimizeScratchpad),
            "interacting with {key} must not minimize scratchpad: {clicked:?}"
        );
        assert!(ui.scratchpad().is_expanded());
        if let Some(cmd) = expected_cmd {
            assert_eq!(clicked.len(), 1, "expected action from {key}");
            assert_eq!(clicked[0].command, cmd);
        }
    }

    // Escape inside search input dispatches SearchClose and does not collapse scratchpad.
    let input_rect = fiber_rect(&runtime, "scratchpad-search-input").expect("input rect");
    let case_rect = fiber_rect(&runtime, "scratchpad-search-case-button").expect("case btn rect");
    assert!(
        (input_rect.size().height - 28.0).abs() < 0.5,
        "search input must match 28dp icon button height (input={input_rect:?})"
    );
    assert!(
        (input_rect.min.y - case_rect.min.y).abs() < 0.5
            && (input_rect.max.y - case_rect.max.y).abs() < 0.5,
        "search input must align vertically flush with adjacent icon buttons (input={input_rect:?}, case={case_rect:?})"
    );
    let input_center = Point::new(
        (input_rect.min.x + input_rect.max.x) * 0.5,
        (input_rect.min.y + input_rect.max.y) * 0.5,
    );
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        input_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        input_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    let _ = ui.drain_actions();
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        Key::Escape,
        Modifiers::default(),
    )));
    let esc_actions = ui.drain_actions();
    assert!(
        esc_actions
            .iter()
            .any(|a| a.command == AppCommand::SearchClose),
        "Escape in search input must dispatch SearchClose: {esc_actions:?}"
    );
    assert!(ui.scratchpad().is_expanded());

    // Resize scratchpad to minimum width (320dp) and verify bar clamps cleanly inside floating window.
    ui.scratchpad().set_rect(
        ScratchpadRect {
            x: 20.0,
            y: 20.0,
            width: 320.0,
            height: 240.0,
        },
        1000.0,
        640.0,
    );
    runtime.update(Instant::now());
    let narrow_win = fiber_rect(&runtime, "scratchpad-floating-window").expect("narrow win");
    let narrow_bar = fiber_rect(&runtime, "scratchpad-search-bar").expect("narrow bar");
    assert_eq!((narrow_win.max.x - narrow_win.min.x).round(), 320.0);
    assert!(
        narrow_bar.min.x >= narrow_win.min.x - 0.5 && narrow_bar.max.x <= narrow_win.max.x + 0.5,
        "narrow search bar must fit inside 320dp scratchpad (bar={narrow_bar:?}, win={narrow_win:?})"
    );
    let close_rect = fiber_rect(&runtime, "scratchpad-search-close-button").expect("close btn");
    assert!(
        close_rect.max.x <= narrow_win.max.x + 0.5,
        "close button must remain inside 320dp scratchpad"
    );

    // Close scratchpad search and confirm main workspace search is still open.
    assert!(ui.scratchpad().close_search());
    runtime.request_focus(&ui.scratchpad().focus_handle());
    runtime.update(Instant::now());
    assert!(fiber_rect(&runtime, "scratchpad-search-bar").is_none());
    assert_eq!(ui.search_query(), Some((SessionId(1), "main-query".into())));

    // With main workspace search open in PopupSlot but scratchpad search closed,
    // SearchOpen-gated shortcuts (F3) and Escape pass through to the scratchpad PTY.
    sp_bytes.lock().unwrap().clear();
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::F3,
        Modifiers::default(),
    )));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    assert!(
        ui.drain_actions().is_empty(),
        "F3 and Escape must pass through to scratchpad PTY when scratchpad search is closed"
    );
    assert_eq!(*sp_bytes.lock().unwrap(), b"\x1bOR\x1b");

    // Reopening scratchpad search enables F3 again targeting scratchpad search.
    let sp_search_focus = ui
        .scratchpad()
        .open_search()
        .expect("reopen scratchpad search");
    runtime.request_focus(&sp_search_focus);
    runtime.update(Instant::now());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::F3,
        Modifiers::default(),
    )));
    let f3_actions = ui.drain_actions();
    assert_eq!(f3_actions.len(), 1);
    assert_eq!(f3_actions[0].command, AppCommand::SearchNext);
}
