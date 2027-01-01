//! Runtime integration tests for the T0006 Priority Reusable Liquid Glass Control Suite:
//! `GlassSurface`, `GlassButton`, `GlassToolbar`, `GlassTabBar`, `GlassSegmentedControl`,
//! `GlassMenu`, `GlassContextMenu`, and `GlassHighlight`.

use harbor_widget::input::event::{
    Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
};
use harbor_widget::prelude::*;
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::Primitive;
use harbor_widget::{__bench, ControlFlowEffect};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

fn count_glass_primitives(rt: &mut Runtime) -> usize {
    __bench::paint_only(rt)
        .iter()
        .filter(|item| {
            matches!(
                item.primitive,
                Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
            )
        })
        .count()
}

fn pointer_event(x: f32, y: f32, phase: PointerPhase, button: PointerButton) -> UiEvent {
    UiEvent::Pointer(PointerEvent::new(Point::new(x, y), phase, button, 1))
}

fn key_down(key: Key) -> UiEvent {
    UiEvent::Keyboard(KeyboardEvent::key_down(key, Modifiers::default()))
}

#[test]
fn view_macro_constructs_all_eight_glass_widgets() {
    let hl_rect = Some(Rect::from_min_size(Point::ZERO, Size::new(120.0, 30.0)));
    let root = view! {
        Column::new().gap(8.0).expect("gap") => {
            GlassSurface::new().padding(8.0).expect("pad") => {
                TextLabel::new("Surface");
            }
            GlassToolbar::new() => {
                GlassButton::text("One");
                GlassToolbarSeparator::new();
                GlassButton::text("Two");
                GlassToolbarSpacer::new();
                GlassButton::icon_only(LucideIcon::Plus);
            }
            GlassTabBar::new(
                [
                    GlassTabItem::new("a", "Tab A"),
                    GlassTabItem::new("b", "Tab B"),
                ],
                "a",
            );
            GlassSegmentedControl::new(
                [
                    ("x".to_string(), "X".to_string()),
                    ("y".to_string(), "Y".to_string()),
                ],
                "x".to_string(),
            );
            GlassMenu::new("Actions")
                .item(GlassMenuItem::new("Run"))
                .separator()
                .item(GlassMenuItem::new("Stop"));
            GlassContextMenu::new()
                .item(GlassMenuItem::new("Copy")) => {
                TextLabel::new("Target");
            }
            GlassHighlight::new().target_rect(hl_rect) => {
                SizedBox::new(Size::new(120.0, 30.0)).expect("size");
            }
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(800, 600, 1.0));
    rt.set_root(root);
    rt.update(Instant::now());

    assert!(
        count_glass_primitives(&mut rt) > 0,
        "glass-enabled controls must emit glass primitives"
    );
}

#[test]
fn all_eight_widgets_degrade_to_zero_glass_primitives_when_disabled() {
    let hl_rect = Some(Rect::from_min_size(Point::ZERO, Size::new(120.0, 30.0)));
    let root = view! {
        Column::new().gap(8.0).expect("gap") => {
            GlassSurface::new()
                .glass_enabled(false)
                .interactive(true)
                .padding(8.0)
                .expect("pad") => {
                TextLabel::new("Opaque Surface");
            }
            GlassToolbar::new().glass_enabled(false) => {
                GlassButton::text("Btn A").glass_enabled(false);
                GlassToolbarSeparator::new();
                GlassToolbarSpacer::new();
                GlassButton::text("Btn B").glass_enabled(false);
            }
            GlassTabBar::new(
                [
                    GlassTabItem::new("a", "Tab A"),
                    GlassTabItem::new("b", "Tab B"),
                ],
                "a",
            )
            .glass_enabled(false);
            GlassSegmentedControl::new(
                [
                    ("x".to_string(), "X".to_string()),
                    ("y".to_string(), "Y".to_string()),
                ],
                "x".to_string(),
            )
            .glass_enabled(false);
            GlassMenu::new("Opaque Menu")
                .glass_enabled(false)
                .open(true)
                .item(GlassMenuItem::new("Item 1"));
            GlassContextMenu::new()
                .glass_enabled(false)
                .item(GlassMenuItem::new("Copy")) => {
                SizedBox::new(Size::new(100.0, 30.0)).expect("size");
            }
            GlassHighlight::new()
                .glass_enabled(false)
                .target_rect(hl_rect) => {
                SizedBox::new(Size::new(120.0, 30.0)).expect("size");
            }
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(800, 600, 1.0));
    rt.set_root(root);
    let t0 = Instant::now();
    rt.update(t0);

    assert_eq!(
        count_glass_primitives(&mut rt),
        0,
        "all 8 widgets must emit 0 glass primitives when glass is disabled"
    );

    // Also open GlassContextMenu in opaque mode and verify still 0 glass primitives.
    let ctx_root = GlassContextMenu::new()
        .glass_enabled(false)
        .item(GlassMenuItem::new("Opaque Copy"))
        .child(SizedBox::new(Size::new(200.0, 120.0)).expect("size"));
    rt.set_root(ctx_root);
    rt.update(t0);
    rt.dispatch(pointer_event(
        50.0,
        50.0,
        PointerPhase::Down,
        PointerButton::Right,
    ));
    rt.update(t0 + Duration::from_millis(16));
    assert_eq!(
        count_glass_primitives(&mut rt),
        0,
        "open GlassContextMenu must emit 0 glass primitives when glass is disabled"
    );
}

#[test]
fn glass_toolbar_spacer_splits_into_separate_melted_glass_groups() {
    let root = view! {
        SizedBox::new(Size::new(500.0, 60.0)).expect("size") => {
            GlassToolbar::new().melt(14.0).expect("melt") => {
                GlassButton::text("A");
                GlassButton::text("B");
                GlassToolbarSpacer::new();
                GlassButton::text("C");
                GlassButton::text("D");
            }
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(600, 100, 1.0));
    rt.set_root(root);
    rt.update(Instant::now());

    let items = __bench::paint_only(&mut rt);
    let glass_groups: Vec<usize> = items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Glass { shapes, .. } => Some(shapes.len()),
            _ => None,
        })
        .collect();

    assert_eq!(
        glass_groups,
        vec![2, 2],
        "GlassToolbarSpacer must split the 4 buttons into two 2-shape GlassGroup islands"
    );
}

#[test]
fn glass_button_pointer_keyboard_focus_and_disabled() {
    let clicks = Rc::new(Cell::new(0usize));
    let disabled_clicks = Rc::new(Cell::new(0usize));
    let clicks_c = Rc::clone(&clicks);
    let dis_c = Rc::clone(&disabled_clicks);
    let handle = FocusHandle::new();

    let root = view! {
        Row::new().gap(12.0).expect("gap") => {
            GlassButton::text("Activate")
                .focus_handle(handle)
                .on_click(move |_| clicks_c.set(clicks_c.get() + 1));
            GlassButton::text("Disabled")
                .disabled(true)
                .on_click(move |_| dis_c.set(dis_c.get() + 1));
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 100, 1.0));
    rt.set_root(root);
    let t0 = Instant::now();
    rt.update(t0);

    // Click first button.
    rt.dispatch(pointer_event(
        24.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    rt.dispatch(pointer_event(
        24.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(32));
    assert_eq!(clicks.get(), 1);

    // Keyboard Enter & Space activate focused button.
    rt.dispatch(key_down(Key::Enter));
    rt.update(t0 + Duration::from_millis(48));
    rt.dispatch(key_down(Key::Space));
    rt.update(t0 + Duration::from_millis(64));
    assert_eq!(clicks.get(), 3);

    // Clicking disabled button does nothing.
    rt.dispatch(pointer_event(
        160.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        160.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(80));
    assert_eq!(disabled_clicks.get(), 0);
}

#[test]
fn glass_segmented_and_tab_bar_drag_keyboard_and_rubber_band() {
    let seg_selected = Signal::new("a".to_string());
    let tab_selected = Signal::new("t1".to_string());
    let seg_c = seg_selected.clone();
    let tab_c = tab_selected.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(500, 200, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&seg_c);
        cx.track(&tab_c);
        let seg_set = seg_c.clone();
        let tab_set = tab_c.clone();
        Column::new()
            .gap(16.0)
            .expect("gap")
            .push_child(
                SizedBox::width(300.0).expect("w").child(
                    GlassSegmentedControl::new(
                        [
                            ("a".to_string(), "Alpha".to_string()),
                            ("b".to_string(), "Beta".to_string()),
                            ("c".to_string(), "Gamma".to_string()),
                        ],
                        seg_c.read().clone(),
                    )
                    .on_change(move |v| seg_set.set(v)),
                ),
            )
            .push_child(
                SizedBox::width(300.0).expect("w").child(
                    GlassTabBar::new(
                        [
                            GlassTabItem::new("t1", "One"),
                            GlassTabItem::new("t2", "Two"),
                            GlassTabItem::new("t3", "Three"),
                        ],
                        tab_c.read().clone(),
                    )
                    .on_select(move |id| tab_set.set(id)),
                ),
            )
            .build(cx)
    });

    let t0 = Instant::now();
    rt.update(t0);

    // Drag across GlassSegmentedControl past right edge (end-of-bar rubber-band) and release -> selects "c".
    rt.dispatch(pointer_event(
        40.0,
        20.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    rt.dispatch(pointer_event(
        360.0,
        20.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(32));
    rt.dispatch(pointer_event(
        360.0,
        20.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(48));
    assert_eq!(*seg_selected.read(), "c");

    // Keyboard Home & ArrowRight on focused GlassSegmentedControl.
    rt.dispatch(key_down(Key::Home));
    rt.update(t0 + Duration::from_millis(64));
    assert_eq!(*seg_selected.read(), "a");
    rt.dispatch(key_down(Key::ArrowRight));
    rt.update(t0 + Duration::from_millis(80));
    assert_eq!(*seg_selected.read(), "b");

    // Click & keyboard navigation on GlassTabBar (y ~ 78).
    rt.dispatch(pointer_event(
        150.0,
        78.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        150.0,
        78.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(96));
    assert_eq!(*tab_selected.read(), "t2");

    rt.dispatch(key_down(Key::End));
    rt.update(t0 + Duration::from_millis(112));
    assert_eq!(*tab_selected.read(), "t3");
}

#[test]
fn glass_menu_press_slide_release_submenus_keyboard_type_ahead_and_escape() {
    let picked = Rc::new(RefCell::new(Vec::<String>::new()));
    let dismissed = Rc::new(Cell::new(0usize));

    let p1 = Rc::clone(&picked);
    let p2 = Rc::clone(&picked);
    let p3 = Rc::clone(&picked);
    let p_sub = Rc::clone(&picked);
    let dis = Rc::clone(&dismissed);

    let root = GlassMenu::new("File")
        .on_dismiss(move || dis.set(dis.get() + 1))
        .item(GlassMenuItem::new("Alpha").on_select(move || p1.borrow_mut().push("Alpha".into())))
        .item(
            GlassMenuItem::new("More").submenu([GlassMenuEntry::Item(
                GlassMenuItem::new("Nested")
                    .on_select(move || p_sub.borrow_mut().push("Nested".into())),
            )]),
        )
        .separator()
        .item(GlassMenuItem::new("Zebra").on_select(move || p2.borrow_mut().push("Zebra".into())))
        .item(
            GlassMenuItem::new("Disabled")
                .disabled(true)
                .on_select(move || p3.borrow_mut().push("Disabled".into())),
        );

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 300, 1.0));
    rt.set_root(root);
    let mut t = Instant::now();
    rt.update(t);

    // 1. Single-gesture press-slide-release from trigger (y=18) down into row 0 ("Alpha", y ~ 58).
    rt.dispatch(pointer_event(
        40.0,
        18.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(pointer_event(
        40.0,
        58.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(pointer_event(
        40.0,
        58.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    t += Duration::from_millis(16);
    rt.update(t);
    assert_eq!(*picked.borrow(), vec!["Alpha".to_string()]);

    // 2. Keyboard open -> ArrowDown to "More" -> ArrowRight into in-place submenu -> Enter selects "Nested".
    rt.dispatch(key_down(Key::Enter));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(key_down(Key::ArrowDown));
    rt.dispatch(key_down(Key::ArrowRight));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(key_down(Key::Enter));
    t += Duration::from_millis(16);
    rt.update(t);
    assert_eq!(
        *picked.borrow(),
        vec!["Alpha".to_string(), "Nested".to_string()]
    );

    // 3. Keyboard open -> type-ahead 'z' jumps to "Zebra" -> Enter selects "Zebra".
    rt.dispatch(key_down(Key::ArrowDown));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(key_down(Key::Character('z')));
    rt.dispatch(key_down(Key::Enter));
    t += Duration::from_millis(16);
    rt.update(t);
    assert_eq!(
        *picked.borrow(),
        vec![
            "Alpha".to_string(),
            "Nested".to_string(),
            "Zebra".to_string()
        ]
    );

    // 4. Open and dismiss with Escape.
    rt.dispatch(key_down(Key::Space));
    t += Duration::from_millis(16);
    rt.update(t);
    rt.dispatch(key_down(Key::Escape));
    t += Duration::from_millis(16);
    rt.update(t);
    assert_eq!(dismissed.get(), 1);
}

#[test]
fn glass_context_menu_opens_on_secondary_click_and_clamps_inside_viewport() {
    let root = GlassContextMenu::new()
        .menu_width(180.0)
        .expect("width")
        .item(GlassMenuItem::new("Inspect"))
        .item(GlassMenuItem::new("Copy"))
        .child(SizedBox::new(Size::new(300.0, 200.0)).expect("size"));

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(root);
    let t0 = Instant::now();
    rt.update(t0);
    assert_eq!(count_glass_primitives(&mut rt), 0);

    // Secondary-click near bottom-right corner (290, 190).
    rt.dispatch(pointer_event(
        290.0,
        190.0,
        PointerPhase::Down,
        PointerButton::Right,
    ));
    rt.update(t0 + Duration::from_millis(16));

    let items = __bench::paint_only(&mut rt);
    let glass_rects: Vec<Rect> = items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Glass { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(
        glass_rects.len(),
        1,
        "context menu must open on secondary click"
    );
    let rect = glass_rects[0];
    assert!(
        rect.min.x >= 0.0 && rect.min.y >= 0.0 && rect.max.x <= 300.0 && rect.max.y <= 200.0,
        "context menu must stay clamped inside 300x200 viewport: {rect:?}"
    );
}

#[test]
fn reduced_motion_snaps_glass_controls_with_zero_poll_frames() {
    let hl_ctrl = GlassHighlightController::new();
    let seg_sig = Signal::new("a".to_string());
    let tab_sig = Signal::new("t1".to_string());
    let open_sig = Signal::new(false);

    let hl_c = hl_ctrl.clone();
    let seg_c = seg_sig.clone();
    let tab_c = tab_sig.clone();
    let open_c = open_sig.clone();

    let theme = Theme {
        reduced_motion: true,
        ..Default::default()
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(600, 400, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&seg_c);
        cx.track(&tab_c);
        cx.track(&open_c);
        ThemeProvider::new(theme.clone())
            .expect("theme")
            .child(
                Column::new()
                    .gap(12.0)
                    .expect("gap")
                    .push_child(
                        GlassSurface::new()
                            .interactive(true)
                            .child(SizedBox::new(Size::new(100.0, 40.0)).expect("s")),
                    )
                    .push_child(GlassButton::text("Snap"))
                    .push_child(SizedBox::width(240.0).expect("w").child(GlassTabBar::new(
                        [
                            GlassTabItem::new("t1", "Tab 1"),
                            GlassTabItem::new("t2", "Tab 2"),
                        ],
                        tab_c.read().clone(),
                    )))
                    .push_child(SizedBox::width(240.0).expect("w").child(
                        GlassSegmentedControl::new(
                            [
                                ("a".to_string(), "A".to_string()),
                                ("b".to_string(), "B".to_string()),
                            ],
                            seg_c.read().clone(),
                        ),
                    ))
                    .push_child(
                        GlassMenu::new("SnapMenu")
                            .open(*open_c.read())
                            .item(GlassMenuItem::new("One")),
                    )
                    .push_child(
                        GlassHighlight::new()
                            .controller(hl_c.clone())
                            .child(SizedBox::new(Size::new(200.0, 80.0)).expect("s")),
                    ),
            )
            .build(cx)
    });

    let t0 = Instant::now();
    let eff0 = rt.update(t0);
    assert_ne!(eff0.control_flow, Some(ControlFlowEffect::Poll));

    // Trigger transitions across GlassSurface, GlassTabBar, GlassSegmentedControl, GlassMenu, and GlassHighlight.
    rt.dispatch(pointer_event(
        40.0,
        20.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        70.0,
        20.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    seg_sig.set("b".to_string());
    tab_sig.set("t2".to_string());
    open_sig.set(true);
    hl_ctrl.show(Rect::from_min_size(
        Point::new(0.0, 20.0),
        Size::new(180.0, 32.0),
    ));
    let eff1 = rt.update(t0 + Duration::from_millis(16));
    assert_ne!(
        eff1.control_flow,
        Some(ControlFlowEffect::Poll),
        "reduced_motion must snap immediately with 0 Poll frames"
    );
}

#[test]
fn glass_highlight_snaps_first_appearance_and_animates_retarget() {
    let hl_ctrl = GlassHighlightController::new();
    let hl_c = hl_ctrl.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 200, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        GlassHighlight::new()
            .controller(hl_c.clone())
            .child(SizedBox::new(Size::new(220.0, 160.0)).expect("s"))
            .build(cx)
    });

    let t0 = Instant::now();
    rt.update(t0);
    assert_eq!(count_glass_primitives(&mut rt), 0);

    // First appearance (None -> Some(r1)) snaps immediately without flying in from (0, 0).
    let r1 = Rect::from_min_size(Point::new(12.0, 44.0), Size::new(180.0, 34.0));
    hl_ctrl.show(r1);
    let eff1 = rt.update(t0 + Duration::from_millis(16));
    assert_ne!(
        eff1.control_flow,
        Some(ControlFlowEffect::Poll),
        "initial None -> Some(r1) should snap without Poll frames"
    );
    let first_rects: Vec<Rect> = __bench::paint_only(&mut rt)
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::Glass { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(first_rects, vec![r1]);

    // Retargeting (Some(r1) -> Some(r2)) animates smoothly between r1 and r2.
    let r2 = Rect::from_min_size(Point::new(12.0, 100.0), Size::new(180.0, 34.0));
    hl_ctrl.show(r2);
    let eff2 = rt.update(t0 + Duration::from_millis(32));
    assert_eq!(eff2.control_flow, Some(ControlFlowEffect::Poll));
    let eff_mid = rt.update(t0 + Duration::from_millis(64));
    assert_eq!(eff_mid.control_flow, Some(ControlFlowEffect::Poll));
    let mid_rects: Vec<Rect> = __bench::paint_only(&mut rt)
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::Glass { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(mid_rects.len(), 1);
    assert!(
        mid_rects[0].min.y > r1.min.y && mid_rects[0].min.y < r2.min.y,
        "retarget should interpolate between {} and {}, got {}",
        r1.min.y,
        r2.min.y,
        mid_rects[0].min.y
    );
}

#[test]
fn segmented_pill_matches_single_slot_width_under_tight_parent_and_pointer_click_hides_focus_ring()
{
    // Regression: tight SizedBox::width(300.0) must NOT stretch the active pill to 300 - lens_left!
    let root = SizedBox::width(300.0)
        .expect("w")
        .child(GlassSegmentedControl::new(
            [
                ("a".to_string(), "Regular".to_string()),
                ("b".to_string(), "Clear".to_string()),
                ("c".to_string(), "Lens".to_string()),
            ],
            "a".to_string(),
        ));
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 120, 1.0));
    rt.set_root(root);
    let t0 = Instant::now();
    rt.update(t0);
    // Second update lets LayoutObserver settle track_size = 300.
    rt.update(t0 + Duration::from_millis(16));

    let glass_widths: Vec<f32> = __bench::paint_only(&mut rt)
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Glass { rect, .. } => Some(rect.size().width),
            _ => None,
        })
        .collect();
    // Should have 2 glass rects: track (~300 dp) and single-slot pill (~97.3 dp, NOT ~296 dp!).
    assert_eq!(
        glass_widths.len(),
        2,
        "expected track + pill: {glass_widths:?}"
    );
    let pill_w = glass_widths
        .iter()
        .copied()
        .min_by(|a, b| a.total_cmp(b))
        .unwrap();
    assert!(
        pill_w < 120.0,
        "active segment pill must occupy ~1/3 of 300 dp track, not stretch to right edge: got {pill_w}"
    );

    // Regression: pointer click on GlassButton must NOT paint a keyboard focus border.
    let btn_root = GlassButton::text("Click Me");
    rt.set_root(btn_root);
    rt.update(t0);
    rt.dispatch(pointer_event(
        24.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        24.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    let border_count = __bench::paint_only(&mut rt)
        .iter()
        .filter(|item| matches!(item.primitive, Primitive::Border { .. }))
        .count();
    assert_eq!(
        border_count, 0,
        "mouse click must not show keyboard focus ring border on GlassButton"
    );

    // Regression: collapsing GlassMenu (preview progress = 0.05) hides menu item text cleanly.
    let menu_root = GlassMenu::new("Actions")
        .open(true)
        .preview_morph_progress(Some(0.05))
        .item(GlassMenuItem::new("Hidden Item"));
    rt.set_root(menu_root);
    rt.update(t0);
    let has_hidden_text = __bench::paint_only(&mut rt).iter().any(|item| {
        matches!(
            &item.primitive,
            Primitive::Text { text, .. } if text.as_ref() == "Hidden Item"
        )
    });
    assert!(
        !has_hidden_text,
        "collapsing GlassMenu must hide menu item text before glass finishes disappearing"
    );
}

#[test]
fn glass_menu_repeated_pointer_move_over_same_row_does_not_schedule_extra_work() {
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 320, 1.0));
    rt.set_root(
        GlassMenu::new("Actions")
            .open(true)
            .item(GlassMenuItem::new("Alpha"))
            .item(GlassMenuItem::new("Beta")),
    );
    let t0 = Instant::now();
    // Settle initial morph animation.
    for step in 0..80 {
        let eff = rt.update(t0 + Duration::from_millis(step * 16));
        if eff.control_flow != Some(ControlFlowEffect::Poll) && step > 2 {
            break;
        }
    }

    let menu_rect = __bench::paint_only(&mut rt)
        .iter()
        .find_map(|item| match item.primitive {
            Primitive::Glass { rect, .. } if rect.size().height > 50.0 => Some(rect),
            _ => None,
        })
        .expect("open menu glass rect");
    let hover_x = menu_rect.min.x + 24.0;
    let hover_y = menu_rect.min.y + 20.0;

    // First hover sets active_index = Some(0).
    rt.dispatch(pointer_event(
        hover_x,
        hover_y,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    let _ = rt.update(t0 + Duration::from_secs(2));

    // Repeated move over the exact same item must leave the frame clean (no dirty fiber).
    rt.dispatch(pointer_event(
        hover_x + 4.0,
        hover_y,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    let eff = rt.update(t0 + Duration::from_secs(2) + Duration::from_millis(16));
    assert!(
        !eff.request_redraw,
        "pointer move over unchanged menu item must not dirty/redraw GlassMenu"
    );
}
