use super::*;
use crate::model::{
    KITTY_KEYBOARD_FLAG_DISAMBIGUATE, KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS,
    KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES, KITTY_KEYBOARD_FLAG_REPORT_EVENTS, MouseTrackingMode,
};
use crate::types::{
    TerminalKeyMetadata, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

fn key_down(key: TerminalKey, modifiers: TerminalModifiers) -> TerminalEvent {
    TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(key, modifiers))
}

#[test]
fn should_encode_focus_transitions_as_fixed_csi_sequences() {
    assert_eq!(encode_focus(TerminalFocusEvent::Gained), b"\x1b[I");
    assert_eq!(encode_focus(TerminalFocusEvent::Lost), b"\x1b[O");
}

#[test]
fn direct_encoding_preserves_insert_and_function_key_sequences() {
    let expected: &[(TerminalKey, &[u8])] = &[
        (TerminalKey::Insert, b"\x1b[2~"),
        (TerminalKey::F1, b"\x1bOP"),
        (TerminalKey::F2, b"\x1bOQ"),
        (TerminalKey::F3, b"\x1bOR"),
        (TerminalKey::F4, b"\x1bOS"),
        (TerminalKey::F5, b"\x1b[15~"),
        (TerminalKey::F6, b"\x1b[17~"),
        (TerminalKey::F7, b"\x1b[18~"),
        (TerminalKey::F8, b"\x1b[19~"),
        (TerminalKey::F9, b"\x1b[20~"),
        (TerminalKey::F10, b"\x1b[21~"),
        (TerminalKey::F11, b"\x1b[23~"),
        (TerminalKey::F12, b"\x1b[24~"),
    ];

    for &(key, sequence) in expected {
        assert_eq!(
            encode(
                &key_down(key, TerminalModifiers::default()),
                InputModes {
                    application_cursor: true,
                    ..InputModes::default()
                },
            ),
            Some(sequence.to_vec()),
            "unexpected sequence for {key:?}",
        );
    }
}

#[test]
fn direct_encoding_preserves_modified_insert_and_function_key_sequences() {
    let expected: &[(TerminalKey, &[u8])] = &[
        (TerminalKey::Insert, b"\x1b[2;5~"),
        (TerminalKey::F1, b"\x1b[1;5P"),
        (TerminalKey::F2, b"\x1b[1;5Q"),
        (TerminalKey::F3, b"\x1b[1;5R"),
        (TerminalKey::F4, b"\x1b[1;5S"),
        (TerminalKey::F5, b"\x1b[15;5~"),
        (TerminalKey::F6, b"\x1b[17;5~"),
        (TerminalKey::F7, b"\x1b[18;5~"),
        (TerminalKey::F8, b"\x1b[19;5~"),
        (TerminalKey::F9, b"\x1b[20;5~"),
        (TerminalKey::F10, b"\x1b[21;5~"),
        (TerminalKey::F11, b"\x1b[23;5~"),
        (TerminalKey::F12, b"\x1b[24;5~"),
    ];
    let modifiers = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };

    for &(key, sequence) in expected {
        assert_eq!(
            encode(&key_down(key, modifiers), InputModes::default()),
            Some(sequence.to_vec()),
            "unexpected modified sequence for {key:?}",
        );
    }
}

/// One key with its normal, application-cursor, shift, and ctrl sequences.
type KeySequences = (
    TerminalKey,
    &'static [u8],
    &'static [u8],
    &'static [u8],
    &'static [u8],
);

#[test]
fn cursor_and_home_end_keys_follow_xterm_modes_and_modifier_encoding() {
    // xterm-256color's kcu*1/khome/kend describe smkx (?1h) mode.
    let keys: &[KeySequences] = &[
        (
            TerminalKey::ArrowUp,
            b"\x1b[A",
            b"\x1bOA",
            b"\x1b[1;2A",
            b"\x1b[1;5A",
        ),
        (
            TerminalKey::ArrowDown,
            b"\x1b[B",
            b"\x1bOB",
            b"\x1b[1;2B",
            b"\x1b[1;5B",
        ),
        (
            TerminalKey::ArrowRight,
            b"\x1b[C",
            b"\x1bOC",
            b"\x1b[1;2C",
            b"\x1b[1;5C",
        ),
        (
            TerminalKey::ArrowLeft,
            b"\x1b[D",
            b"\x1bOD",
            b"\x1b[1;2D",
            b"\x1b[1;5D",
        ),
        (
            TerminalKey::Home,
            b"\x1b[H",
            b"\x1bOH",
            b"\x1b[1;2H",
            b"\x1b[1;5H",
        ),
        (
            TerminalKey::End,
            b"\x1b[F",
            b"\x1bOF",
            b"\x1b[1;2F",
            b"\x1b[1;5F",
        ),
    ];
    for application_cursor in [false, true] {
        let modes = InputModes {
            application_cursor,
            ..InputModes::default()
        };
        for &(key, normal, application, shift, ctrl) in keys {
            for (modifiers, expected) in [
                (
                    TerminalModifiers::default(),
                    if application_cursor {
                        application
                    } else {
                        normal
                    },
                ),
                (
                    TerminalModifiers {
                        shift: true,
                        ..TerminalModifiers::default()
                    },
                    shift,
                ),
                (
                    TerminalModifiers {
                        ctrl: true,
                        ..TerminalModifiers::default()
                    },
                    ctrl,
                ),
            ] {
                assert_eq!(
                    encode(&key_down(key, modifiers), modes),
                    Some(expected.to_vec()),
                    "{key:?}, {modes:?}, {modifiers:?}"
                );
            }
        }
        for (modifiers, expected) in [
            (
                TerminalModifiers {
                    alt: true,
                    ..TerminalModifiers::default()
                },
                b"\x1b[1;3H".as_slice(),
            ),
            (
                TerminalModifiers {
                    ctrl: true,
                    alt: true,
                    ..TerminalModifiers::default()
                },
                b"\x1b[1;7H",
            ),
            (
                TerminalModifiers {
                    meta: true,
                    ..TerminalModifiers::default()
                },
                b"\x1b[1;9H",
            ),
        ] {
            assert_eq!(
                encode(&key_down(TerminalKey::Home, modifiers), modes),
                Some(expected.to_vec())
            );
        }
    }
}

