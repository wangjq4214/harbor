use harbor_widget::{
    ExternalSurface, SplitAxis, SplitController, SplitPane,
    effects::{CursorEffect, CursorShape},
    input::{
        event::{PointerButton, PointerEvent, PointerPhase, UiEvent},
        event_ctx::EventHandled,
    },
    layout::Point,
    renderer::Viewport,
    runtime::Runtime,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

fn pointer(rt: &mut Runtime, x: f32, y: f32, phase: PointerPhase) {
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(x, y),
        phase,
        PointerButton::Left,
        12,
    )));
    rt.update(Instant::now());
}
#[test]
fn split_divider_capture_cancel_and_unmount_never_deliver_drag_to_children() {
    for axis in [SplitAxis::Horizontal, SplitAxis::Vertical] {
        let ratio = SplitController::new(0.5);
        let calls = Arc::new(AtomicUsize::new(0));
        let leaf = |id| {
            let calls = calls.clone();
            ExternalSurface::new(id).on_input(Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                EventHandled::Handled
            }))
        };
        let mut rt = Runtime::new();
        rt.set_viewport(Viewport::new(400, 400, 1.0));
        rt.set_root(SplitPane::new(axis, ratio.clone(), leaf(1), leaf(2)));
        rt.update(Instant::now());
        assert_eq!(
            rt.pending_delta().unwrap().added.len(),
            2,
            "only the two child surfaces should paint, not the {axis:?} divider"
        );
        // Dynamic hover cursors refresh after event handling, so the first move
        // onto the divider immediately reports the resize cursor.
        let cursor = rt
            .dispatch(UiEvent::Pointer(PointerEvent::new(
                Point::new(199.0, 199.0),
                PointerPhase::Move,
                PointerButton::Left,
                12,
            )))
            .cursor;
        assert_eq!(
            cursor,
            Some(CursorEffect::Set(match axis {
                SplitAxis::Horizontal => CursorShape::ResizeHorizontal,
                SplitAxis::Vertical => CursorShape::ResizeVertical,
            }))
        );
        pointer(&mut rt, 200.0, 200.0, PointerPhase::Move);
        pointer(&mut rt, 200.0, 200.0, PointerPhase::Down);
        pointer(&mut rt, 350.0, 350.0, PointerPhase::Move);
        assert!(ratio.ratio() > 0.8);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        pointer(&mut rt, 350.0, 350.0, PointerPhase::Cancel);
        let end = ratio.ratio();
        pointer(&mut rt, 40.0, 40.0, PointerPhase::Move);
        assert_eq!(ratio.ratio(), end);
        assert!(calls.load(Ordering::Relaxed) > 0);
        ratio.set_ratio(0.5);
        rt.update(Instant::now());
        pointer(&mut rt, 200.0, 200.0, PointerPhase::Down);
        rt.set_root(SplitPane::new(axis, ratio.clone(), leaf(3), leaf(4)));
        rt.update(Instant::now());
        pointer(&mut rt, 60.0, 60.0, PointerPhase::Move);
        assert_eq!(
            ratio.ratio(),
            0.5,
            "unmount cancels retained controller gesture"
        );
    }
}
#[test]
fn ratio_normalization_and_compression_do_not_rewrite_intent() {
    let ratio = SplitController::new(f32::NAN);
    assert_eq!(ratio.ratio(), 0.5);
    ratio.set_ratio(-1.0);
    assert_eq!(ratio.ratio(), 0.05);
    ratio.set_ratio(f32::INFINITY);
    assert_eq!(ratio.ratio(), 0.05);
    ratio.set_ratio(2.0);
    assert_eq!(ratio.ratio(), 0.95);
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(20, 20, 1.0));
    rt.set_root(SplitPane::new(
        SplitAxis::Horizontal,
        ratio.clone(),
        ExternalSurface::new(1),
        ExternalSurface::new(2),
    ));
    rt.update(Instant::now());
    let items = &rt.pending_delta().unwrap().added;
    let rects: Vec<_> = items
        .iter()
        .filter_map(|item| match item.primitive {
            harbor_widget::scene::primitive::Primitive::External { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0].size().width, 7.0);
    assert_eq!(rects[1].size().width, 7.0);
    assert_eq!(ratio.ratio(), 0.95);
    rt.set_viewport(Viewport::new(400, 20, 1.0));
    rt.update(Instant::now());
    assert_eq!(ratio.ratio(), 0.95);
}

#[test]
fn split_divider_paints_theme_colors_across_normal_hover_and_drag_states() {
    use harbor_widget::{
        Theme, ThemeProvider,
        scene::primitive::{Color, Primitive},
    };

    let ratio = SplitController::new(0.5);
    let mut theme = Theme::default();
    let normal = Color {
        r: 0.2,
        g: 0.2,
        b: 0.2,
        a: 1.0,
    };
    let hovered = Color {
        r: 0.5,
        g: 0.5,
        b: 0.5,
        a: 1.0,
    };
    let active = Color {
        r: 0.1,
        g: 0.6,
        b: 1.0,
        a: 1.0,
    };
    theme.divider.normal = normal;
    theme.divider.hovered = hovered;
    theme.divider.active = active;
    theme.divider.thickness = 2.0;

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 200, 1.0));
    rt.set_root(ThemeProvider::new(theme).unwrap().child(SplitPane::new(
        SplitAxis::Horizontal,
        ratio,
        ExternalSurface::new(1),
        ExternalSurface::new(2),
    )));
    rt.update(Instant::now());

    let divider_color = |rt: &Runtime| {
        let delta = rt.pending_delta().unwrap();
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .find_map(|item| match item.primitive {
                Primitive::Quad {
                    rect,
                    paint: harbor_widget::Paint::Solid(color),
                    ..
                } if rect.size().width == 2.0 => Some(color),
                _ => None,
            })
    };
    assert_eq!(divider_color(&rt), Some(normal));

    pointer(&mut rt, 200.0, 100.0, PointerPhase::Move);
    assert_eq!(divider_color(&rt), Some(hovered));

    pointer(&mut rt, 200.0, 100.0, PointerPhase::Down);
    pointer(&mut rt, 210.0, 100.0, PointerPhase::Move);
    assert_eq!(divider_color(&rt), Some(active));

    pointer(&mut rt, 210.0, 100.0, PointerPhase::Up);
    assert_eq!(divider_color(&rt), Some(hovered));
}

