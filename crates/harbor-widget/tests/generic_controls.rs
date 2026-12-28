//! Runtime integration tests for the decoupled generic controls:
//! `Switch`, `Slider`, `Pad`, `TabBar`, and `Toolbar`.
//!
//! Verifies interaction (click, drag, keyboard, disabled state), `view!` macro
//! construction, and zero emission of glass/blur primitives.

use harbor_widget::__bench;
use harbor_widget::input::event::{
    Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
};
use harbor_widget::prelude::*;
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::Primitive;
use std::cell::RefCell;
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
fn generic_controls_compose_with_view_macro_and_emit_zero_glass_primitives() {
    let root = view! {
        Column::new().gap(10.0).expect("gap") => {
            Switch::new(true);
            Slider::new(0.4).ticks([0.0, 0.5, 1.0]).expect("ticks");
            Pad::new(0.25, 0.75);
            TabBar::new(
                [
                    TabItem::new("home", "Home").icon(LucideIcon::Check),
                    TabItem::new("code", "Code").icon(LucideIcon::ChevronDown),
                ],
                "home",
            );
            Toolbar::new() => {
                Button::text("Back");
                ToolbarSeparator::new();
                ToolbarSpacer::new();
                Button::text("Share");
            }
        }
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(500, 460, 1.0));
    rt.set_root(root);
    rt.update(Instant::now());
    assert_eq!(
        count_glass_primitives(&mut rt),
        0,
        "generic controls must emit 0 glass or progressive blur primitives"
    );
}

#[test]
fn switch_click_drag_keyboard_and_disabled() {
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
        Switch::new(*c_c.read())
            .disabled(*d_c.read())
            .on_change(move |val| {
                c_set.set(val);
                e_push.borrow_mut().push(val);
            })
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    // Click toggles false -> true
    rt.dispatch(pointer_event(
        16.0,
        12.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        17.0,
        12.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    assert!(*checked.read());
    assert_eq!(*events.borrow(), vec![true]);

    // Drag to left side commits false
    rt.dispatch(pointer_event(
        40.0,
        12.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        20.0,
        12.0,
        PointerPhase::Move,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        6.0,
        12.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(32));
    assert!(!*checked.read());
    assert_eq!(*events.borrow(), vec![true, false]);

    // Keyboard Tab -> ArrowRight -> Space -> ArrowLeft
    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::ArrowRight));
    rt.update(t0 + Duration::from_millis(48));
    assert!(*checked.read());

    rt.dispatch(key_down(Key::Space));
    rt.update(t0 + Duration::from_millis(64));
    assert!(!*checked.read());

    // Disabled ignores clicks and keyboard
    let count_before = events.borrow().len();
    disabled.set(true);
    rt.update(t0 + Duration::from_millis(80));
    rt.dispatch(pointer_event(
        16.0,
        12.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        16.0,
        12.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.dispatch(key_down(Key::Space));
    rt.update(t0 + Duration::from_millis(96));
    assert_eq!(events.borrow().len(), count_before);
}

#[test]
fn slider_drag_and_keyboard_stepping() {
    let val = Signal::new(50.0_f32);
    let changes = Rc::new(RefCell::new(Vec::<f32>::new()));
    let commits = Rc::new(RefCell::new(Vec::<f32>::new()));

    let v_c = val.clone();
    let ch_c = Rc::clone(&changes);
    let cm_c = Rc::clone(&commits);

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(260, 80, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&v_c);
        let v_set = v_c.clone();
        let ch_push = Rc::clone(&ch_c);
        let cm_push = Rc::clone(&cm_c);
        Slider::new(*v_c.read())
            .range(0.0, 100.0)
            .expect("range")
            .step(10.0)
            .expect("step")
            .on_change(move |v| {
                v_set.set(v);
                ch_push.borrow_mut().push(v);
            })
            .on_commit(move |v| cm_push.borrow_mut().push(v))
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::ArrowRight));
    rt.update(t0 + Duration::from_millis(16));
    rt.dispatch(key_down(Key::Home));
    rt.update(t0 + Duration::from_millis(32));
    rt.dispatch(key_down(Key::End));
    rt.update(t0 + Duration::from_millis(48));

    assert_eq!(*changes.borrow(), vec![60.0, 0.0, 100.0]);
    assert_eq!(*commits.borrow(), vec![60.0, 0.0, 100.0]);
}

#[test]
fn pad_pointer_drag_and_keyboard_stepping() {
    let coords = Signal::new((0.5_f32, 0.5_f32));
    let changes = Rc::new(RefCell::new(Vec::<(f32, f32)>::new()));
    let commits = Rc::new(RefCell::new(Vec::<(f32, f32)>::new()));

    let c_c = coords.clone();
    let ch_c = Rc::clone(&changes);
    let cm_c = Rc::clone(&commits);

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(240, 180, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&c_c);
        let c_set = c_c.clone();
        let ch_push = Rc::clone(&ch_c);
        let cm_push = Rc::clone(&cm_c);
        let (x, y) = *c_c.read();
        Pad::new(x, y)
            .size(Size::new(200.0, 150.0))
            .expect("size")
            .step(0.1)
            .expect("step")
            .on_change(move |nx, ny| {
                c_set.set((nx, ny));
                ch_push.borrow_mut().push((nx, ny));
            })
            .on_commit(move |nx, ny| cm_push.borrow_mut().push((nx, ny)))
            .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    rt.dispatch(pointer_event(
        14.0,
        14.0,
        PointerPhase::Down,
        PointerButton::Left,
    ));
    rt.dispatch(pointer_event(
        186.0,
        136.0,
        PointerPhase::Up,
        PointerButton::Left,
    ));
    rt.update(t0 + Duration::from_millis(16));
    assert!(!changes.borrow().is_empty());
    let last_commit = commits.borrow().last().copied().expect("pad commit");
    assert!((last_commit.0 - 1.0).abs() < 1e-4 && (last_commit.1 - 1.0).abs() < 1e-4);

    rt.dispatch(key_down(Key::Home));
    rt.update(t0 + Duration::from_millis(32));
    assert_eq!(commits.borrow().last().copied(), Some((0.0, 0.0)));
}

#[test]
fn tab_bar_skips_disabled_tabs_on_keyboard_navigation() {
    let selected = Signal::new(String::from("a"));
    let sel_c = selected.clone();

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(320, 60, 1.0));
    rt.set_root(move |cx: &mut BuildCx| {
        cx.track(&sel_c);
        let sel_set = sel_c.clone();
        TabBar::new(
            [
                TabItem::new("a", "A"),
                TabItem::new("b", "B").disabled(true),
                TabItem::new("c", "C"),
            ],
            sel_c.read().clone(),
        )
        .on_select(move |id| sel_set.set(id))
        .build(cx)
    });
    let t0 = Instant::now();
    rt.update(t0);

    rt.dispatch(key_down(Key::Tab));
    rt.dispatch(key_down(Key::ArrowRight));
    rt.update(t0 + Duration::from_millis(16));
    assert_eq!(*selected.read(), "c");
}