#[test]
fn should_encode_sgr_button_press_and_release_but_not_motion_in_button_mode() {
    // Arrange
    let modes = InputModes {
        mouse_tracking: crate::model::MouseTrackingMode::Button,
        mouse_sgr: true,
        ..InputModes::default()
    };
    let press = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (2.0, 3.0),
        TerminalPointerPhase::Down,
        TerminalPointerButton::Left,
        4,
    ));
    let move_event = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (2.0, 3.0),
        TerminalPointerPhase::Move,
        TerminalPointerButton::Left,
        4,
    ));
    let release = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (2.0, 3.0),
        TerminalPointerPhase::Up,
        TerminalPointerButton::Left,
        4,
    ));

    // Act
    let encoded_press = encode(&press, modes);
    let encoded_move = encode(&move_event, modes);
    let encoded_release = encode(&release, modes);

    // Assert
    assert_eq!(encoded_press, Some(b"\x1b[<0;3;4M".to_vec()));
    assert_eq!(encoded_move, None);
    assert_eq!(encoded_release, Some(b"\x1b[<0;3;4m".to_vec()));
}

#[test]
fn should_encode_wheel_modifiers_after_wheel_button_selection() {
    let modes = InputModes {
        mouse_tracking: crate::model::MouseTrackingMode::AnyMotion,
        mouse_sgr: true,
        ..InputModes::default()
    };
    let wheel = TerminalEvent::Pointer(
        TerminalPointerEvent::new(
            (0.0, 0.0),
            TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
            TerminalPointerButton::Left,
            1,
        )
        .with_modifiers(TerminalModifiers {
            shift: true,
            ..TerminalModifiers::default()
        }),
    );

    assert_eq!(encode(&wheel, modes), Some(b"\x1b[<68;1;1M".to_vec()));
}

#[test]
fn should_encode_sgr_motion_and_wheel_buttons_with_valid_coordinates() {
    // Arrange
    let modes = InputModes {
        mouse_tracking: crate::model::MouseTrackingMode::AnyMotion,
        mouse_sgr: true,
        ..InputModes::default()
    };
    let motion = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (500.0, -2.0),
        TerminalPointerPhase::Move,
        TerminalPointerButton::Right,
        9,
    ));
    let wheel = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (0.0, 0.0),
        TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
        TerminalPointerButton::Left,
        9,
    ));

    // Act
    let encoded_motion = encode(&motion, modes);
    let encoded_wheel = encode(&wheel, modes);

    // Assert
    assert_eq!(encoded_motion, Some(b"\x1b[<34;501;1M".to_vec()));
    assert_eq!(encoded_wheel, Some(b"\x1b[<64;1;1M".to_vec()));
}

#[test]
fn should_encode_complete_sgr_pointer_transition_matrix() {
    let modes = InputModes {
        mouse_tracking: MouseTrackingMode::AnyMotion,
        mouse_sgr: true,
        ..InputModes::default()
    };
    let pointer = |phase, button| {
        TerminalEvent::Pointer(TerminalPointerEvent::new((1.0, 2.0), phase, button, 1))
    };

    for (button, code) in [
        (TerminalPointerButton::Left, 0),
        (TerminalPointerButton::Middle, 1),
        (TerminalPointerButton::Right, 2),
    ] {
        assert_eq!(
            encode(&pointer(TerminalPointerPhase::Down, button), modes),
            Some(format!("\x1b[<{code};2;3M").into_bytes())
        );
        assert_eq!(
            encode(&pointer(TerminalPointerPhase::Up, button), modes),
            Some(format!("\x1b[<{code};2;3m").into_bytes())
        );
    }

    assert_eq!(
        encode(
            &pointer(TerminalPointerPhase::Move, TerminalPointerButton::None),
            modes
        ),
        Some(b"\x1b[<35;2;3M".to_vec())
    );
    assert_eq!(
        encode(
            &pointer(
                TerminalPointerPhase::WheelLine { dx: 0.0, dy: -1.0 },
                TerminalPointerButton::Left,
            ),
            modes
        ),
        Some(b"\x1b[<65;2;3M".to_vec())
    );
}

