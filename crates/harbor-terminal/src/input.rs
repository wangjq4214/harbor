//! Terminal keyboard, focus, and mouse event encoding for the direct PTY input path.

use crate::InputModes;
use crate::model::{
    IMPLEMENTED_KITTY_KEYBOARD_FLAGS, KITTY_KEYBOARD_FLAG_DISAMBIGUATE,
    KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS, KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES,
    KITTY_KEYBOARD_FLAG_REPORT_EVENTS, KITTY_KEYBOARD_FLAG_REPORT_TEXT, MouseEncoding,
    MouseTrackingMode,
};
use crate::types::{
    TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyMetadata, TerminalKeyboardEvent,
    TerminalModifiers, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

pub(super) const fn encode_focus(event: TerminalFocusEvent) -> &'static [u8] {
    match event {
        TerminalFocusEvent::Gained => b"\x1b[I",
        TerminalFocusEvent::Lost => b"\x1b[O",
    }
}

pub(super) fn encode(event: &TerminalEvent, modes: InputModes) -> Option<Vec<u8>> {
    match event {
        TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
            key,
            modifiers,
            metadata,
        }) => {
            let kitty_flags = modes.kitty_keyboard_flags & IMPLEMENTED_KITTY_KEYBOARD_FLAGS;
            if kitty_flags == 0 {
                encode_key(*key, *modifiers, modes)
            } else {
                let event_type = if metadata.repeat {
                    KittyEventType::Repeat
                } else {
                    KittyEventType::Press
                };
                encode_kitty_key(*key, *modifiers, metadata, event_type, kitty_flags, modes)
            }
        }
        TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
            key,
            modifiers,
            metadata,
        }) => {
            let kitty_flags = modes.kitty_keyboard_flags & IMPLEMENTED_KITTY_KEYBOARD_FLAGS;
            if kitty_flags == 0 {
                None
            } else {
                encode_kitty_key(
                    *key,
                    *modifiers,
                    metadata,
                    KittyEventType::Release,
                    kitty_flags,
                    modes,
                )
            }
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KittyEventType {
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
    if modifiers.caps_lock {
        bits |= 64;
    }
    if modifiers.num_lock {
        bits |= 128;
    }
    bits
}

fn format_kitty_csi_u_key_field(code: u32, alternates: KittyAlternates) -> String {
    match (alternates.shifted, alternates.base_layout) {
        (None, None) => format!("{code}"),
        (Some(shifted), None) => format!("{code}:{shifted}"),
        (None, Some(base)) => format!("{code}::{base}"),
        (Some(shifted), Some(base)) => format!("{code}:{shifted}:{base}"),
    }
}

fn format_kitty_sequence(
    form: KittyKeyForm,
    alternates: KittyAlternates,
    mod_bits: u8,
    event_type_param: Option<u8>,
    text_codepoints: &[u32],
) -> Vec<u8> {
    if mod_bits == 0 && event_type_param.is_none() && text_codepoints.is_empty() {
        return match form {
            KittyKeyForm::CsiU(code) => {
                format!("\x1b[{}u", format_kitty_csi_u_key_field(code, alternates)).into_bytes()
            }
            KittyKeyForm::CsiLetter(final_byte) => vec![0x1b, b'[', final_byte],
            KittyKeyForm::CsiTilde(num) => format!("\x1b[{num}~").into_bytes(),
        };
    }

    let mod_val = 1 + u16::from(mod_bits);
    let mod_ev = match event_type_param {
        Some(ev) => format!("{mod_val}:{ev}"),
        None => mod_val.to_string(),
    };
    match form {
        KittyKeyForm::CsiU(code) => {
            let key_field = format_kitty_csi_u_key_field(code, alternates);
            if text_codepoints.is_empty() {
                format!("\x1b[{key_field};{mod_ev}u").into_bytes()
            } else {
                let text_field = text_codepoints
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(":");
                format!("\x1b[{key_field};{mod_ev};{text_field}u").into_bytes()
            }
        }
        KittyKeyForm::CsiLetter(final_byte) => {
            format!("\x1b[1;{mod_ev}{}", char::from(final_byte)).into_bytes()
        }
        KittyKeyForm::CsiTilde(num) => format!("\x1b[{num};{mod_ev}~").into_bytes(),
    }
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
            .filter(|&cp| cp >= 32 && cp != 127)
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
            if cp >= 32 && cp != 127 {
                vec![cp]
            } else {
                Vec::new()
            }
        }
        TerminalKey::Space => vec![32],
        TerminalKey::NumpadCharacter(ch) => {
            let cp = u32::from(ch);
            if cp >= 32 && cp != 127 {
                vec![cp]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn encode_kitty_key(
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
    let has_non_lock_mod = modifiers.shift || modifiers.alt || modifiers.ctrl || modifiers.meta;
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

    if !disambiguate && !report_all_keys {
        if let Some(form) = kitty_legacy_csi_form(key) {
            if event_type == KittyEventType::Press && mod_bits == 0 {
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
        return if event_type == KittyEventType::Release {
            None
        } else {
            encode_key(key, modifiers, modes)
        };
    }

    if let Some(form) = kitty_legacy_csi_form(key) {
        return Some(format_kitty_sequence(
            form,
            KittyAlternates::default(),
            mod_bits,
            event_type_param,
            &[],
        ));
    }

    let mut alternates = KittyAlternates::default();
    let form = match key {
        TerminalKey::Escape => KittyKeyForm::CsiU(27),
        TerminalKey::PrintScreen => KittyKeyForm::CsiU(57361),
        TerminalKey::Pause => KittyKeyForm::CsiU(57362),
        TerminalKey::Menu => KittyKeyForm::CsiU(57363),
        TerminalKey::NumpadEnter => KittyKeyForm::CsiU(57414),
        TerminalKey::NumpadCharacter(ch) => KittyKeyForm::CsiU(kitty_numpad_codepoint(ch)),
        TerminalKey::Enter => {
            if report_all_keys || has_non_lock_mod {
                KittyKeyForm::CsiU(13)
            } else {
                return if event_type == KittyEventType::Release {
                    None
                } else {
                    Some(b"\r".to_vec())
                };
            }
        }
        TerminalKey::Tab => {
            if report_all_keys || has_non_lock_mod {
                KittyKeyForm::CsiU(9)
            } else {
                return if event_type == KittyEventType::Release {
                    None
                } else {
                    Some(b"\t".to_vec())
                };
            }
        }
        TerminalKey::Backspace => {
            if report_all_keys || has_non_lock_mod {
                KittyKeyForm::CsiU(127)
            } else {
                return if event_type == KittyEventType::Release {
                    None
                } else {
                    Some(b"\x7f".to_vec())
                };
            }
        }
        TerminalKey::Space => {
            if report_all_keys || has_text_disambig_mod {
                KittyKeyForm::CsiU(32)
            } else {
                return if event_type == KittyEventType::Release {
                    None
                } else {
                    Some(b" ".to_vec())
                };
            }
        }
        TerminalKey::Character('\0') => return None,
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
                return if event_type == KittyEventType::Release {
                    None
                } else {
                    let mut utf8 = [0; 4];
                    Some(ch.encode_utf8(&mut utf8).as_bytes().to_vec())
                };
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
            kitty_keyboard_flags: KITTY_KEYBOARD_FLAG_DISAMBIGUATE
                | KITTY_KEYBOARD_FLAG_REPORT_EVENTS,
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
            kitty_keyboard_flags: crate::KITTY_KEYBOARD_FLAGS_MASK,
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
}
