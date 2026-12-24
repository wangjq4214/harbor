//! Terminal input boundary types and protocol encoding for the direct PTY input path.

mod kitty;
mod legacy;
mod mouse;
mod win32;

pub use crate::model::{
    InputModes, MouseEncoding, MouseTrackingMode, PasteDisposition, should_confirm_multiline,
};
pub use crate::types::{
    Preedit, TerminalEvent, TerminalEventOutcome, TerminalFocusEvent, TerminalKey,
    TerminalKeyLocation, TerminalKeyMetadata, TerminalKeyboardEvent, TerminalModifiers,
    TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

use crate::model::IMPLEMENTED_KITTY_KEYBOARD_FLAGS;

pub(super) const fn encode_focus(event: TerminalFocusEvent) -> &'static [u8] {
    match event {
        TerminalFocusEvent::Gained => b"\x1b[I",
        TerminalFocusEvent::Lost => b"\x1b[O",
    }
}

pub(super) fn encode(event: &TerminalEvent, modes: InputModes) -> Option<Vec<u8>> {
    match event {
        TerminalEvent::Keyboard(
            keyboard @ (TerminalKeyboardEvent::KeyDown {
                key,
                modifiers,
                metadata,
            }
            | TerminalKeyboardEvent::KeyUp {
                key,
                modifiers,
                metadata,
            }),
        ) => {
            if matches!(key, TerminalKey::Character('\0')) {
                return None;
            }
            let is_up = matches!(keyboard, TerminalKeyboardEvent::KeyUp { .. });
            let kitty_flags = modes.kitty_keyboard_flags & IMPLEMENTED_KITTY_KEYBOARD_FLAGS;
            if kitty_flags != 0 {
                let event_type = if is_up {
                    kitty::KittyEventType::Release
                } else if metadata.repeat {
                    kitty::KittyEventType::Repeat
                } else {
                    kitty::KittyEventType::Press
                };
                kitty::encode_kitty_key(*key, *modifiers, metadata, event_type, kitty_flags, modes)
            } else if modes.modify_other_keys > 0 {
                (!is_up)
                    .then(|| legacy::encode_modify_other_keys(*key, *modifiers, modes))
                    .flatten()
            } else if modes.win32_input_mode {
                win32::encode_win32_input_key(*key, *modifiers, metadata, !is_up)
            } else {
                (!is_up)
                    .then(|| legacy::encode_key(*key, *modifiers, modes))
                    .flatten()
            }
        }
        TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(text)) if !text.is_empty() => {
            Some(text.as_bytes().to_vec())
        }
        TerminalEvent::Pointer(pointer) => mouse::encode_pointer(pointer, modes),
        _ => None,
    }
}

fn non_lock_modifier_bits(modifiers: TerminalModifiers) -> u8 {
    let mut bits = 0;
    if modifiers.shift {
        bits |= 1;
    }
    if modifiers.alt {
        bits |= 2;
    }
    if modifiers.ctrl {
        bits |= 4;
    }
    if modifiers.meta {
        bits |= 8;
    }
    bits
}

fn modifier_code(modifiers: TerminalModifiers) -> u8 {
    1 + non_lock_modifier_bits(modifiers)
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
mod tests;