#[test]
fn should_apply_all_mouse_modifiers_and_suppress_unsupported_pointer_reports() {
    let sgr_modes = InputModes {
        mouse_tracking: MouseTrackingMode::ButtonMotion,
        mouse_sgr: true,
        ..InputModes::default()
    };
    let modified = TerminalEvent::Pointer(
        TerminalPointerEvent::new(
            (0.0, 0.0),
            TerminalPointerPhase::Move,
            TerminalPointerButton::Left,
            1,
        )
        .with_modifiers(TerminalModifiers {
            shift: true,
            ctrl: true,
            alt: false,
            meta: true,
            ..TerminalModifiers::default()
        }),
    );
    assert_eq!(
        encode(&modified, sgr_modes),
        Some(b"\x1b[<60;1;1M".to_vec())
    );

    for modifiers in [
        TerminalModifiers {
            alt: true,
            ..TerminalModifiers::default()
        },
        TerminalModifiers {
            meta: true,
            ..TerminalModifiers::default()
        },
    ] {
        let press = TerminalEvent::Pointer(
            TerminalPointerEvent::new(
                (0.0, 0.0),
                TerminalPointerPhase::Down,
                TerminalPointerButton::Left,
                1,
            )
            .with_modifiers(modifiers),
        );
        assert_eq!(encode(&press, sgr_modes), Some(b"\x1b[<8;1;1M".to_vec()));
    }

    for event in [
        TerminalEvent::Pointer(TerminalPointerEvent::new(
            (0.0, 0.0),
            TerminalPointerPhase::Move,
            TerminalPointerButton::None,
            1,
        )),
        TerminalEvent::Pointer(TerminalPointerEvent::new(
            (0.0, 0.0),
            TerminalPointerPhase::Cancel,
            TerminalPointerButton::Left,
            1,
        )),
    ] {
        assert_eq!(encode(&event, sgr_modes), None);
    }

    let no_sgr = InputModes {
        mouse_sgr: false,
        ..sgr_modes
    };
    let press = TerminalEvent::Pointer(TerminalPointerEvent::new(
        (0.0, 0.0),
        TerminalPointerPhase::Down,
        TerminalPointerButton::Left,
        1,
    ));
    assert_eq!(encode(&press, no_sgr), Some(b"\x1b[M\x20\x21\x21".to_vec()));
}

#[test]
fn legacy_encoding_ignores_keyup_standalone_modifiers_and_rich_metadata_when_flags_zero() {
    use crate::types::{TerminalKeyLocation, TerminalKeyMetadata};

    let modes = InputModes::default();
    assert_eq!(modes.kitty_keyboard_flags, 0);

    // KeyUp and standalone modifier/lock keys produce no legacy bytes.
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::Character('a'),
                TerminalModifiers::default(),
            )),
            modes,
        ),
        None
    );

    for mod_key in [
        TerminalKey::CapsLock,
        TerminalKey::NumLock,
        TerminalKey::ScrollLock,
        TerminalKey::PrintScreen,
        TerminalKey::Pause,
        TerminalKey::Menu,
        TerminalKey::ShiftLeft,
        TerminalKey::ShiftRight,
        TerminalKey::ControlLeft,
        TerminalKey::ControlRight,
        TerminalKey::AltLeft,
        TerminalKey::AltRight,
        TerminalKey::SuperLeft,
        TerminalKey::SuperRight,
    ] {
        assert_eq!(
            encode(&key_down(mod_key, TerminalModifiers::default()), modes),
            None
        );
    }

    // Rich metadata and caps_lock/num_lock do not perturb legacy xterm output.
    let rich = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('a'),
        modifiers: TerminalModifiers {
            ctrl: true,
            caps_lock: true,
            num_lock: true,
            ..TerminalModifiers::default()
        },
        metadata: TerminalKeyMetadata {
            repeat: true,
            location: TerminalKeyLocation::Standard,
            unshifted_key: Some('a'),
            shifted_key: Some('A'),
            base_layout_key: Some('a'),
            text: Some("a".to_owned()),
        },
    });
    assert_eq!(encode(&rich, modes), Some(vec![0x01]));
}