#[test]
fn ratio_commit_fires_once_on_pointer_release_and_never_on_programmatic_set() {
    use std::sync::Mutex;

    let ratio = SplitController::new(0.5);
    let commits = Arc::new(Mutex::new(Vec::new()));
    let commits_cb = Arc::clone(&commits);
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 200, 1.0));
    rt.set_root(
        SplitPane::new(
            SplitAxis::Horizontal,
            ratio.clone(),
            ExternalSurface::new(1),
            ExternalSurface::new(2),
        )
        .on_ratio_commit(move |r| {
            commits_cb.lock().unwrap().push(r);
        }),
    );
    rt.update(Instant::now());

    // Programmatic updates (e.g. server topology sync) must never trigger commit.
    ratio.set_ratio(0.3);
    rt.update(Instant::now());
    assert!(commits.lock().unwrap().is_empty());

    // Dragging the divider fires once on release with the final ratio.
    let start_x = 0.3 * (400.0 - 6.0) + 2.0;
    pointer(&mut rt, start_x, 100.0, PointerPhase::Down);
    pointer(&mut rt, 260.0, 100.0, PointerPhase::Move);
    assert!(commits.lock().unwrap().is_empty());
    pointer(&mut rt, 260.0, 100.0, PointerPhase::Up);
    let recorded = commits.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert!((recorded[0] - ratio.ratio()).abs() < 1e-5);
    assert!(recorded[0] > 0.5);

    // Clicking without moving does not emit a spurious commit.
    let idle_x = ratio.ratio() * (400.0 - 6.0) + 2.0;
    pointer(&mut rt, idle_x, 100.0, PointerPhase::Down);
    pointer(&mut rt, idle_x, 100.0, PointerPhase::Up);
    assert_eq!(commits.lock().unwrap().len(), 1);
}

#[test]
fn drag_lifecycle_callbacks_fire_on_start_end_cancel_and_active_unmount() {
    use std::sync::Mutex;

    let ratio = SplitController::new(0.5);
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let make_split = |ratio: SplitController, events: Arc<Mutex<Vec<&'static str>>>| {
        let s = Arc::clone(&events);
        let e = Arc::clone(&events);
        let c = Arc::clone(&events);
        let commit = Arc::clone(&events);
        SplitPane::new(
            SplitAxis::Horizontal,
            ratio,
            ExternalSurface::new(1),
            ExternalSurface::new(2),
        )
        .on_ratio_commit(move |_| commit.lock().unwrap().push("commit"))
        .on_drag_start(move || s.lock().unwrap().push("start"))
        .on_drag_end(move || e.lock().unwrap().push("end"))
        .on_drag_cancel(move || c.lock().unwrap().push("cancel"))
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 200, 1.0));
    rt.set_root(make_split(ratio.clone(), Arc::clone(&events)));
    rt.update(Instant::now());

    // Normal drag with ratio change: start -> commit -> end.
    pointer(&mut rt, 200.0, 100.0, PointerPhase::Down);
    pointer(&mut rt, 280.0, 100.0, PointerPhase::Move);
    pointer(&mut rt, 280.0, 100.0, PointerPhase::Up);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["start", "commit", "end"],
        "drag with delta must emit start, commit, end in order"
    );
    events.lock().unwrap().clear();

    // Zero-delta release: start -> end (no commit).
    let x = ratio.ratio() * (400.0 - 6.0) + 2.0;
    pointer(&mut rt, x, 100.0, PointerPhase::Down);
    pointer(&mut rt, x, 100.0, PointerPhase::Up);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["start", "end"],
        "zero-delta click must emit start and end without commit"
    );
    events.lock().unwrap().clear();

    // Pointer cancel: start -> cancel (no commit).
    pointer(&mut rt, x, 100.0, PointerPhase::Down);
    pointer(&mut rt, 120.0, 100.0, PointerPhase::Move);
    pointer(&mut rt, 120.0, 100.0, PointerPhase::Cancel);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["start", "cancel"],
        "pointer cancel must emit start and cancel without commit"
    );
    events.lock().unwrap().clear();

    // Unmount while idle must NOT fire cancel.
    rt.set_root(ExternalSurface::new(9));
    rt.update(Instant::now());
    assert!(events.lock().unwrap().is_empty());

    // Unmount during active drag MUST fire cancel.
    rt.set_root(make_split(ratio.clone(), Arc::clone(&events)));
    rt.update(Instant::now());
    let x = ratio.ratio() * (400.0 - 6.0) + 2.0;
    pointer(&mut rt, x, 100.0, PointerPhase::Down);
    rt.set_root(ExternalSurface::new(10));
    rt.update(Instant::now());
    assert_eq!(
        *events.lock().unwrap(),
        vec!["start", "cancel"],
        "unmount during active drag must emit cancel"
    );
}
