use harbor_widget::{
    ActionHandler, ActionOutcome, EditableText, FocusHandle, FocusScope, KeyChord, ShortcutMap,
    TextEditingController, TextField, TextSelection,
    effects::{ClipboardEffect, ClipboardEffectError},
    input::event::{
        FocusEvent, ImePreedit, Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent,
        PointerPhase, UiEvent,
    },
    layout::Point,
    renderer::Viewport,
    runtime::Runtime,
    signal::Signal,
    view::{BuildCx, Component, View},
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

fn key(key: Key, modifiers: Modifiers) -> UiEvent {
    UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers))
}
fn ctrl(ch: char) -> UiEvent {
    key(
        Key::Character(ch),
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    )
}
fn press(runtime: &mut Runtime, key_value: Key) {
    runtime.dispatch(key(key_value, Modifiers::default()));
}
fn update(runtime: &mut Runtime) {
    runtime.update(Instant::now());
}
fn mount(component: impl Component + 'static) -> Runtime {
    let mut runtime = Runtime::new();
    runtime.set_root(component);
    update(&mut runtime);
    assert!(runtime.focus_first_focusable());
    update(&mut runtime);
    runtime
}
fn request(runtime: &mut Runtime, event: UiEvent) -> u64 {
    let effects = runtime.dispatch(event);
    match effects.clipboard {
        Some(ClipboardEffect::Editor(request)) => request.id,
        other => panic!("missing tagged clipboard operation: {other:?}"),
    }
}
fn pointer(x: f32, y: f32, phase: PointerPhase) -> UiEvent {
    UiEvent::Pointer(PointerEvent::new(
        Point::new(x, y),
        phase,
        PointerButton::Left,
        1,
    ))
}

#[test]
fn keyboard_replacement_history_and_notifications_are_editor_local() {
    let c = TextEditingController::new("abcd");
    let changes = Rc::new(Cell::new(0));
    let observed = changes.clone();
    let mut runtime =
        mount(TextField::new(c.clone()).on_change(move |_| observed.set(observed.get() + 1)));
    press(&mut runtime, Key::Home);
    press(&mut runtime, Key::ArrowRight);
    press(&mut runtime, Key::Character('X'));
    assert_eq!(c.text(), "aXbcd");
    runtime.dispatch(key(
        Key::ArrowRight,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    ));
    press(&mut runtime, Key::Character('Y'));
    assert_eq!(c.text(), "aXYcd");
    runtime.dispatch(ctrl('z'));
    assert_eq!(c.text(), "aXbcd");
    runtime.dispatch(ctrl('y'));
    assert_eq!(c.text(), "aXYcd");
    assert_eq!(changes.get(), 4);
    c.set_text("programmatic");
    update(&mut runtime);
    assert_eq!(changes.get(), 4);
    runtime.dispatch(ctrl('a'));
    press(&mut runtime, Key::Delete);
    assert_eq!(c.text(), "");
    assert!(runtime.drain_external_input().is_empty());
}

#[test]
fn tagged_clipboard_cut_waits_for_success_and_paste_rejects_stale_revisions() {
    let c = TextEditingController::new("abc");
    let mut runtime = mount(EditableText::new(c.clone()));
    c.set_selection(TextSelection {
        anchor: 1,
        extent: 2,
    });
    let cut = request(&mut runtime, ctrl('x'));
    assert_eq!(c.text(), "abc");
    runtime.complete_clipboard(cut, Err(ClipboardEffectError::WriteFailed));
    assert_eq!(c.text(), "abc");
    let cut = request(&mut runtime, ctrl('x'));
    runtime.complete_clipboard(cut, Ok(String::new()));
    assert_eq!(c.text(), "ac");
    let paste = request(&mut runtime, ctrl('v'));
    runtime.complete_clipboard(paste, Ok("你".into()));
    assert_eq!(c.text(), "a你c");
    let stale = request(&mut runtime, ctrl('v'));
    press(&mut runtime, Key::Home);
    runtime.complete_clipboard(stale, Ok("wrong".into()));
    assert_eq!(c.text(), "a你c");
    let failed = request(&mut runtime, ctrl('v'));
    runtime.complete_clipboard(failed, Err(ClipboardEffectError::ReadFailed));
    assert_eq!(c.text(), "a你c");
}