#[test]
fn kitty_flag_1_disambiguates_escape_modifiers_functional_and_keypad_keys() {
    let modes = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_DISAMBIGUATE,
        ..InputModes::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };
    let ctrl_shift = TerminalModifiers {
        ctrl: true,
        shift: true,
        ..TerminalModifiers::default()
    };
    let alt = TerminalModifiers {
        alt: true,
        ..TerminalModifiers::default()
    };
    let meta = TerminalModifiers {
        meta: true,
        ..TerminalModifiers::default()
    };

    let cases: &[(TerminalKey, TerminalModifiers, &[u8])] = &[
        (
            TerminalKey::Escape,
            TerminalModifiers::default(),
            b"\x1b[27u",
        ),
        (TerminalKey::Escape, shift, b"\x1b[27;2u"),
        (TerminalKey::Enter, TerminalModifiers::default(), b"\r"),
        (TerminalKey::Enter, shift, b"\x1b[13;2u"),
        (TerminalKey::Enter, ctrl, b"\x1b[13;5u"),
        (TerminalKey::Tab, TerminalModifiers::default(), b"\t"),
        (TerminalKey::Tab, shift, b"\x1b[9;2u"),
        (TerminalKey::Tab, ctrl, b"\x1b[9;5u"),
        (
            TerminalKey::Backspace,
            TerminalModifiers::default(),
            b"\x7f",
        ),
        (TerminalKey::Backspace, ctrl, b"\x1b[127;5u"),
        (TerminalKey::Space, TerminalModifiers::default(), b" "),
        (TerminalKey::Space, shift, b" "),
        (TerminalKey::Space, ctrl, b"\x1b[32;5u"),
        (
            TerminalKey::Character('a'),
            TerminalModifiers::default(),
            b"a",
        ),
        (TerminalKey::Character('A'), shift, b"A"),
        (TerminalKey::Character('a'), ctrl, b"\x1b[97;5u"),
        (TerminalKey::Character('A'), ctrl_shift, b"\x1b[97;6u"),
        (TerminalKey::Character('x'), alt, b"\x1b[120;3u"),
        (TerminalKey::Character('k'), meta, b"\x1b[107;9u"),
        (
            TerminalKey::ArrowUp,
            TerminalModifiers::default(),
            b"\x1b[A",
        ),
        (TerminalKey::ArrowUp, ctrl, b"\x1b[1;5A"),
        (TerminalKey::Home, TerminalModifiers::default(), b"\x1b[H"),
        (TerminalKey::End, shift, b"\x1b[1;2F"),
        (TerminalKey::F1, TerminalModifiers::default(), b"\x1b[P"),
        (TerminalKey::F1, shift, b"\x1b[1;2P"),
        (TerminalKey::F3, TerminalModifiers::default(), b"\x1b[13~"),
        (TerminalKey::F3, ctrl, b"\x1b[13;5~"),
        (TerminalKey::F5, TerminalModifiers::default(), b"\x1b[15~"),
        (TerminalKey::F12, alt, b"\x1b[24;3~"),
        (TerminalKey::Insert, ctrl, b"\x1b[2;5~"),
        (TerminalKey::Delete, shift, b"\x1b[3;2~"),
        (
            TerminalKey::PageUp,
            TerminalModifiers::default(),
            b"\x1b[5~",
        ),
        (TerminalKey::PageDown, ctrl, b"\x1b[6;5~"),
        (
            TerminalKey::NumpadEnter,
            TerminalModifiers::default(),
            b"\x1b[57414u",
        ),
        (TerminalKey::NumpadEnter, shift, b"\x1b[57414;2u"),
        (
            TerminalKey::NumpadCharacter('0'),
            TerminalModifiers::default(),
            b"\x1b[57399u",
        ),
        (
            TerminalKey::NumpadCharacter('9'),
            TerminalModifiers::default(),
            b"\x1b[57408u",
        ),
        (
            TerminalKey::NumpadCharacter('.'),
            TerminalModifiers::default(),
            b"\x1b[57409u",
        ),
        (
            TerminalKey::NumpadCharacter('/'),
            TerminalModifiers::default(),
            b"\x1b[57410u",
        ),
        (
            TerminalKey::NumpadCharacter('*'),
            TerminalModifiers::default(),
            b"\x1b[57411u",
        ),
        (
            TerminalKey::NumpadCharacter('-'),
            TerminalModifiers::default(),
            b"\x1b[57412u",
        ),
        (
            TerminalKey::NumpadCharacter('+'),
            TerminalModifiers::default(),
            b"\x1b[57413u",
        ),
        (
            TerminalKey::NumpadCharacter('='),
            TerminalModifiers::default(),
            b"\x1b[57415u",
        ),
        (
            TerminalKey::NumpadCharacter(','),
            TerminalModifiers::default(),
            b"\x1b[57416u",
        ),
    ];

    for &(key, modifiers, expected) in cases {
        assert_eq!(
            encode(&key_down(key, modifiers), modes).as_deref(),
            Some(expected),
            "key={key:?}, modifiers={modifiers:?}",
        );
    }

    // Ctrl+Shift+! with unshifted_key metadata uses the unshifted codepoint '1' (49).
    let shifted_punct = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('!'),
        modifiers: ctrl_shift,
        metadata: TerminalKeyMetadata {
            unshifted_key: Some('1'),
            shifted_key: Some('!'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(encode(&shifted_punct, modes), Some(b"\x1b[49;6u".to_vec()));

    // Lock-state modifier bits (64 for CapsLock, 128 for NumLock) apply to disambiguated keys.
    let ctrl_caps = TerminalModifiers {
        ctrl: true,
        caps_lock: true,
        ..TerminalModifiers::default()
    };
    assert_eq!(
        encode(&key_down(TerminalKey::Character('a'), ctrl_caps), modes),
        Some(b"\x1b[97;69u".to_vec())
    );
    let numlock_kp_enter = TerminalModifiers {
        num_lock: true,
        ..TerminalModifiers::default()
    };
    assert_eq!(
        encode(&key_down(TerminalKey::NumpadEnter, numlock_kp_enter), modes),
        Some(b"\x1b[57414;129u".to_vec())
    );

    // Flag 1 alone ignores KeyUp and repeat distinctions, and ignores standalone modifiers.
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::Escape,
                TerminalModifiers::default(),
            )),
            modes,
        ),
        None
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: TerminalKey::Escape,
                modifiers: TerminalModifiers::default(),
                metadata: TerminalKeyMetadata {
                    repeat: true,
                    ..TerminalKeyMetadata::default()
                },
            }),
            modes,
        ),
        Some(b"\x1b[27u".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::ShiftLeft, TerminalModifiers::default()),
            modes
        ),
        None
    );
}

