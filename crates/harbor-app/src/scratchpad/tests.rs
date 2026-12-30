use super::*;
use std::time::Duration;

fn meta(id: u64, unread: bool, needs_attention: bool) -> ScratchpadMetadata {
    ScratchpadMetadata {
        session_id: SessionId(id),
        title: "pwsh".to_owned(),
        unread,
        needs_attention,
    }
}

#[test]
fn default_geometry_is_centered_lower_center_and_clamps_across_viewport_shrinks() {
    let rect = ScratchpadRect::default_for_viewport(1200.0, 800.0);
    assert!(rect.width >= 360.0 && rect.width <= 960.0);
    assert!(rect.height >= 240.0 && rect.height <= 620.0);
    let center_x = rect.x + rect.width * 0.5;
    let center_y = rect.y + rect.height * 0.5;
    assert!((center_x - 600.0).abs() < 1.0);
    assert!(center_y > 400.0, "default should sit lower-center");

    let controller = ScratchpadController::new();
    let t0 = Instant::now();
    controller.request_open_on_attach();
    controller.sync_session(Some(meta(10, false, false)), None, t0);

    controller.drag_by(5000.0, 5000.0, 1200.0, 800.0);
    let dragged = controller.effective_rect(1200.0, 800.0);
    assert!((dragged.x + dragged.width + 8.0 - 1200.0).abs() < 0.01);
    assert!((dragged.y + dragged.height + 8.0 - 800.0).abs() < 0.01);

    // Minimize and shrink viewport -> effective_rect re-clamps inside smaller window.
    assert!(controller.minimize(t0));
    let shrunk = controller.effective_rect(500.0, 320.0);
    assert!(shrunk.x >= 8.0 && shrunk.y >= 8.0);
    assert!(shrunk.x + shrunk.width <= 500.0 - 8.0 + 0.01);
    assert!(shrunk.y + shrunk.height <= 320.0 - 8.0 + 0.01);

    // Resize NorthWest without drifting opposite corner.
    controller.set_rect(
        ScratchpadRect {
            x: 100.0,
            y: 100.0,
            width: 400.0,
            height: 300.0,
        },
        1200.0,
        800.0,
    );
    controller.resize_by(ScratchpadResizeEdge::NorthWest, 200.0, 200.0, 1200.0, 800.0);
    let resized = controller.effective_rect(1200.0, 800.0);
    assert!((resized.x + resized.width - 500.0).abs() < 0.01);
    assert!((resized.y + resized.height - 400.0).abs() < 0.01);
    assert_eq!(resized.width, 320.0);
    assert_eq!(resized.height, 200.0);
}

#[test]
fn lifecycle_sync_and_2500ms_idle_ghost_wake_on_hover_and_activity() {
    let controller = ScratchpadController::new();
    let t0 = Instant::now();

    // Requested open transitions Closed -> Expanded.
    controller.request_open_on_attach();
    let outcome = controller.sync_session(Some(meta(7, false, false)), None, t0);
    assert!(outcome.became_expanded);
    assert!(controller.is_expanded());
    assert!(!controller.is_idle());

    // Minimizing arms the 2500ms idle-ghost countdown.
    assert!(controller.minimize(t0));
    assert!(controller.is_minimized());
    let (changed, dl) = controller.advance_idle(t0 + Duration::from_millis(2499));
    assert!(!changed);
    assert!(dl.is_some());
    assert!(!controller.is_idle());

    let (changed, dl) = controller.advance_idle(t0 + Duration::from_millis(2500));
    assert!(changed);
    assert!(dl.is_none());
    assert!(controller.is_idle());

    // Hover wakes the pill immediately and re-arms on pointer exit.
    let t1 = t0 + Duration::from_millis(3000);
    controller.set_pill_hovered(true, t1);
    assert!(!controller.is_idle());
    controller.set_pill_hovered(false, t1 + Duration::from_millis(100));
    let (changed, _) = controller.advance_idle(t1 + Duration::from_millis(2600));
    assert!(changed);
    assert!(controller.is_idle());

    // Unread/attention activity wakes the pill immediately.
    let t2 = t1 + Duration::from_millis(3000);
    controller.sync_session(Some(meta(7, true, false)), None, t2);
    assert!(!controller.is_idle());
    let (changed, dl) = controller.advance_idle(t2 + Duration::from_millis(5000));
    assert!(!changed);
    assert!(dl.is_none());

    // Clearing unread/attention allows idle countdown again.
    controller.sync_session(Some(meta(7, false, false)), None, t2);
    let (changed, _) = controller.advance_idle(t2 + Duration::from_millis(2500));
    assert!(changed);
    assert!(controller.is_idle());

    // Expanding clears idle and remembers session rect; closing resets to Closed.
    assert!(controller.expand());
    assert!(controller.is_expanded());
    assert!(!controller.is_idle());
    let lost = controller.sync_session(None, None, t2);
    assert!(lost.closed_or_lost);
    assert!(!controller.has_live_session());
    assert!(!controller.is_expanded());
    assert!(!controller.is_minimized());
}

#[test]
fn scratchpad_search_lifecycle_and_auto_clear_on_minimize_and_session_loss() {
    let controller = ScratchpadController::new();
    let t0 = Instant::now();

    // Cannot open search while closed or minimized.
    assert!(controller.open_search().is_none());
    assert!(!controller.is_search_open());

    controller.request_open_on_attach();
    controller.sync_session(Some(meta(42, false, false)), None, t0);
    assert!(controller.is_expanded());

    let focus = controller.open_search().expect("open search when expanded");
    assert_eq!(focus, controller.search_focus());
    assert!(controller.is_search_open());
    let generation = controller
        .state()
        .read()
        .search
        .as_ref()
        .unwrap()
        .generation;
    assert!(controller.is_search_generation_current(generation));

    // Idempotent reopen keeps the same generation.
    assert_eq!(controller.open_search(), Some(focus));
    assert_eq!(
        controller
            .state()
            .read()
            .search
            .as_ref()
            .unwrap()
            .generation,
        generation
    );

    // Input controller accepts query text, toggles options, and publishes status.
    controller
        .state()
        .read()
        .search
        .as_ref()
        .unwrap()
        .input
        .set_text("hello");
    assert_eq!(
        controller.search_query(),
        Some((SessionId(42), "hello".into()))
    );
    assert_eq!(controller.toggle_search_case_sensitive(), Some(false));
    assert_eq!(controller.toggle_search_regex(), Some(true));
    let opts = controller.search_options().expect("search options");
    assert!(!opts.case_sensitive);
    assert!(opts.regex);
    controller.publish_search_status("1 / 3");
    assert_eq!(
        controller.state().read().search.as_ref().unwrap().status,
        "1 / 3"
    );

    // Close clears search state cleanly.
    assert!(controller.close_search());
    assert!(!controller.is_search_open());
    assert!(!controller.is_search_generation_current(generation));
    assert!(controller.search_query().is_none());
    assert!(!controller.close_search());

    // Reopen and minimize -> auto-clears search so re-expand starts clean.
    controller.open_search().expect("reopen search");
    controller
        .state()
        .read()
        .search
        .as_ref()
        .unwrap()
        .input
        .set_text("stale");
    assert!(controller.minimize(t0));
    assert!(!controller.is_search_open());
    assert!(controller.search_query().is_none());
    assert!(controller.expand());
    assert!(!controller.is_search_open());

    // Reopen and lose session -> clears search state cleanly.
    controller.open_search().expect("reopen search before loss");
    controller.sync_session(None, None, t0);
    assert!(!controller.is_search_open());
    assert!(controller.state().read().search.is_none());
}
