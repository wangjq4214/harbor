//! Runtime integration tests for the T0009 Follow-Up Reusable Primitives:
//! `GlassSwitch`, `GlassSlider`, and `GlassPad`.

use harbor_widget::input::event::{
    Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
};
use harbor_widget::prelude::*;
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::Primitive;
use harbor_widget::{__bench, ControlFlowEffect};
use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

fn count_glass_primitives(rt: &mut Runtime) -> usize {
    __bench::paint_only(rt)
        .iter()
        .filter(|item| {
            matches!(
                item.primitive,
                Primitive::Glass { .. }
                    | Primitive::Backdrop { .. }
                    | Primitive::ProgressiveBlur { .. }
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
fn view_macro_constructs_followup_controls_with_glass_and_opaque_fallback() {
    let grad = LinearGradient::new(
        Point::new(0.0, 0.0),
        Point::new(1.0, 1.0),
        &[
            GradientStop::new(0.0, Color::from_srgb_u8(40, 120, 255, 255)),
            GradientStop::new(1.0, Color::from_srgb_u8(240, 90, 180, 255)),
        ],
    )
    .expect("valid gradient");

    let glass_root = view! {
        Column::new().gap(10.0).expect("gap") => {
            GlassSwitch::new(true);
            GlassSlider::new(50.0)
                .range(0.0, 100.0)
                .expect("range")
                .ticks([0.0, 50.0, 100.0]);
            GlassPad::new(0.25, 0.75)
                .fill(Paint::LinearGradient(grad))
                .expect("fill");
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 400, 1.0));
    rt.set_root(glass_root);
    rt.update(Instant::now());
    assert!(
        count_glass_primitives(&mut rt) >= 3,
        "GlassSwitch, GlassSlider, and GlassPad must emit glass primitives when enabled"
    );

    let opaque_root = view! {
        Column::new().gap(10.0).expect("gap") => {
            GlassSwitch::new(true).glass_enabled(false);
            GlassSlider::new(0.5).glass_enabled(false);
            GlassPad::new(0.5, 0.5)
                .fill(Paint::LinearGradient(grad))
                .expect("fill")
                .glass_enabled(false);
        }
    };
    rt.set_root(opaque_root);
    rt.update(Instant::now());
    assert_eq!(
        count_glass_primitives(&mut rt),
        0,
        "glass_enabled(false) must emit 0 glass primitives across all three controls"
    );
}

#[test]
fn glass_switch_click_drag_cancel_keyboard_and_disabled() {
    let checked = Signal::new(false);
    let events = Rc::new(RefCell::new(Vec::<bool>::new()));
    let disabled = Signal::new(false);

    let c_c = checked.clone();
    let e_c = Rc::clone(&events);
    let d_c = disabled.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(200, 100, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&c_c);
        cx.track(&d_c);
        let c_set = c_c.clone();
        let e_push = Rc::clone(&e_c);
        GlassSwitch::new(*c_c.read())
            .disabled(*d_c.read())
            .on_change(move |val| {
                c_set.set(val);
                e_push.borrow_mut().push(val);
            })
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    // 1. Click toggles false -> true.
    rt.dispatch(pointer_event(
        16.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        17.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    assert!(*checked.read());
    assert_eq!(*events.borrow(), vec![true]);

    // 2. Drag past threshold (50 -> 10) commits false.
    rt.dispatch(pointer_event(
        50.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        30.0,
        16.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        10.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(32));
    assert!(!*checked.read());
    assert_eq!(*events.borrow(), vec![true, false]);

    // 3. Cancel during drag does not emit on_change.
    rt.dispatch(pointer_event(
        16.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        48.0,
        16.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        48.0,
        16.0,
        PointerPhase::Cancel,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(48));
    assert!(!*checked.read());
    assert_eq!(*events.borrow(), vec![true, false]);

    // 4. Keyboard navigation: ArrowRight -> true, Space -> false, Enter -> true, ArrowLeft -> false.
    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::ArrowRight));
    rt.update(t0 + Duration::from_millis(64));
    assert!(*checked.read());

    rt.dispatch(key_down(Key::Space));
    rt.update(t0 + Duration::from_millis(80));
    assert!(!*checked.read());

    rt.dispatch(key_down(Key::Enter));
    rt.update(t0 + Duration::from_millis(96));
    assert!(*checked.read());

    rt.dispatch(key_down(Key::ArrowLeft));
    rt.update(t0 + Duration::from_millis(112));
    assert!(!*checked.read());

    // 5. Disabled ignores pointer and keyboard events.
    let count_before = events.borrow().len();
    disabled.set(true);
    rt.update(t0 + Duration::from_millis(128));
    rt.dispatch(pointer_event(
        20.0,
        16.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        20.0,
        16.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.dispatch(key_down(Key::Space));
    rt.update(t0 + Duration::from_millis(144));
    assert_eq!(events.borrow().len(), count_before);
}

#[test]
fn glass_slider_drag_flick_ticks_rubber_band_keyboard_and_disabled() {
    let val = Signal::new(25.0_f32);
    let changes = Rc::new(RefCell::new(Vec::<f32>::new()));
    let commits = Rc::new(RefCell::new(Vec::<f32>::new()));
    let disabled = Signal::new(false);

    let v_c = val.clone();
    let ch_c = Rc::clone(&changes);
    let cm_c = Rc::clone(&commits);
    let d_c = disabled.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 100, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&v_c);
        cx.track(&d_c);
        let v_chg = v_c.clone();
        let v_cmt = v_c.clone();
        let ch_push = Rc::clone(&ch_c);
        let cm_push = Rc::clone(&cm_c);
        SizedBox::width(240.0)
            .expect("width")
            .child(
                GlassSlider::new(*v_c.read())
                    .range(0.0, 100.0)
                    .expect("range")
                    .ticks([0.0, 25.0, 50.0, 75.0, 100.0])
                    .disabled(*d_c.read())
                    .on_change(move |v| {
                        v_chg.set(v);
                        ch_push.borrow_mut().push(v);
                    })
                    .on_commit(move |v| {
                        v_cmt.set(v);
                        cm_push.borrow_mut().push(v);
                    }),
            )
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);
    // Second update settles LayoutObserver track_size = 240.0.
    rt.update(t0 + Duration::from_millis(16));

    // 1. Pointer down near center (x=123, usable span [17..223], center=120 -> ~51.4 -> magnet snaps to 50.0).
    rt.dispatch(pointer_event(
        123.0,
        18.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(32));
    assert_eq!(*val.read(), 50.0);

    // Drag past right edge (rubber-band overscroll) and release slowly after >120ms to avoid flick.
    rt.dispatch(pointer_event(
        280.0,
        18.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(48));
    assert_eq!(*val.read(), 100.0);
    thread::sleep(Duration::from_millis(130));
    rt.dispatch(pointer_event(
        280.0,
        18.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(64));
    assert_eq!(commits.borrow().last().copied(), Some(100.0));

    // 2. Fast flick rightward from x=40 to x=90 -> coasts past release point (~35 -> >50).
    commits.borrow_mut().clear();
    rt.dispatch(pointer_event(
        40.0,
        18.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    thread::sleep(Duration::from_millis(10));
    rt.dispatch(pointer_event(
        90.0,
        18.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    let val_at_release = *val.read();
    rt.dispatch(pointer_event(
        90.0,
        18.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(80));
    let committed = commits.borrow().last().copied().unwrap();
    assert!(
        committed > val_at_release + 10.0,
        "fast flick should coast past release ({val_at_release} -> {committed})"
    );

    // 3. Keyboard navigation: Home -> 0, ArrowRight -> 25 (next tick), End -> 100, PageDown -> 90.
    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::Home));
    assert_eq!(*val.read(), 0.0);
    rt.dispatch(key_down(Key::ArrowRight));
    assert_eq!(*val.read(), 25.0);
    rt.dispatch(key_down(Key::End));
    assert_eq!(*val.read(), 100.0);
    rt.dispatch(key_down(Key::PageDown));
    assert_eq!(*val.read(), 90.0);

    // 4. Disabled ignores pointer & keyboard.
    let commit_count = commits.borrow().len();
    disabled.set(true);
    rt.update(t0 + Duration::from_millis(96));
    rt.dispatch(pointer_event(
        20.0,
        18.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        20.0,
        18.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.dispatch(key_down(Key::Home));
    assert_eq!(commits.borrow().len(), commit_count);
}

#[test]
fn glass_pad_drag_clamp_keyboard_and_disabled() {
    let pos = Signal::new((0.5_f32, 0.5_f32));
    let commits = Rc::new(RefCell::new(Vec::<(f32, f32)>::new()));
    let disabled = Signal::new(false);

    let p_c = pos.clone();
    let cm_c = Rc::clone(&commits);
    let d_c = disabled.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(300, 240, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&p_c);
        cx.track(&d_c);
        let p_chg = p_c.clone();
        let p_cmt = p_c.clone();
        let cm_push = Rc::clone(&cm_c);
        let (x, y) = *p_c.read();
        GlassPad::new(x, y)
            .size(Size::new(200.0, 140.0))
            .expect("size")
            .step(0.1)
            .expect("step")
            .disabled(*d_c.read())
            .on_change(move |nx, ny| p_chg.set((nx, ny)))
            .on_commit(move |nx, ny| {
                p_cmt.set((nx, ny));
                cm_push.borrow_mut().push((nx, ny));
            })
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    // 1. Pointer drag outside pad bounds clamps cleanly to [0.0, 1.0].
    rt.dispatch(pointer_event(
        100.0,
        70.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        500.0,
        -40.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    assert_eq!(*pos.read(), (1.0, 0.0));
    rt.dispatch(pointer_event(
        -40.0,
        400.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    assert_eq!(*pos.read(), (0.0, 1.0));
    assert_eq!(commits.borrow().last().copied(), Some((0.0, 1.0)));

    // 2. Keyboard navigation & clamping.
    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::Home));
    assert_eq!(*pos.read(), (0.0, 0.0));
    rt.dispatch(key_down(Key::ArrowRight));
    rt.dispatch(key_down(Key::ArrowDown));
    let (kx, ky) = *pos.read();
    assert!((kx - 0.1).abs() < 1e-4 && (ky - 0.1).abs() < 1e-4);
    rt.dispatch(key_down(Key::End));
    assert_eq!(*pos.read(), (1.0, 1.0));

    // 3. Disabled ignores pointer & keyboard.
    let commit_count = commits.borrow().len();
    disabled.set(true);
    rt.update(t0 + Duration::from_millis(16));
    rt.dispatch(pointer_event(
        100.0,
        70.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        100.0,
        70.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.dispatch(key_down(Key::Home));
    assert_eq!(commits.borrow().len(), commit_count);
}

#[test]
fn reduced_motion_snaps_followup_controls_with_zero_poll_frames() {
    let sw = Signal::new(false);
    let sl = Signal::new(0.2_f32);
    let pd = Signal::new((0.2_f32, 0.2_f32));

    let sw_c = sw.clone();
    let sl_c = sl.clone();
    let pd_c = pd.clone();

    let theme = Theme {
        reduced_motion: true,
        ..Theme::default()
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 400, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&sw_c);
        cx.track(&sl_c);
        cx.track(&pd_c);
        let (px, py) = *pd_c.read();
        ThemeProvider::new(theme.clone())
            .expect("theme")
            .child(
                Column::new()
                    .gap(12.0)
                    .expect("gap")
                    .push_child(GlassSwitch::new(*sw_c.read()))
                    .push_child(GlassSlider::new(*sl_c.read()))
                    .push_child(GlassPad::new(px, py)),
            )
            .build(cx)
    });

    let t0 = Instant::now();
    let eff0 = rt.update(t0);
    assert_ne!(eff0.control_flow, Some(ControlFlowEffect::Poll));

    sw.set(true);
    sl.set(0.85);
    pd.set((0.8, 0.9));
    let eff1 = rt.update(t0 + Duration::from_millis(16));
    assert_ne!(
        eff1.control_flow,
        Some(ControlFlowEffect::Poll),
        "reduced_motion must snap GlassSwitch, GlassSlider, and GlassPad with 0 Poll frames"
    );
}
