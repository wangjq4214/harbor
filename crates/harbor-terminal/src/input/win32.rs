//! Windows ConPTY `win32-input-mode` (DECSET `?9001`) keyboard encoding.

use super::ctrl_key_to_byte;
use crate::types::{TerminalKey, TerminalKeyMetadata, TerminalModifiers};

fn win32_oem_vk(ch: char) -> Option<u16> {
    Some(match ch {
        ';' | ':' => 186,
        '=' | '+' => 187,
        ',' | '<' => 188,
        '-' | '_' => 189,
        '.' | '>' => 190,
        '/' | '?' => 191,
        '`' | '~' => 192,
        '[' | '{' => 219,
        '\\' | '|' => 220,
        ']' | '}' => 221,
        '\'' | '"' => 222,
        _ => return None,
    })
}

fn win32_key_spec(key: TerminalKey, metadata: &TerminalKeyMetadata) -> (u16, u16, bool) {
    match key {
        TerminalKey::Enter => (13, 28, false),
        TerminalKey::NumpadEnter => (13, 28, true),
        TerminalKey::Tab => (9, 15, false),
        TerminalKey::Space => (32, 57, false),
        TerminalKey::Escape => (27, 1, false),
        TerminalKey::Backspace => (8, 14, false),
        TerminalKey::Insert => (45, 82, true),
        TerminalKey::Delete => (46, 83, true),
        TerminalKey::Home => (36, 71, true),
        TerminalKey::End => (35, 79, true),
        TerminalKey::PageUp => (33, 73, true),
        TerminalKey::PageDown => (34, 81, true),
        TerminalKey::ArrowLeft => (37, 75, true),
        TerminalKey::ArrowUp => (38, 72, true),
        TerminalKey::ArrowRight => (39, 77, true),
        TerminalKey::ArrowDown => (40, 80, true),
        TerminalKey::F1 => (112, 59, false),
        TerminalKey::F2 => (113, 60, false),
        TerminalKey::F3 => (114, 61, false),
        TerminalKey::F4 => (115, 62, false),
        TerminalKey::F5 => (116, 63, false),
        TerminalKey::F6 => (117, 64, false),
        TerminalKey::F7 => (118, 65, false),
        TerminalKey::F8 => (119, 66, false),
        TerminalKey::F9 => (120, 67, false),
        TerminalKey::F10 => (121, 68, false),
        TerminalKey::F11 => (122, 87, false),
        TerminalKey::F12 => (123, 88, false),
        TerminalKey::ShiftLeft => (16, 42, false),
        TerminalKey::ShiftRight => (16, 54, false),
        TerminalKey::ControlLeft => (17, 29, false),
        TerminalKey::ControlRight => (17, 29, true),
        TerminalKey::AltLeft => (18, 56, false),
        TerminalKey::AltRight => (18, 56, true),
        TerminalKey::SuperLeft => (91, 91, true),
        TerminalKey::SuperRight => (92, 92, true),
        TerminalKey::CapsLock => (20, 58, false),
        TerminalKey::NumLock => (144, 69, true),
        TerminalKey::ScrollLock => (145, 70, false),
        TerminalKey::PrintScreen => (44, 55, true),
        TerminalKey::Pause => (19, 69, false),
        TerminalKey::Menu => (93, 93, true),
        TerminalKey::NumpadCharacter(ch) => {
            let vk = match ch {
                '0'..='9' => 96 + u16::from(ch as u8 - b'0'),
                '*' => 106,
                '+' => 107,
                '-' => 109,
                '.' => 110,
                '/' => 111,
                _ => 0,
            };
            (vk, 0, false)
        }
        TerminalKey::Character(ch) => {
            let base = metadata.unshifted_key.unwrap_or(ch);
            let vk = match base {
                'a'..='z' | 'A'..='Z' => u16::from(base.to_ascii_uppercase() as u8),
                '0'..='9' => u16::from(base as u8),
                other => win32_oem_vk(other)
                    .or_else(|| win32_oem_vk(ch))
                    .unwrap_or(0),
            };
            (vk, 0, false)
        }
    }
}

fn win32_control_key_state(modifiers: TerminalModifiers, enhanced: bool) -> u32 {
    let mut state = 0u32;
    if modifiers.alt {
        state |= 0x0002; // LEFT_ALT_PRESSED
    }
    if modifiers.ctrl {
        state |= 0x0008; // LEFT_CTRL_PRESSED
    }
    if modifiers.shift {
        state |= 0x0010; // SHIFT_PRESSED
    }
    if modifiers.num_lock {
        state |= 0x0020; // NUMLOCK_ON
    }
    if modifiers.caps_lock {
        state |= 0x0080; // CAPSLOCK_ON
    }
    if enhanced {
        state |= 0x0100; // ENHANCED_KEY
    }
    state
}

pub(super) fn encode_win32_input_key(
    key: TerminalKey,
    modifiers: TerminalModifiers,
    metadata: &TerminalKeyMetadata,
    key_down: bool,
) -> Option<Vec<u8>> {
    let kd = u8::from(key_down);
    let (vk, sc, enhanced) = win32_key_spec(key, metadata);
    let cs = win32_control_key_state(modifiers, enhanced);

    let uc: u32 = match key {
        TerminalKey::Enter | TerminalKey::NumpadEnter => {
            if modifiers.ctrl && !modifiers.alt {
                10
            } else {
                13
            }
        }
        TerminalKey::Tab => {
            if modifiers.ctrl || modifiers.alt {
                0
            } else {
                9
            }
        }
        TerminalKey::Backspace => {
            if modifiers.ctrl {
                127
            } else {
                8
            }
        }
        TerminalKey::Escape => 27,
        TerminalKey::Space => 32,
        TerminalKey::Character(ch) | TerminalKey::NumpadCharacter(ch) => {
            if modifiers.ctrl
                && let Some(ctrl_byte) = ctrl_key_to_byte(ch)
            {
                u32::from(ctrl_byte)
            } else if u32::from(ch) <= 0xFFFF {
                u32::from(ch)
            } else {
                let mut units = [0u16; 2];
                let encoded = ch.encode_utf16(&mut units);
                let mut out = String::new();
                for unit in encoded {
                    out.push_str(&format!("\x1b[0;0;{unit};{kd};{cs};1_"));
                }
                return Some(out.into_bytes());
            }
        }
        _ => 0,
    };

    Some(format!("\x1b[{vk};{sc};{uc};{kd};{cs};1_").into_bytes())
}