#[test]
fn clipboard_completion_cannot_follow_focus_or_remounted_controller() {
    let first = TextEditingController::new("first");
    let second = TextEditingController::new("second");
    let a = FocusHandle::new();
    let b = FocusHandle::new();
    let mut runtime = mount(
        FocusScope::new().child(
            harbor_widget::widgets::stack::Stack::new()
                .push_child(TextField::new(first.clone()).focus_handle(a))
                .push_child(TextField::new(second.clone()).focus_handle(b)),
        ),
    );
    let request_id = request(&mut runtime, ctrl('v'));
    runtime.request_focus(&b);
    runtime.complete_clipboard(request_id, Ok("wrong".into()));
    assert_eq!(first.text(), "first");
    assert_eq!(second.text(), "second");
    runtime.request_focus(&a);
    let removed = request(&mut runtime, ctrl('v'));
    runtime.set_root(TextField::new(second.clone()).focus_handle(a));
    update(&mut runtime);
    runtime.request_focus(&a);
    runtime.complete_clipboard(removed, Ok("wrong".into()));
    assert_eq!(second.text(), "second");
}

#[test]
fn ime_composition_does_not_notify_or_double_submit_and_loss_clears_it() {
    let c = TextEditingController::new("ab");
    let changed = Rc::new(Cell::new(0));
    let submits = Rc::new(Cell::new(0));
    let (changes, submitted) = (changed.clone(), submits.clone());
    let mut runtime = mount(
        EditableText::new(c.clone())
            .on_change(move |_| changes.set(changes.get() + 1))
            .on_submit(move |_| submitted.set(submitted.get() + 1)),
    );
    c.set_selection(TextSelection::collapsed(1));
    runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("ni", Some((0, 2)))));
    assert_eq!(c.text(), "ab");
    assert_eq!(changed.get(), 0);
    press(&mut runtime, Key::Enter);
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("你".into())));
    press(&mut runtime, Key::Enter); // repeat of the IME-owned physical press
    assert_eq!(submits.get(), 0);
    assert_eq!(c.text(), "a你b");
    assert_eq!(changed.get(), 1);
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
        Key::Enter,
        Default::default(),
    )));
    press(&mut runtime, Key::Enter);
    assert_eq!(submits.get(), 1);
    runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("draft", None)));
    runtime.dispatch(UiEvent::Focus(FocusEvent::Lost));
    assert!(c.value().composition.is_none());
    assert_eq!(c.text(), "a你b");
    assert_eq!(
        runtime.update(Instant::now()).ime.unwrap().allowed,
        Some(false)
    );
}

#[test]
fn pointer_selection_and_capture_use_current_scrolled_geometry() {
    let c = TextEditingController::new("abcdefghij");
    let mut runtime = mount(EditableText::new(c.clone()));
    runtime.set_viewport(Viewport::new(42, 25, 1.0));
    update(&mut runtime);
    press(&mut runtime, Key::Home);
    update(&mut runtime);
    runtime.dispatch(pointer(10.0, 5.0, PointerPhase::Down));
    runtime.dispatch(pointer(30.0, 5.0, PointerPhase::Move));
    assert_eq!(c.selected_text(), "bc");
    runtime.dispatch(pointer(500.0, 5.0, PointerPhase::Up));
    assert!(runtime.input().captor(1).is_none());
    press(&mut runtime, Key::End);
    update(&mut runtime);
    let effect = runtime.update(Instant::now()).ime.unwrap();
    assert_eq!(effect.allowed, Some(true));
    assert!(effect.position.unwrap().x <= 42.0);
    runtime.dispatch(pointer(20.0, 5.0, PointerPhase::Down));
    assert!(c.value().selection.extent >= 6);
    runtime.dispatch(pointer(20.0, 5.0, PointerPhase::Cancel));
    assert!(runtime.input().captor(1).is_none());
    runtime.set_viewport(Viewport::new(84, 50, 2.0));
    update(&mut runtime);
    assert!(
        runtime
            .update(Instant::now())
            .ime
            .unwrap()
            .position
            .unwrap()
            .x
            <= 42.0
    );
}

