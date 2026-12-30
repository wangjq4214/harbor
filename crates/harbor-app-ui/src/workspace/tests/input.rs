use super::*;

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn canceled_paste_press_cannot_replay_after_gate_focus_loss_or_surface_suspend() {
    use harbor_widget::winit::{NativeKeyboardMetadata, WindowPresenter, WinitAdapter};
    use winit::{
        event::{ElementState, WindowEvent},
        keyboard::{Key as NativeKey, KeyLocation, ModifiersState},
    };
    for (boundary, release_dropped) in [
        ("gate", true),
        ("focus", true),
        ("focus", false),
        ("surface", true),
    ] {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            4,
            20,
            std::io::empty(),
            Writer(bytes.clone()),
            || true,
        )));
        let (test_bridge, _handle) = remote_bridge_with_terminal(1, engine);
        let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
        let mut runtime = mount(controller.clone(), 1000, 320);
        controller
            .tabs()
            .sync(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
        runtime.update(Instant::now());
        runtime.request_focus(&controller.terminal_focus());
        let mut adapter = WinitAdapter::new();
        adapter.handle_event(
            &mut runtime,
            &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
        );
        let key = NativeKey::Character("v".into());
        adapter.handle_keyboard_input(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
        );
        assert_eq!(controller.drain_actions()[0].command, AppCommand::Paste);
        assert!(bytes.lock().unwrap().is_empty());
        match boundary {
            "gate" => {
                runtime.cancel_active_input_ownership(Point::ZERO);
            }
            "focus" => {
                adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
            }
            "surface" => {
                let mut presenter = WindowPresenter::new(1000, 320, 1.0);
                presenter.handle_event_with_size(
                    &mut adapter,
                    &mut runtime,
                    &WindowEvent::Resized(winit::dpi::PhysicalSize::new(0, 0)),
                    Some((0, 0)),
                );
                presenter.handle_event_with_size(
                    &mut adapter,
                    &mut runtime,
                    &WindowEvent::Resized(winit::dpi::PhysicalSize::new(1000, 320)),
                    Some((1000, 320)),
                );
            }
            _ => unreachable!(),
        }
        // Windows focus transitions synthesize release/gain-press events
        // with repeat=false. Neither may clear canceled ownership or replay
        // the chord; exercise the exact metadata route used by WindowEvent.
        adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &key,
            ElementState::Released,
            KeyLocation::Standard,
            NativeKeyboardMetadata {
                repeat: false,
                is_synthetic: true,
                ..NativeKeyboardMetadata::default()
            },
        );
        adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
        adapter.handle_event(
            &mut runtime,
            &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
        );
        adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
            NativeKeyboardMetadata {
                repeat: false,
                is_synthetic: true,
                ..NativeKeyboardMetadata::default()
            },
        );
        adapter.handle_keyboard_input_with_repeat(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
            true,
        );
        assert!(
            controller.drain_actions().is_empty(),
            "synthetic lifecycle: {boundary}"
        );
        assert!(
            bytes.lock().unwrap().is_empty(),
            "synthetic lifecycle: {boundary}"
        );
        adapter.handle_event(
            &mut runtime,
            &WindowEvent::ModifiersChanged(ModifiersState::empty().into()),
        );
        // A still-held repeat remains consumed, but the canceled action must
        // not execute. The confirmation gate then drops the physical key-up.
        adapter.handle_keyboard_input_with_repeat(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
            true,
        );
        assert!(controller.drain_actions().is_empty(), "{boundary}");
        assert!(bytes.lock().unwrap().is_empty(), "{boundary}");
        adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
        if !release_dropped {
            adapter.handle_keyboard_input(
                &mut runtime,
                &key,
                ElementState::Released,
                KeyLocation::Standard,
            );
            assert!(controller.drain_actions().is_empty());
            assert!(bytes.lock().unwrap().is_empty());
        }
        // A genuinely new native press must be ordinary input, with or without a lost release.
        adapter.handle_keyboard_input(
            &mut runtime,
            &key,
            ElementState::Pressed,
            KeyLocation::Standard,
        );
        adapter.handle_keyboard_input(
            &mut runtime,
            &key,
            ElementState::Released,
            KeyLocation::Standard,
        );
        assert!(controller.drain_actions().is_empty(), "{boundary}");
        assert_eq!(*bytes.lock().unwrap(), b"v", "{boundary}");
    }
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn restoring_terminal_after_palette_blur_waits_for_window_focus_to_blink() {
    use harbor_widget::winit::WinitAdapter;
    use winit::event::WindowEvent;

    let terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
    let (test_bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&terminal));
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 320);
    let mut adapter = WinitAdapter::new();
    let blinking = || {
        terminal
            .lock()
            .unwrap()
            .frame_demand(Instant::now())
            .deadline
            .is_some()
    };
    runtime.request_focus(&controller.terminal_focus());
    assert!(blinking());
    runtime.request_focus(&controller.open_palette());
    runtime.update(Instant::now());
    assert!(!blinking());
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    assert!(controller.cancel_palette());
    runtime.request_focus(&controller.terminal_focus());
    runtime.update(Instant::now());
    assert!(!blinking());
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    assert!(blinking());
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn programmatic_terminal_focus_reaches_ime_provider_and_preedit_input() {
    let terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
    let (test_bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&terminal));
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 320);

    let focus = runtime.request_focus(&controller.terminal_focus());
    assert!(focus.request_redraw);
    let effects = runtime.update(Instant::now());
    let ime = effects.ime.expect("focused terminal IME effect");
    assert_eq!(ime.allowed, Some(true));

    runtime.dispatch(UiEvent::ImePreedit(
        harbor_widget::input::event::ImePreedit::new("draft", Some((0, 5))),
    ));
    assert_eq!(
        terminal
            .lock()
            .unwrap()
            .preedit()
            .map(|value| value.text.as_str()),
        Some("draft")
    );
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn ctrl_c_and_ctrl_shift_c_preserve_selection_across_real_modifier_key_down_before_copy() {
    use harbor_terminal::input::{
        TerminalEvent, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
    };
    use harbor_terminal::render::{RenderTarget, TextMetrics};
    use harbor_widget::winit::WinitAdapter;
    use winit::{
        event::{ElementState, WindowEvent},
        keyboard::{Key as NativeKey, KeyLocation, ModifiersState, NamedKey},
    };

    for use_shift in [false, true] {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            4,
            20,
            std::io::empty(),
            Writer(bytes.clone()),
            || true,
        )));
        {
            let mut guard = engine.lock().unwrap();
            guard.set_input_geometry(
                RenderTarget::new((0.0, 0.0), (400, 200), (1000, 320)),
                &TextMetrics {
                    cell_width: 8.0,
                    line_height: 16.0,
                    ..harbor_widget::runtime::DEFAULT_TEXT_METRICS
                },
            );
            guard.put_str("hello world");
            for (phase, x) in [
                (TerminalPointerPhase::Down, 20.0),
                (TerminalPointerPhase::Move, 52.0),
                (TerminalPointerPhase::Up, 52.0),
            ] {
                guard
                    .handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
                        (x, 20.0),
                        phase,
                        TerminalPointerButton::Left,
                        1,
                    )))
                    .unwrap();
            }
            assert!(guard.has_non_empty_selection());
        }

        let (test_bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&engine));
        let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
        let mut runtime = mount(controller.clone(), 1000, 320);
        controller
            .tabs()
            .sync(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
        runtime.update(Instant::now());
        runtime.request_focus(&controller.terminal_focus());

        let mut adapter = WinitAdapter::new();
        adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
        adapter.handle_keyboard_input(
            &mut runtime,
            &NativeKey::Named(NamedKey::Control),
            ElementState::Pressed,
            KeyLocation::Left,
        );
        let mut mods = ModifiersState::CONTROL;
        adapter.handle_event(&mut runtime, &WindowEvent::ModifiersChanged(mods.into()));
        if use_shift {
            adapter.handle_keyboard_input(
                &mut runtime,
                &NativeKey::Named(NamedKey::Shift),
                ElementState::Pressed,
                KeyLocation::Left,
            );
            mods |= ModifiersState::SHIFT;
            adapter.handle_event(&mut runtime, &WindowEvent::ModifiersChanged(mods.into()));
        }

        assert!(
            engine.lock().unwrap().has_non_empty_selection(),
            "pressing modifier keys alone must not clear selection (use_shift={use_shift})"
        );

        let c_key = NativeKey::Character(if use_shift { "C" } else { "c" }.into());
        adapter.handle_keyboard_input(
            &mut runtime,
            &c_key,
            ElementState::Pressed,
            KeyLocation::Standard,
        );

        let expected = if use_shift {
            AppCommand::Copy
        } else {
            AppCommand::CopyOrInterrupt
        };
        assert_eq!(
            controller
                .drain_actions()
                .into_iter()
                .map(|r| r.command)
                .collect::<Vec<_>>(),
            vec![expected]
        );
        assert!(
            bytes.lock().unwrap().is_empty(),
            "copy must not emit ^C to PTY (use_shift={use_shift})"
        );
        assert!(engine.lock().unwrap().has_non_empty_selection());
    }
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn programmatic_terminal_focus_forwards_tab_and_shift_tab_to_pty() {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(Arc::clone(&bytes)),
        || true,
    )));
    let (test_bridge, _handle) = remote_bridge_with_terminal(1, engine);
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 320);

    runtime.request_focus(&controller.terminal_focus());
    let focused = runtime
        .input()
        .focused()
        .expect("terminal_focus focuses the terminal surface");

    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    assert_eq!(runtime.input().focused(), Some(focused));
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    )));
    assert_eq!(runtime.input().focused(), Some(focused));
    assert_eq!(bytes.lock().unwrap().as_slice(), b"\t\x1b[Z");
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn injected_vk_packet_and_unidentified_key_without_wm_char_reach_terminal_pty() {
    use harbor_widget::winit::{NativeKeyboardMetadata, WinitAdapter};
    use winit::{
        event::{ElementState, WindowEvent},
        keyboard::{
            Key as NativeKey, KeyCode, KeyLocation, ModifiersState, NativeKey as WinitNativeKey,
            NativeKeyCode, PhysicalKey,
        },
    };

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(Arc::clone(&bytes)),
        || true,
    )));
    let (test_bridge, _handle) = remote_bridge_with_terminal(1, engine);
    let controller = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut runtime = mount(controller.clone(), 1000, 320);
    controller
        .tabs()
        .sync(vec![snapshot(1, true, false)], Some(test_bridge), 1000.0);
    runtime.update(Instant::now());
    runtime.request_focus(&controller.terminal_focus());

    let mut adapter = WinitAdapter::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));

    // 1. VK_PACKET Unicode injections (ASCII + CJK + Enter).
    let vk_packet = NativeKey::Unidentified(WinitNativeKey::Windows(0xE7));
    let zero_physical = Some(PhysicalKey::Unidentified(NativeKeyCode::Windows(0)));
    for text in ["a", "中", "\r"] {
        adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &vk_packet,
            ElementState::Pressed,
            KeyLocation::Standard,
            NativeKeyboardMetadata {
                physical_key: zero_physical,
                key_without_modifiers: Some(vk_packet.clone()),
                text: Some(text.into()),
                ..NativeKeyboardMetadata::default()
            },
        );
    }

    // 2. WM_KEYDOWN without WM_CHAR ('a', then Ctrl+C).
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &NativeKey::Unidentified(WinitNativeKey::Windows(0x41)),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            key_without_modifiers: Some(NativeKey::Character("a".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyA)),
            ..NativeKeyboardMetadata::default()
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &NativeKey::Unidentified(WinitNativeKey::Windows(0x43)),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            key_without_modifiers: Some(NativeKey::Character("c".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyC)),
            ..NativeKeyboardMetadata::default()
        },
    );

    assert_eq!(bytes.lock().unwrap().as_slice(), b"a\xE4\xB8\xAD\ra\x03");
}
