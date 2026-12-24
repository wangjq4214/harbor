//! Kitty keyboard protocol (`CSI u`) encoding.

use super::legacy::encode_key;
use super::non_lock_modifier_bits;
use crate::input::InputModes;
use crate::model::{
    KITTY_KEYBOARD_FLAG_DISAMBIGUATE, KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS,
    KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES, KITTY_KEYBOARD_FLAG_REPORT_EVENTS,
    KITTY_KEYBOARD_FLAG_REPORT_TEXT,
};
use crate::types::{TerminalKey, TerminalKeyMetadata, TerminalModifiers};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KittyEventType {
    Press = 1,
    Repeat = 2,
    Release = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KittyKeyForm {
    CsiU(u32),
    CsiLetter(u8),
    CsiTilde(u8),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct KittyAlternates {
    shifted: Option<u32>,
    base_layout: Option<u32>,
}

fn kitty_modifier_bits(modifiers: TerminalModifiers) -> u8 {
    let mut bits = non_lock_modifier_bits(modifiers);
    if modifiers.caps_lock {
        bits |= 64;
    }
    if modifiers.num_lock {
        bits |= 128;
    }
    bits
}

fn write_kitty_csi_u_key_field(out: &mut Vec<u8>, code: u32, alternates: KittyAlternates) {
    use std::io::Write as _;
    match (alternates.shifted, alternates.base_layout) {
        (None, None) => {
            let _ = write!(out, "{code}");
        }
        (Some(shifted), None) => {
            let _ = write!(out, "{code}:{shifted}");
        }
        (None, Some(base)) => {
            let _ = write!(out, "{code}::{base}");
        }
        (Some(shifted), Some(base)) => {
            let _ = write!(out, "{code}:{shifted}:{base}");
        }
    }
}

fn format_kitty_sequence(
    form: KittyKeyForm,
    alternates: KittyAlternates,
    mod_bits: u8,
    event_type_param: Option<u8>,
    text_codepoints: &[u32],
) -> Vec<u8> {
    use std::io::Write as _;

    let mut out = Vec::with_capacity(24);
    out.extend_from_slice(b"\x1b[");

    if mod_bits == 0 && event_type_param.is_none() && text_codepoints.is_empty() {
        match form {
            KittyKeyForm::CsiU(code) => {
                write_kitty_csi_u_key_field(&mut out, code, alternates);
                out.push(b'u');
            }
            KittyKeyForm::CsiLetter(final_byte) => out.push(final_byte),
            KittyKeyForm::CsiTilde(num) => {
                let _ = write!(out, "{num}~");
            }
        }
        return out;
    }

    match form {
        KittyKeyForm::CsiU(code) => write_kitty_csi_u_key_field(&mut out, code, alternates),
        KittyKeyForm::CsiLetter(_) => out.push(b'1'),
        KittyKeyForm::CsiTilde(num) => {
            let _ = write!(out, "{num}");
        }
    }

    let mod_val = 1 + u16::from(mod_bits);
    let _ = write!(out, ";{mod_val}");
    if let Some(ev) = event_type_param {
        let _ = write!(out, ":{ev}");
    }

    match form {
        KittyKeyForm::CsiU(_) => {
            if let Some((&first, rest)) = text_codepoints.split_first() {
                let _ = write!(out, ";{first}");
                for &cp in rest {
                    let _ = write!(out, ":{cp}");
                }
            }
            out.push(b'u');
        }
        KittyKeyForm::CsiLetter(final_byte) => out.push(final_byte),
        KittyKeyForm::CsiTilde(_) => out.push(b'~'),
    }
    out
}

fn kitty_legacy_csi_form(key: TerminalKey) -> Option<KittyKeyForm> {
    Some(match key {
        TerminalKey::ArrowUp => KittyKeyForm::CsiLetter(b'A'),
        TerminalKey::ArrowDown => KittyKeyForm::CsiLetter(b'B'),
        TerminalKey::ArrowRight => KittyKeyForm::CsiLetter(b'C'),
        TerminalKey::ArrowLeft => KittyKeyForm::CsiLetter(b'D'),
        TerminalKey::Home => KittyKeyForm::CsiLetter(b'H'),
        TerminalKey::End => KittyKeyForm::CsiLetter(b'F'),
        TerminalKey::F1 => KittyKeyForm::CsiLetter(b'P'),
        TerminalKey::F2 => KittyKeyForm::CsiLetter(b'Q'),
        TerminalKey::F3 => KittyKeyForm::CsiTilde(13),
        TerminalKey::F4 => KittyKeyForm::CsiLetter(b'S'),
        TerminalKey::Insert => KittyKeyForm::CsiTilde(2),
        TerminalKey::Delete => KittyKeyForm::CsiTilde(3),
        TerminalKey::PageUp => KittyKeyForm::CsiTilde(5),
        TerminalKey::PageDown => KittyKeyForm::CsiTilde(6),
        TerminalKey::F5 => KittyKeyForm::CsiTilde(15),
        TerminalKey::F6 => KittyKeyForm::CsiTilde(17),
        TerminalKey::F7 => KittyKeyForm::CsiTilde(18),
        TerminalKey::F8 => KittyKeyForm::CsiTilde(19),
        TerminalKey::F9 => KittyKeyForm::CsiTilde(20),
        TerminalKey::F10 => KittyKeyForm::CsiTilde(21),
        TerminalKey::F11 => KittyKeyForm::CsiTilde(23),
        TerminalKey::F12 => KittyKeyForm::CsiTilde(24),
        _ => return None,
    })
}

fn kitty_numpad_codepoint(ch: char) -> u32 {
    match ch {
        '0'..='9' => 57399 + u32::from(ch as u8 - b'0'),
        '.' => 57409,
        '/' => 57410,
        '*' => 57411,
        '-' => 57412,
        '+' => 57413,
        '=' => 57415,
        ',' => 57416,
        _ => u32::from(ch),
    }
}

fn kitty_standalone_modifier_codepoint(key: TerminalKey) -> Option<u32> {
    Some(match key {
        TerminalKey::CapsLock => 57358,
        TerminalKey::ScrollLock => 57359,
        TerminalKey::NumLock => 57360,
        TerminalKey::ShiftLeft => 57441,
        TerminalKey::ControlLeft => 57442,
        TerminalKey::AltLeft => 57443,
        TerminalKey::SuperLeft => 57444,
        TerminalKey::ShiftRight => 57447,
        TerminalKey::ControlRight => 57448,
        TerminalKey::AltRight => 57449,
        TerminalKey::SuperRight => 57450,
        _ => return None,
    })
}

fn is_kitty_text_codepoint(cp: u32) -> bool {
    cp >= 32 && cp != 127
}

fn kitty_associated_text(
    key: TerminalKey,
    modifiers: TerminalModifiers,
    metadata: &TerminalKeyMetadata,
    event_type: KittyEventType,
    report_text: bool,
) -> Vec<u32> {
    if !report_text || event_type == KittyEventType::Release {
        return Vec::new();
    }
    if !matches!(
        key,
        TerminalKey::Character(_) | TerminalKey::Space | TerminalKey::NumpadCharacter(_)
    ) {
        return Vec::new();
    }
    if let Some(text) = metadata.text.as_deref() {
        return text
            .chars()
            .map(u32::from)
            .filter(|&cp| is_kitty_text_codepoint(cp))
            .collect();
    }
    if modifiers.ctrl || modifiers.alt || modifiers.meta {
        return Vec::new();
    }
    match key {
        TerminalKey::Character(ch) => {
            let emitted = metadata
                .shifted_key
                .filter(|_| modifiers.shift)
                .unwrap_or(ch);
            let cp = u32::from(emitted);
            is_kitty_text_codepoint(cp)
                .then_some(cp)
                .into_iter()
                .collect()
        }
        TerminalKey::Space => vec![32],
        TerminalKey::NumpadCharacter(ch) => {
            let cp = u32::from(ch);
            is_kitty_text_codepoint(cp)
                .then_some(cp)
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

fn kitty_plain_fallback(
    event_type: KittyEventType,
    bytes: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    (event_type != KittyEventType::Release)
        .then(bytes)
        .flatten()
}

pub(super) fn encode_kitty_key(
    key: TerminalKey,
    modifiers: TerminalModifiers,
    metadata: &TerminalKeyMetadata,
    event_type: KittyEventType,
    kitty_flags: u8,
    modes: InputModes,
) -> Option<Vec<u8>> {
    let disambiguate = (kitty_flags & KITTY_KEYBOARD_FLAG_DISAMBIGUATE) != 0;
    let report_events = (kitty_flags & KITTY_KEYBOARD_FLAG_REPORT_EVENTS) != 0;
    let report_alternates = (kitty_flags & KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES) != 0;
    let report_all_keys = (kitty_flags & KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS) != 0;
    let report_text = (kitty_flags & KITTY_KEYBOARD_FLAG_REPORT_TEXT) != 0;

    if !report_events && event_type == KittyEventType::Release {
        return None;
    }

    let event_type_param = match (report_events, event_type) {
        (true, KittyEventType::Repeat) => Some(KittyEventType::Repeat as u8),
        (true, KittyEventType::Release) => Some(KittyEventType::Release as u8),
        _ => None,
    };

    let mod_bits = kitty_modifier_bits(modifiers);
    let has_non_lock_mod = non_lock_modifier_bits(modifiers) != 0;
    let has_text_disambig_mod = modifiers.alt || modifiers.ctrl || modifiers.meta;

    if let Some(code) = kitty_standalone_modifier_codepoint(key) {
        return if report_all_keys {
            Some(format_kitty_sequence(
                KittyKeyForm::CsiU(code),
                KittyAlternates::default(),
                mod_bits,
                event_type_param,
                &[],
            ))
        } else {
            None
        };
    }

    if let Some(form) = kitty_legacy_csi_form(key) {
        if !disambiguate && !report_all_keys && event_type == KittyEventType::Press && mod_bits == 0
        {
            return encode_key(key, modifiers, modes);
        }
        return Some(format_kitty_sequence(
            form,
            KittyAlternates::default(),
            mod_bits,
            event_type_param,
            &[],
        ));
    }

    if !disambiguate && !report_all_keys {
        return kitty_plain_fallback(event_type, || encode_key(key, modifiers, modes));
    }

    let mut alternates = KittyAlternates::default();
    let form = match key {
        TerminalKey::Escape => KittyKeyForm::CsiU(27),
        TerminalKey::PrintScreen => KittyKeyForm::CsiU(57361),
        TerminalKey::Pause => KittyKeyForm::CsiU(57362),
        TerminalKey::Menu => KittyKeyForm::CsiU(57363),
        TerminalKey::NumpadEnter => KittyKeyForm::CsiU(57414),
        TerminalKey::NumpadCharacter(ch) => KittyKeyForm::CsiU(kitty_numpad_codepoint(ch)),
        TerminalKey::Enter | TerminalKey::Tab | TerminalKey::Backspace | TerminalKey::Space => {
            let (codepoint, legacy, force_disambig) = match key {
                TerminalKey::Enter => (13, b"\r".as_slice(), has_non_lock_mod),
                TerminalKey::Tab => (9, b"\t".as_slice(), has_non_lock_mod),
                TerminalKey::Backspace => (127, b"\x7f".as_slice(), has_non_lock_mod),
                TerminalKey::Space => (32, b" ".as_slice(), has_text_disambig_mod),
                _ => unreachable!(),
            };
            if report_all_keys || force_disambig {
                KittyKeyForm::CsiU(codepoint)
            } else {
                return kitty_plain_fallback(event_type, || Some(legacy.to_vec()));
            }
        }
        TerminalKey::Character(ch) => {
            if report_all_keys || has_text_disambig_mod {
                let base_ch = metadata.unshifted_key.unwrap_or_else(|| {
                    if (modifiers.shift || modifiers.caps_lock) && ch.is_ascii_uppercase() {
                        ch.to_ascii_lowercase()
                    } else {
                        ch
                    }
                });
                let primary_code = u32::from(base_ch);
                if report_alternates {
                    if modifiers.shift {
                        let shifted = metadata
                            .shifted_key
                            .or_else(|| (ch != base_ch).then_some(ch))
                            .map(u32::from)
                            .filter(|&s| s != primary_code);
                        alternates.shifted = shifted;
                    }
                    alternates.base_layout = metadata
                        .base_layout_key
                        .map(u32::from)
                        .filter(|&b| b != primary_code);
                }
                KittyKeyForm::CsiU(primary_code)
            } else {
                return kitty_plain_fallback(event_type, || {
                    let mut utf8 = [0; 4];
                    Some(ch.encode_utf8(&mut utf8).as_bytes().to_vec())
                });
            }
        }
        _ => return None,
    };

    let text_codepoints = kitty_associated_text(key, modifiers, metadata, event_type, report_text);
    Some(format_kitty_sequence(
        form,
        alternates,
        mod_bits,
        event_type_param,
        &text_codepoints,
    ))
}
