//! Terminal keyboard, focus, and mouse event encoding for the direct PTY input path.

use crate::InputModes;
use crate::model::{MouseEncoding, MouseTrackingMode};
use crate::types::{
    TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
    TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

pub(super) const fn encode_focus(event: TerminalFocusEvent) -> &'static [u8] {
    match event {
        TerminalFocusEvent::Gained => b"\x1b[I",
        TerminalFocusEvent::Lost => b"\x1b[O",
    }
}

pub(super) fn encode(event: &TerminalEvent, modes: InputModes) -> Option<Vec<u8>> {
    match event {
        TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown { key, modifiers, .. }) => {
            encode_key(*key, *modifiers, modes)
        }
        TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(text)) if !text.is_empty() => {
            Some(text.as_bytes().to_vec())
        }
        TerminalEvent::Pointer(pointer) => encode_pointer(pointer, modes),
        _ => None,
    }
}

fn encode_pointer(pointer: &TerminalPointerEvent, modes: InputModes) -> Option<Vec<u8>> {
    if matches!(pointer.phase, TerminalPointerPhase::Cancel) {
        return None;
    }
    let tracking = modes.mouse_tracking;
    let is_motion = matches!(pointer.phase, TerminalPointerPhase::Move);
    let should_report = match tracking {
        MouseTrackingMode::Disabled => false,
        MouseTrackingMode::Button => !is_motion,
        MouseTrackingMode::ButtonMotion => {
            !is_motion || pointer.button != TerminalPointerButton::None
        }
        MouseTrackingMode::AnyMotion => true,
    };
    if !should_report {
        return None;
    }

    let encoding = modes.mouse_encoding();
    let col = report_coordinate(pointer.position.0)?;
    let row = report_coordinate(pointer.position.1)?;
    // Reject whole reports instead of wrapping or clamping encoding overflows.
    match encoding {
        MouseEncoding::Legacy if col > 223 || row > 223 => return None,
        MouseEncoding::Utf8 if col > 2015 || row > 2015 => return None,
        _ => {}
    }
    let sgr = matches!(encoding, MouseEncoding::Sgr | MouseEncoding::SgrPixel);
    let modifiers = mouse_modifier_code(pointer.modifiers);
    let mut bytes = Vec::new();
    if let TerminalPointerPhase::WheelLine { dx, dy }
    | TerminalPointerPhase::WheelPixel { dx, dy } = pointer.phase
    {
        // Preserve vertical multiplicity; dual-axis SGR order is vertical, horizontal.
        if dy.is_finite() && dy != 0.0 {
            append_mouse_report(
                &mut bytes,
                encoding,
                (if dy > 0.0 { 64 } else { 65 }) | modifiers,
                col,
                row,
                false,
            );
        }
        // winit positive dx moves content right (reveals the left).
        if sgr && dx.is_finite() && dx != 0.0 {
            append_mouse_report(
                &mut bytes,
                encoding,
                (if dx > 0.0 { 66 } else { 67 }) | modifiers,
                col,
                row,
                false,
            );
        }
    } else {
        let release = matches!(pointer.phase, TerminalPointerPhase::Up);
        let button = if release && !sgr {
            3
        } else {
            match pointer.button {
                TerminalPointerButton::None => 3,
                TerminalPointerButton::Left => 0,
                TerminalPointerButton::Middle => 1,
                TerminalPointerButton::Right => 2,
            }
        };
        let button = button | modifiers | if is_motion { 32 } else { 0 };
        append_mouse_report(&mut bytes, encoding, button, col, row, release);
    }
    (!bytes.is_empty()).then_some(bytes)
}

/// Positions are zero-based cells or physical pixels. Negative finite samples
/// clamp to the content origin; non-finite or unrepresentable samples are dropped.
fn report_coordinate(position: f32) -> Option<u32> {
    if !position.is_finite() {
        return None;
    }
    let coordinate = f64::from(position).max(0.0).floor() + 1.0;
    (coordinate <= f64::from(u32::MAX)).then_some(coordinate as u32)
}