#[test]
fn kitty_flag_2_reports_press_repeat_release_transitions() {
    let modes_1_2 = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_DISAMBIGUATE | KITTY_KEYBOARD_FLAG_REPORT_EVENTS,
        ..InputModes::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };

    // Helper for press/repeat/release sequences.
    let run = |key, modifiers, repeat, release| {
        let metadata = TerminalKeyMetadata {
            repeat,
            ..TerminalKeyMetadata::default()
        };
        let ev = if release {
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
                key,
                modifiers,
                metadata,
            })
        } else {
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key,
                modifiers,
                metadata,
            })
        };
        encode(&ev, modes_1_2)
    };

    // Press omits :1, repeat emits :2, release emits :3.
    assert_eq!(
        run(TerminalKey::Character('a'), ctrl, false, false),
        Some(b"\x1b[97;5u".to_vec())
    );
    assert_eq!(
        run(TerminalKey::Character('a'), ctrl, true, false),
        Some(b"\x1b[97;5:2u".to_vec())
    );
    assert_eq!(
        run(TerminalKey::Character('a'), ctrl, false, true),
        Some(b"\x1b[97;5:3u".to_vec())
    );

    assert_eq!(
        run(
            TerminalKey::Escape,
            TerminalModifiers::default(),
            false,
            false
        ),
        Some(b"\x1b[27u".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::Escape,
            TerminalModifiers::default(),
            true,
            false
        ),
        Some(b"\x1b[27;1:2u".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::Escape,
            TerminalModifiers::default(),
            false,
            true
        ),
        Some(b"\x1b[27;1:3u".to_vec())
    );

    assert_eq!(
        run(
            TerminalKey::ArrowUp,
            TerminalModifiers::default(),
            false,
            false
        ),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::ArrowUp,
            TerminalModifiers::default(),
            true,
            false
        ),
        Some(b"\x1b[1;1:2A".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::ArrowUp,
            TerminalModifiers::default(),
            false,
            true
        ),
        Some(b"\x1b[1;1:3A".to_vec())
    );

    assert_eq!(
        run(TerminalKey::F3, shift, false, false),
        Some(b"\x1b[13;2~".to_vec())
    );
    assert_eq!(
        run(TerminalKey::F3, shift, true, false),
        Some(b"\x1b[13;2:2~".to_vec())
    );
    assert_eq!(
        run(TerminalKey::F3, shift, false, true),
        Some(b"\x1b[13;2:3~".to_vec())
    );

    assert_eq!(
        run(
            TerminalKey::NumpadEnter,
            TerminalModifiers::default(),
            true,
            false
        ),
        Some(b"\x1b[57414;1:2u".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::NumpadEnter,
            TerminalModifiers::default(),
            false,
            true
        ),
        Some(b"\x1b[57414;1:3u".to_vec())
    );

    // Plain unmodified text keys still suppress release without Flag 8.
    assert_eq!(
        run(
            TerminalKey::Character('a'),
            TerminalModifiers::default(),
            false,
            false
        ),
        Some(b"a".to_vec())
    );
    assert_eq!(
        run(
            TerminalKey::Character('a'),
            TerminalModifiers::default(),
            false,
            true
        ),
        None
    );
    assert_eq!(
        run(
            TerminalKey::ControlLeft,
            TerminalModifiers::default(),
            false,
            false
        ),
        None
    );

    // Flag 2 alone (without Flag 1) reports event types on CSI keys while leaving legacy Ctrl+a as 0x01.
    let modes_2_only = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_REPORT_EVENTS,
        ..InputModes::default()
    };
    assert_eq!(
        encode(&key_down(TerminalKey::Character('a'), ctrl), modes_2_only),
        Some(vec![0x01])
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: TerminalKey::ArrowUp,
                modifiers: TerminalModifiers::default(),
                metadata: TerminalKeyMetadata {
                    repeat: true,
                    ..TerminalKeyMetadata::default()
                },
            }),
            modes_2_only,
        ),
        Some(b"\x1b[1;1:2A".to_vec())
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::ArrowUp,
                TerminalModifiers::default(),
            )),
            modes_2_only,
        ),
        Some(b"\x1b[1;1:3A".to_vec())
    );

    // Undefined bits above 31 are strictly masked out.
    let modes_masked = InputModes {
        kitty_keyboard_flags: 0b1110_0000,
        ..InputModes::default()
    };
    assert_eq!(
        encode(
            &key_down(TerminalKey::Character('a'), TerminalModifiers::default()),
            modes_masked
        ),
        Some(b"a".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::ShiftLeft, TerminalModifiers::default()),
            modes_masked
        ),
        None
    );
}