#[derive(Clone)]
struct Modes {
    controller: TextEditingController,
    mode: Signal<u8>,
}
impl Component for Modes {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.mode);
        TextField::new(self.controller.clone())
            .disabled(*self.mode.read() == 2)
            .read_only(*self.mode.read() == 1)
            .build(cx)
    }
}

#[test]
fn readonly_and_disabled_modes_block_mutation_and_inflight_paste() {
    let c = TextEditingController::new("fixture");
    let mode = Signal::new(0);
    let mut runtime = mount(Modes {
        controller: c.clone(),
        mode: mode.clone(),
    });
    runtime.dispatch(ctrl('a'));
    let paste = request(&mut runtime, ctrl('v'));
    mode.set(1);
    update(&mut runtime);
    runtime.complete_clipboard(paste, Ok("wrong".into()));
    press(&mut runtime, Key::Delete);
    runtime.dispatch(ctrl('x'));
    assert_eq!(c.text(), "fixture");
    let copied = runtime.dispatch(ctrl('c'));
    assert!(matches!(copied.clipboard, Some(ClipboardEffect::Editor(_))));
    mode.set(2);
    update(&mut runtime);
    press(&mut runtime, Key::Character('x'));
    assert_eq!(c.text(), "fixture");
    assert!(!runtime.focus_first_focusable());
}

#[test]
fn editor_chords_bypass_terminal_like_actions_but_other_shortcuts_still_work() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let c = TextEditingController::new("abc");
    let shortcuts = ShortcutMap::new()
        .bind(
            KeyChord::new(
                Key::Character('c'),
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            ),
            1_u8,
        )
        .bind(KeyChord::new(Key::F3, Default::default()), 2_u8);
    let actions = ActionHandler::new(move |_: u8| {
        observed.fetch_add(1, Ordering::SeqCst);
        ActionOutcome::Consumed
    });
    let mut runtime = mount(move |_cx: &mut BuildCx| {
        harbor_widget::view! { actions.clone() => {
            shortcuts.clone() => { TextField::new(c.clone()); }
        } }
    });
    runtime.dispatch(ctrl('a'));
    let effect = runtime.dispatch(ctrl('c'));
    assert!(matches!(effect.clipboard, Some(ClipboardEffect::Editor(_))));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    press(&mut runtime, Key::F3);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn unicode_deletion_through_runtime_and_rebuild_preserves_history() {
    let c = TextEditingController::new("a👨‍👩‍👧‍👦e\u{301}界");
    let mode = Signal::new(0);
    let mut runtime = mount(Modes {
        controller: c.clone(),
        mode: mode.clone(),
    });
    press(&mut runtime, Key::Backspace);
    press(&mut runtime, Key::Backspace);
    assert_eq!(c.text(), "a👨‍👩‍👧‍👦");
    mode.set(0); // force an unrelated root rebuild
    update(&mut runtime);
    runtime.dispatch(ctrl('z'));
    assert_eq!(c.text(), "a👨‍👩‍👧‍👦e\u{301}");
    assert!(runtime.input().captor(1).is_none());
}

