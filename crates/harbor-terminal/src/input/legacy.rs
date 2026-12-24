//! Legacy VT keyboard and `modifyOtherKeys` encoding.

use super::{ctrl_key_to_byte, modifier_code, non_lock_modifier_bits};
use crate::input::InputModes;
use crate::types::{TerminalKey, TerminalModifiers};

pub(super) fn encode_modify_other_keys(
    key: TerminalKey,
    modifiers: TerminalModifiers,
    modes: InputModes,
) -> Option<Vec<u8>> {
    let mod_bits = non_lock_modifier_bits(modifiers);
    if mod_bits == 0 {
        return encode_key(key, modifiers, modes);
    }
    let level = modes.modify_other_keys;
    let has_non_shift_mod = modifiers.ctrl || modifiers.alt || modifiers.meta;
    let keycode = match key {
        TerminalKey::Enter | TerminalKey::NumpadEnter => Some(13),
        TerminalKey::Escape => Some(27),
        TerminalKey::Tab if level >= 2 || has_non_shift_mod => Some(9),
        TerminalKey::Backspace
            if level >= 2 || modifiers.ctrl || modifiers.shift || modifiers.meta =>
        {
            Some(127)
        }
        TerminalKey::Space if level >= 2 || modifiers.shift || modifiers.alt || modifiers.meta => {
            Some(32)
        }
        TerminalKey::Character(ch) | TerminalKey::NumpadCharacter(ch)
            if level >= 2 && has_non_shift_mod =>
        {
            Some(u32::from(ch))
        }
        _ => None,
    };

    match keycode {
        Some(code) => Some(format!("\x1b[27;{};{code}~", 1 + mod_bits).into_bytes()),
        None => encode_key(key, modifiers, modes),
    }
}

pub(super) fn encode_key(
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

pub(super) fn keypad_sequence(key: TerminalKey) -> Option<&'static [u8]> {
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

pub(super) fn cursor_key(suffix: u8, application_cursor: bool, modifier_code: u8) -> Vec<u8> {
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

pub(super) fn csi_tilde(parameter: &str, modifier_code: u8) -> Vec<u8> {
    if modifier_code > 1 {
        format!("\x1b[{parameter};{modifier_code}~").into_bytes()
    } else {
        format!("\x1b[{parameter}~").into_bytes()
    }
}