fn append_mouse_report(
    bytes: &mut Vec<u8>,
    encoding: MouseEncoding,
    button: u8,
    col: u32,
    row: u32,
    release: bool,
) {
    match encoding {
        MouseEncoding::Legacy => {
            bytes.extend_from_slice(&[
                0x1b,
                b'[',
                b'M',
                button + 32,
                (col + 32) as u8,
                (row + 32) as u8,
            ]);
        }
        MouseEncoding::Utf8 => {
            bytes.extend_from_slice(b"\x1b[M");
            for value in [u32::from(button) + 32, col + 32, row + 32] {
                let mut utf8 = [0; 4];
                // Range checks above guarantee scalar values <= 2047.
                bytes.extend_from_slice(
                    char::from_u32(value)
                        .expect("mouse scalar")
                        .encode_utf8(&mut utf8)
                        .as_bytes(),
                );
            }
        }
        MouseEncoding::Urxvt => {
            use std::io::Write as _;
            let _ = write!(bytes, "\x1b[{};{};{}M", button + 32, col, row);
        }
        MouseEncoding::Sgr | MouseEncoding::SgrPixel => {
            use std::io::Write as _;
            let suffix = if release { 'm' } else { 'M' };
            let _ = write!(bytes, "\x1b[<{};{};{}{}", button, col, row, suffix);
        }
    }
}