#[test]
fn ime_commit_stays_with_its_composition_owner_across_focus_and_root_replacement() {
    for transition in ["focus", "return", "root"] {
        let a = TextEditingController::new("");
        let b = TextEditingController::new("");
        let af = FocusHandle::new();
        let bf = FocusHandle::new();
        let mut runtime = mount(
            harbor_widget::Column::new()
                .push_child(TextField::new(a.clone()).focus_handle(af))
                .push_child(TextField::new(b.clone()).focus_handle(bf)),
        );
        runtime.request_focus(&af);
        runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("old", None)));
        match transition {
            "root" => {
                runtime.set_root(TextField::new(b.clone()).focus_handle(bf));
                runtime.request_focus(&bf);
            }
            "return" => {
                runtime.request_focus(&bf);
                runtime.request_focus(&af);
            }
            _ => {
                runtime.request_focus(&bf);
            }
        }
        update(&mut runtime);
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("late".into())));
        assert_eq!(a.text(), "", "{transition}");
        assert_eq!(b.text(), "", "{transition}");
        // A new composition binds to the new focus; fencing an old commit must
        // not disable ordinary IME editing in the destination.
        runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("new", None)));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("新".into())));
        assert_eq!(
            if transition == "return" {
                a.text()
            } else {
                b.text()
            },
            "新"
        );
    }
}

#[test]
fn both_editor_layers_preserve_defaults_readonly_copy_and_disabled_rebuilds() {
    for decorated in [false, true] {
        let controller = TextEditingController::new("fixture");
        let mode = Signal::new(0u8);
        let observed_mode = mode.clone();
        let observed_controller = controller.clone();
        let mut runtime = mount(move |cx: &mut BuildCx| {
            cx.track(&observed_mode);
            let mode = *observed_mode.read();
            if decorated {
                let field = TextField::new(observed_controller.clone());
                if mode == 0 {
                    field.build(cx)
                } else {
                    field.disabled(mode == 2).read_only(mode == 1).build(cx)
                }
            } else {
                let editor = EditableText::new(observed_controller.clone());
                if mode == 0 {
                    editor.build(cx)
                } else {
                    editor.disabled(mode == 2).read_only(mode == 1).build(cx)
                }
            }
        });
        runtime.dispatch(ctrl('a'));
        press(&mut runtime, Key::Character('x'));
        assert_eq!(controller.text(), "x", "default is enabled");
        mode.set(1);
        update(&mut runtime);
        runtime.dispatch(ctrl('a'));
        press(&mut runtime, Key::Delete);
        assert_eq!(controller.text(), "x");
        assert!(matches!(
            runtime.dispatch(ctrl('c')).clipboard,
            Some(ClipboardEffect::Editor(_))
        ));
        runtime.dispatch(pointer(8.0, 8.0, PointerPhase::Down));
        assert!(runtime.input().captor(1).is_some());
        mode.set(2);
        update(&mut runtime);
        assert!(runtime.input().captor(1).is_none());
        assert!(!runtime.focus_first_focusable());
        runtime.dispatch(pointer(8.0, 8.0, PointerPhase::Down));
        runtime.dispatch(pointer(8.0, 8.0, PointerPhase::Up));
        assert!(runtime.input().captor(1).is_none());
        press(&mut runtime, Key::Character('y'));
        assert_eq!(controller.text(), "x");
        mode.set(3); // explicit disabled(false) restores eligibility and editing
        update(&mut runtime);
        assert!(runtime.focus_first_focusable());
        runtime.dispatch(ctrl('a'));
        press(&mut runtime, Key::Character('z'));
        assert_eq!(controller.text(), "z");
    }
}