#[test]
fn kitty_flag_4_reports_shifted_and_base_layout_alternate_keys() {
    let modes_4_8 = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES
            | KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS,
        ..InputModes::default()
    };
    let modes_1_4 = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_DISAMBIGUATE
            | KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES,
        ..InputModes::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let ctrl_shift = TerminalModifiers {
        ctrl: true,
        shift: true,
        ..TerminalModifiers::default()
    };

    // Shift+a -> CSI 97:65 ; 2 u
    assert_eq!(
        encode(&key_down(TerminalKey::Character('A'), shift), modes_4_8),
        Some(b"\x1b[97:65;2u".to_vec())
    );

    // Ctrl+Shift+! with base_layout='1' omits base_layout because it equals primary '1' (49).
    let shifted_bang = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('!'),
        modifiers: ctrl_shift,
        metadata: TerminalKeyMetadata {
            unshifted_key: Some('1'),
            shifted_key: Some('!'),
            base_layout_key: Some('1'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&shifted_bang, modes_1_4),
        Some(b"\x1b[49:33;6u".to_vec())
    );

    // Non-US Cyrillic 'с' (1089) on physical KeyC ('c' = 99) -> CSI 1089::99 u (unmodified) & CSI 1089::99;5u (Ctrl).
    let cyrillic_c = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('с'),
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            base_layout_key: Some('c'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&cyrillic_c, modes_4_8),
        Some(b"\x1b[1089::99u".to_vec())
    );

    let ctrl_cyrillic_c = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('с'),
        modifiers: ctrl,
        metadata: TerminalKeyMetadata {
            base_layout_key: Some('c'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&ctrl_cyrillic_c, modes_1_4),
        Some(b"\x1b[1089::99;5u".to_vec())
    );

    // Shifted Cyrillic 'С' (1057) with unshifted 'с' (1089) and base_layout 'c' (99).
    let shift_cyrillic_c = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('С'),
        modifiers: shift,
        metadata: TerminalKeyMetadata {
            unshifted_key: Some('с'),
            shifted_key: Some('С'),
            base_layout_key: Some('c'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&shift_cyrillic_c, modes_4_8),
        Some(b"\x1b[1089:1057:99;2u".to_vec())
    );
}

#[test]
fn kitty_flag_8_reports_plain_keys_and_standalone_modifiers() {
    let modes_8 = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS,
        ..InputModes::default()
    };
    let modes_2_8 = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_REPORT_EVENTS
            | KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS,
        ..InputModes::default()
    };

    let plain_cases: &[(TerminalKey, &[u8])] = &[
        (TerminalKey::Character('a'), b"\x1b[97u"),
        (TerminalKey::Space, b"\x1b[32u"),
        (TerminalKey::Enter, b"\x1b[13u"),
        (TerminalKey::Tab, b"\x1b[9u"),
        (TerminalKey::Backspace, b"\x1b[127u"),
        (TerminalKey::Escape, b"\x1b[27u"),
        (TerminalKey::CapsLock, b"\x1b[57358u"),
        (TerminalKey::ScrollLock, b"\x1b[57359u"),
        (TerminalKey::NumLock, b"\x1b[57360u"),
        (TerminalKey::ShiftLeft, b"\x1b[57441u"),
        (TerminalKey::ControlLeft, b"\x1b[57442u"),
        (TerminalKey::AltLeft, b"\x1b[57443u"),
        (TerminalKey::SuperLeft, b"\x1b[57444u"),
        (TerminalKey::ShiftRight, b"\x1b[57447u"),
        (TerminalKey::ControlRight, b"\x1b[57448u"),
        (TerminalKey::AltRight, b"\x1b[57449u"),
        (TerminalKey::SuperRight, b"\x1b[57450u"),
    ];
    for &(key, expected) in plain_cases {
        assert_eq!(
            encode(&key_down(key, TerminalModifiers::default()), modes_8).as_deref(),
            Some(expected),
            "key={key:?}"
        );
    }

    // With Flag 2 + Flag 8, standalone modifier releases emit :3.
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::ShiftLeft,
                TerminalModifiers::default(),
            )),
            modes_2_8,
        ),
        Some(b"\x1b[57441;1:3u".to_vec())
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::Character('a'),
                TerminalModifiers::default(),
            )),
            modes_2_8,
        ),
        Some(b"\x1b[97;1:3u".to_vec())
    );
}