fn encode_key(
    key: TerminalKey,
    modifiers: TerminalModifiers,
    modes: InputModes,
) -> Option<Vec<u8>> {
    let modifier_code = modifier_code(modifiers);
    let (key, is_numpad) = match key {
        TerminalKey::NumpadCharacter(character) => (TerminalKey::Character(character), true),
        TerminalKey::NumpadEnter => (TerminalKey::Enter, true),
        key => (key, false),
    };

    if modes.application_keypad
        && is_numpad
        && modifier_code == 1
        && let Some(sequence) = keypad_sequence(key)
    {
        return Some(sequence.to_vec());
    }

    if modifiers.ctrl
        && let TerminalKey::Character(character) = key
        && let Some(control) = ctrl_key_to_byte(character)
    {
        return Some(if modifiers.alt {
            vec![0x1b, control]
        } else {
            vec![control]
        });
    }

    Some(match key {
        TerminalKey::Tab => {
            if modifiers.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        TerminalKey::Enter => b"\r".to_vec(),
        TerminalKey::Space => b" ".to_vec(),
        TerminalKey::Escape => b"\x1b".to_vec(),
        TerminalKey::Backspace => b"\x7f".to_vec(),
        TerminalKey::Insert => csi_tilde("2", modifier_code),
        TerminalKey::Delete => csi_tilde("3", modifier_code),
        TerminalKey::F1 => cursor_key(b'P', true, modifier_code),
        TerminalKey::F2 => cursor_key(b'Q', true, modifier_code),
        TerminalKey::F3 => cursor_key(b'R', true, modifier_code),
        TerminalKey::F4 => cursor_key(b'S', true, modifier_code),
        TerminalKey::F5 => csi_tilde("15", modifier_code),
        TerminalKey::F6 => csi_tilde("17", modifier_code),
        TerminalKey::F7 => csi_tilde("18", modifier_code),
        TerminalKey::F8 => csi_tilde("19", modifier_code),
        TerminalKey::F9 => csi_tilde("20", modifier_code),
        TerminalKey::F10 => csi_tilde("21", modifier_code),
        TerminalKey::F11 => csi_tilde("23", modifier_code),
        TerminalKey::F12 => csi_tilde("24", modifier_code),
        TerminalKey::PageUp => csi_tilde("5", modifier_code),
        TerminalKey::PageDown => csi_tilde("6", modifier_code),
        TerminalKey::ArrowUp => cursor_key(b'A', modes.application_cursor, modifier_code),
        TerminalKey::ArrowDown => cursor_key(b'B', modes.application_cursor, modifier_code),
        TerminalKey::ArrowRight => cursor_key(b'C', modes.application_cursor, modifier_code),
        TerminalKey::ArrowLeft => cursor_key(b'D', modes.application_cursor, modifier_code),
        TerminalKey::Home => cursor_key(b'H', modes.application_cursor, modifier_code),
        TerminalKey::End => cursor_key(b'F', modes.application_cursor, modifier_code),
        TerminalKey::Character('\0') => return None,
        TerminalKey::Character(character) => {
            let mut bytes = Vec::with_capacity(character.len_utf8() + usize::from(modifiers.alt));
            if modifiers.alt {
                bytes.push(0x1b);
            }
            let mut text = [0; 4];
            bytes.extend_from_slice(character.encode_utf8(&mut text).as_bytes());
            bytes
        }
        TerminalKey::NumpadCharacter(_) | TerminalKey::NumpadEnter => {
            unreachable!("numpad keys normalized above")
        }
        TerminalKey::CapsLock
        | TerminalKey::NumLock
        | TerminalKey::ScrollLock
        | TerminalKey::PrintScreen
        | TerminalKey::Pause
        | TerminalKey::Menu
        | TerminalKey::ShiftLeft
        | TerminalKey::ShiftRight
        | TerminalKey::ControlLeft
        | TerminalKey::ControlRight
        | TerminalKey::AltLeft
        | TerminalKey::AltRight
        | TerminalKey::SuperLeft
        | TerminalKey::SuperRight => return None,
    })
}

fn mouse_modifier_code(modifiers: TerminalModifiers) -> u8 {
    (if modifiers.shift { 4 } else { 0 })
        | (if modifiers.alt || modifiers.meta {
            8
        } else {
            0
        })
        | (if modifiers.ctrl { 16 } else { 0 })
}

fn modifier_code(modifiers: TerminalModifiers) -> u8 {
    let mut code = 1;
    if modifiers.shift {
        code += 1;
    }
    if modifiers.alt {
        code += 2;
    }
    if modifiers.ctrl {
        code += 4;
    }
    if modifiers.meta {
        code += 8;
    }
    code
}

fn keypad_sequence(key: TerminalKey) -> Option<&'static [u8]> {
    match key {
        TerminalKey::Character('0') => Some(b"\x1bOp"),
        TerminalKey::Character('1') => Some(b"\x1bOq"),
        TerminalKey::Character('2') => Some(b"\x1bOr"),
        TerminalKey::Character('3') => Some(b"\x1bOs"),
        TerminalKey::Character('4') => Some(b"\x1bOt"),
        TerminalKey::Character('5') => Some(b"\x1bOu"),
        TerminalKey::Character('6') => Some(b"\x1bOv"),
        TerminalKey::Character('7') => Some(b"\x1bOw"),
        TerminalKey::Character('8') => Some(b"\x1bOx"),
        TerminalKey::Character('9') => Some(b"\x1bOy"),
        TerminalKey::Character('.') => Some(b"\x1bOn"),
        TerminalKey::Character('-') => Some(b"\x1bOm"),
        TerminalKey::Character('+') => Some(b"\x1bOk"),
        TerminalKey::Character('/') => Some(b"\x1bOo"),
        TerminalKey::Character('*') => Some(b"\x1bOj"),
        TerminalKey::Character(',') => Some(b"\x1bOl"),
        TerminalKey::Character('=') => Some(b"\x1bOX"),
        TerminalKey::Enter => Some(b"\x1bOM"),
        _ => None,
    }
}

fn cursor_key(suffix: u8, application_cursor: bool, modifier_code: u8) -> Vec<u8> {
    if modifier_code > 1 {
        format!("\x1b[1;{}{}", modifier_code, suffix as char).into_bytes()
    } else {
        vec![
            b'\x1b',
            if application_cursor { b'O' } else { b'[' },
            suffix,
        ]
    }
}

fn csi_tilde(parameter: &str, modifier_code: u8) -> Vec<u8> {
    if modifier_code > 1 {
        format!("\x1b[{parameter};{modifier_code}~").into_bytes()
    } else {
        format!("\x1b[{parameter}~").into_bytes()
    }
}

fn ctrl_key_to_byte(character: char) -> Option<u8> {
    match character {
        'a'..='z' => Some(character as u8 - b'a' + 1),
        'A'..='Z' => Some(character as u8 - b'A' + 1),
        '\0'..='\x1f' => Some(character as u8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