#[test]
fn explicit_vertical_directions_and_text_callbacks_keep_ime_priority_data_and_submit_modifiers() {
    use harbor_widget::VerticalDirection::{Down, Up};
    use std::cell::RefCell;
    for decorated in [false, true] {
        let controller = TextEditingController::new("a");
        let directions = Rc::new(RefCell::new(Vec::new()));
        let changes = Rc::new(RefCell::new(Vec::new()));
        let submits = Rc::new(RefCell::new(Vec::new()));
        let (navigate, changed, submitted) = (directions.clone(), changes.clone(), submits.clone());
        let observed = controller.clone();
        let mut runtime = if decorated {
            mount(
                TextField::new(controller.clone())
                    .on_vertical_navigation(move |direction| navigate.borrow_mut().push(direction))
                    .on_change(move |text| {
                        changed
                            .borrow_mut()
                            .push((text.to_owned(), observed.text()))
                    })
                    .on_submit(move |modifiers| submitted.borrow_mut().push(modifiers)),
            )
        } else {
            mount(
                EditableText::new(controller.clone())
                    .on_vertical_navigation(move |direction| navigate.borrow_mut().push(direction))
                    .on_change(move |text| {
                        changed
                            .borrow_mut()
                            .push((text.to_owned(), observed.text()))
                    })
                    .on_submit(move |modifiers| submitted.borrow_mut().push(modifiers)),
            )
        };
        press(&mut runtime, Key::ArrowUp);
        press(&mut runtime, Key::ArrowDown);
        assert_eq!(&*directions.borrow(), &[Up, Down]);
        for modifiers in [
            Modifiers {
                shift: true,
                ..Default::default()
            },
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Modifiers {
                meta: true,
                ..Default::default()
            },
        ] {
            runtime.dispatch(key(Key::ArrowDown, modifiers));
        }
        assert_eq!(&*directions.borrow(), &[Up, Down]);
        runtime.dispatch(UiEvent::ImePreedit(ImePreedit::new("draft", None)));
        press(&mut runtime, Key::ArrowUp);
        press(&mut runtime, Key::ArrowDown);
        press(&mut runtime, Key::Enter);
        assert_eq!(&*directions.borrow(), &[Up, Down]);
        assert!(submits.borrow().is_empty());
        assert!(changes.borrow().is_empty());
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("你".into())));
        assert_eq!(
            &*changes.borrow(),
            &[("a你".to_string(), "a你".to_string())]
        );
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Enter,
            Modifiers::default(),
        )));
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        runtime.dispatch(key(Key::Enter, shift));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(Key::Enter, shift)));
        press(&mut runtime, Key::NumpadEnter);
        assert_eq!(&*submits.borrow(), &[shift, Modifiers::default()]);
        controller.set_text("programmatic");
        controller.set_selection(TextSelection::collapsed(0));
        update(&mut runtime);
        assert_eq!(changes.borrow().len(), 1);
    }
}

#[test]
fn editable_text_owns_home_end_and_yields_ctrl_shift_chords_to_ancestor_shortcuts() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Shortcut {
        Home,
        End,
        Copy,
    }

    let fired: Rc<std::cell::RefCell<Vec<Shortcut>>> = Rc::default();
    let recorded = fired.clone();
    let controller = TextEditingController::new("hello");
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };
    let mut runtime = mount(
        ActionHandler::new(move |action: Shortcut| {
            recorded.borrow_mut().push(action);
            ActionOutcome::Consumed
        })
        .child(
            ShortcutMap::new()
                .bind(
                    KeyChord::new(Key::Home, Modifiers::default()),
                    Shortcut::Home,
                )
                .bind(KeyChord::new(Key::End, Modifiers::default()), Shortcut::End)
                .bind(
                    KeyChord::new(Key::Character('c'), ctrl_shift),
                    Shortcut::Copy,
                )
                .child(EditableText::new(controller.clone())),
        ),
    );

    assert_eq!(controller.value().selection.extent, 5);
    press(&mut runtime, Key::Home);
    assert_eq!(controller.value().selection.extent, 0);
    press(&mut runtime, Key::End);
    assert_eq!(controller.value().selection.extent, 5);
    assert!(fired.borrow().is_empty());

    let effects = runtime.dispatch(key(Key::Character('C'), ctrl_shift));
    assert!(effects.clipboard.is_none());
    assert_eq!(&*fired.borrow(), &[Shortcut::Copy]);
}