#[test]
fn kitty_flag_16_and_full_31_report_associated_text_and_omit_on_release() {
    let modes_all = InputModes {
        kitty_keyboard_flags: crate::model::KITTY_KEYBOARD_FLAGS_MASK,
        ..InputModes::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };

    // Single codepoint text on press and repeat.
    let press_a = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('a'),
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            text: Some("a".to_owned()),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(encode(&press_a, modes_all), Some(b"\x1b[97;1;97u".to_vec()));

    let repeat_a = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('a'),
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            repeat: true,
            text: Some("a".to_owned()),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&repeat_a, modes_all),
        Some(b"\x1b[97;1:2;97u".to_vec())
    );

    // Release omits associated text.
    let release_a = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
        key: TerminalKey::Character('a'),
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            text: Some("a".to_owned()),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&release_a, modes_all),
        Some(b"\x1b[97;1:3u".to_vec())
    );

    // Combined alternates + modifiers + associated text: Shift+a -> CSI 97:65;2;65 u.
    let shift_a = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('A'),
        modifiers: shift,
        metadata: TerminalKeyMetadata {
            unshifted_key: Some('a'),
            shifted_key: Some('A'),
            base_layout_key: Some('a'),
            text: Some("A".to_owned()),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&shift_a, modes_all),
        Some(b"\x1b[97:65;2;65u".to_vec())
    );

    // Multi-codepoint associated text ("e\u{0301}" -> 101:769).
    let multi_cp = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character('e'),
        modifiers: TerminalModifiers::default(),
        metadata: TerminalKeyMetadata {
            text: Some("e\u{0301}".to_owned()),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&multi_cp, modes_all),
        Some(b"\x1b[101;1;101:769u".to_vec())
    );

    // Numpad character emits keypad codepoint with associated ASCII text.
    assert_eq!(
        encode(
            &key_down(
                TerminalKey::NumpadCharacter('5'),
                TerminalModifiers::default()
            ),
            modes_all,
        ),
        Some(b"\x1b[57404;1;53u".to_vec())
    );

    // Non-text keys (Escape, Enter, Ctrl+a, ShiftLeft) omit associated text under 31.
    assert_eq!(
        encode(
            &key_down(TerminalKey::Escape, TerminalModifiers::default()),
            modes_all
        ),
        Some(b"\x1b[27u".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::Enter, TerminalModifiers::default()),
            modes_all
        ),
        Some(b"\x1b[13u".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Character('a'), ctrl), modes_all),
        Some(b"\x1b[97;5u".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::ShiftLeft, TerminalModifiers::default()),
            modes_all
        ),
        Some(b"\x1b[57441u".to_vec())
    );
}

#[test]
fn legacy_enter_ignores_modifiers() {
    let modes = InputModes::default();
    for mods in [
        TerminalModifiers::default(),
        TerminalModifiers {
            ctrl: true,
            ..TerminalModifiers::default()
        },
        TerminalModifiers {
            shift: true,
            ..TerminalModifiers::default()
        },
        TerminalModifiers {
            alt: true,
            ..TerminalModifiers::default()
        },
        TerminalModifiers {
            ctrl: true,
            shift: true,
            ..TerminalModifiers::default()
        },
    ] {
        assert_eq!(
            encode(&key_down(TerminalKey::Enter, mods), modes),
            Some(b"\r".to_vec())
        );
    }
}

#[test]
fn win32_input_mode_encodes_modified_enter_ctrl_keys_unicode_and_key_up() {
    let modes = InputModes {
        win32_input_mode: true,
        ..InputModes::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };
    let ctrl_shift = TerminalModifiers {
        ctrl: true,
        shift: true,
        ..TerminalModifiers::default()
    };
    let alt = TerminalModifiers {
        alt: true,
        ..TerminalModifiers::default()
    };

    assert_eq!(
        encode(
            &key_down(TerminalKey::Enter, TerminalModifiers::default()),
            modes
        ),
        Some(b"\x1b[13;28;13;1;0;1_".to_vec())
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                TerminalKey::Enter,
                TerminalModifiers::default()
            )),
            modes
        ),
        Some(b"\x1b[13;28;13;0;0;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Enter, ctrl), modes),
        Some(b"\x1b[13;28;10;1;8;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Enter, shift), modes),
        Some(b"\x1b[13;28;13;1;16;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Enter, ctrl_shift), modes),
        Some(b"\x1b[13;28;10;1;24;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Enter, alt), modes),
        Some(b"\x1b[13;28;13;1;2;1_".to_vec())
    );

    // NumpadEnter sets ENHANCED_KEY (0x0100 = 256).
    assert_eq!(
        encode(&key_down(TerminalKey::NumpadEnter, ctrl), modes),
        Some(b"\x1b[13;28;10;1;264;1_".to_vec())
    );

    // Ctrl+C uses VK 'C' (67) and control byte 3.
    assert_eq!(
        encode(&key_down(TerminalKey::Character('c'), ctrl), modes),
        Some(b"\x1b[67;0;3;1;8;1_".to_vec())
    );

    // Tab, Backspace, Escape, Space control cases.
    assert_eq!(
        encode(&key_down(TerminalKey::Tab, ctrl), modes),
        Some(b"\x1b[9;15;0;1;8;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Backspace, ctrl), modes),
        Some(b"\x1b[8;14;127;1;8;1_".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::Escape, TerminalModifiers::default()),
            modes
        ),
        Some(b"\x1b[27;1;27;1;0;1_".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::Space, TerminalModifiers::default()),
            modes
        ),
        Some(b"\x1b[32;57;32;1;0;1_".to_vec())
    );

    // Lock states (NumLock 0x20, CapsLock 0x80) combine into control state.
    assert_eq!(
        encode(
            &key_down(
                TerminalKey::Character('a'),
                TerminalModifiers {
                    caps_lock: true,
                    num_lock: true,
                    ..TerminalModifiers::default()
                }
            ),
            modes
        ),
        Some(b"\x1b[65;0;97;1;160;1_".to_vec())
    );

    // Shifted punctuation uses metadata.unshifted_key for OEM VK.
    let bang = TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
        key: TerminalKey::Character(':'),
        modifiers: shift,
        metadata: TerminalKeyMetadata {
            unshifted_key: Some(';'),
            ..TerminalKeyMetadata::default()
        },
    });
    assert_eq!(
        encode(&bang, modes),
        Some(b"\x1b[186;0;58;1;16;1_".to_vec())
    );

    // BMP and supplementary Unicode characters.
    assert_eq!(
        encode(
            &key_down(TerminalKey::Character('中'), TerminalModifiers::default()),
            modes
        ),
        Some(b"\x1b[0;0;20013;1;0;1_".to_vec())
    );
    assert_eq!(
        encode(
            &key_down(TerminalKey::Character('😀'), TerminalModifiers::default()),
            modes
        ),
        Some(b"\x1b[0;0;55357;1;0;1_\x1b[0;0;56832;1;0;1_".to_vec())
    );

    // Standalone modifiers emit VK/SC/ENHANCED with uc=0.
    assert_eq!(
        encode(&key_down(TerminalKey::ControlLeft, ctrl), modes),
        Some(b"\x1b[17;29;0;1;8;1_".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::ControlRight, ctrl), modes),
        Some(b"\x1b[17;29;0;1;264;1_".to_vec())
    );
    assert_eq!(
        encode(
            &TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime("中文".to_owned())),
            modes
        ),
        Some("中文".as_bytes().to_vec())
    );
}

#[test]
fn modify_other_keys_encodes_levels_one_and_two() {
    let level1 = InputModes {
        modify_other_keys: 1,
        ..InputModes::default()
    };
    let level2 = InputModes {
        modify_other_keys: 2,
        ..InputModes::default()
    };
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let shift = TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    };
    let alt = TerminalModifiers {
        alt: true,
        ..TerminalModifiers::default()
    };
    let ctrl_shift = TerminalModifiers {
        ctrl: true,
        shift: true,
        ..TerminalModifiers::default()
    };

    for modes in [level1, level2] {
        assert_eq!(
            encode(
                &key_down(TerminalKey::Enter, TerminalModifiers::default()),
                modes
            ),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Enter, ctrl), modes),
            Some(b"\x1b[27;5;13~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::NumpadEnter, ctrl), modes),
            Some(b"\x1b[27;5;13~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Enter, shift), modes),
            Some(b"\x1b[27;2;13~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Enter, alt), modes),
            Some(b"\x1b[27;3;13~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Enter, ctrl_shift), modes),
            Some(b"\x1b[27;6;13~".to_vec())
        );
        assert_eq!(
            encode(
                &TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(TerminalKey::Enter, ctrl)),
                modes
            ),
            None
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Tab, ctrl), modes),
            Some(b"\x1b[27;5;9~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Escape, ctrl), modes),
            Some(b"\x1b[27;5;27~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Backspace, ctrl), modes),
            Some(b"\x1b[27;5;127~".to_vec())
        );
        assert_eq!(
            encode(&key_down(TerminalKey::Space, shift), modes),
            Some(b"\x1b[27;2;32~".to_vec())
        );
    }

    // Level 1 preserves Shift+Tab as \x1b[Z and Ctrl+a as 0x01.
    assert_eq!(
        encode(&key_down(TerminalKey::Tab, shift), level1),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Character('a'), ctrl), level1),
        Some(vec![0x01])
    );

    // Level 2 encodes Shift+Tab and Ctrl+a as CSI 27;...~, while plain shifted text stays literal.
    assert_eq!(
        encode(&key_down(TerminalKey::Tab, shift), level2),
        Some(b"\x1b[27;2;9~".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Character('a'), ctrl), level2),
        Some(b"\x1b[27;5;97~".to_vec())
    );
    assert_eq!(
        encode(&key_down(TerminalKey::Character('A'), shift), level2),
        Some(b"A".to_vec())
    );
}

#[test]
fn keyboard_encoding_precedence_is_kitty_then_modify_other_keys_then_win32_then_legacy() {
    let ctrl = TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    };
    let event = key_down(TerminalKey::Enter, ctrl);

    let all = InputModes {
        kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_DISAMBIGUATE,
        modify_other_keys: 2,
        win32_input_mode: true,
        ..InputModes::default()
    };
    assert_eq!(encode(&event, all), Some(b"\x1b[13;5u".to_vec()));

    let mok_and_win32 = InputModes {
        modify_other_keys: 2,
        win32_input_mode: true,
        ..InputModes::default()
    };
    assert_eq!(
        encode(&event, mok_and_win32),
        Some(b"\x1b[27;5;13~".to_vec())
    );

    let win32_only = InputModes {
        win32_input_mode: true,
        ..InputModes::default()
    };
    assert_eq!(
        encode(&event, win32_only),
        Some(b"\x1b[13;28;10;1;8;1_".to_vec())
    );

    assert_eq!(encode(&event, InputModes::default()), Some(b"\r".to_vec()));
}
