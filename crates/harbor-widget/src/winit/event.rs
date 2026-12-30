//! Winit window-event → UiEvent conversion helpers.

use crate::input::event::{
    Key as WidgetKey, KeyLocation as WidgetKeyLocation, KeyMetadata, KeyboardEvent, Modifiers,
    PointerButton, UiEvent,
};
use crate::winit::NativeKeyboardMetadata;
use winit::event::{ElementState, MouseButton};
use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};

fn ime_suppresses_character_input(
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    ime_composing: bool,
) -> bool {
    state == ElementState::Pressed
        && ime_composing
        && location != KeyLocation::Numpad
        && !modifiers.control_key()
        && !modifiers.alt_key()
        && !modifiers.super_key()
}

pub(super) fn ime_suppresses_keyboard_with_metadata(
    logical_key: &Key,
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    ime_composing: bool,
    native_metadata: &NativeKeyboardMetadata,
) -> bool {
    if !ime_suppresses_character_input(state, location, modifiers, ime_composing) {
        return false;
    }
    match logical_key {
        Key::Character(_) => true,
        Key::Unidentified(_) => {
            let has_non_control_text = native_metadata
                .text
                .as_deref()
                .is_some_and(|t| !t.is_empty() && !t.chars().all(char::is_control));
            !has_non_control_text
                && matches!(
                    native_metadata.key_without_modifiers,
                    Some(Key::Character(_))
                )
        }
        _ => false,
    }
}

/// Maps a supported mouse button to its quarantine-slot index and the
/// platform-independent pointer button.
pub(super) fn mouse_button(button: MouseButton) -> Option<(usize, PointerButton)> {
    match button {
        MouseButton::Left => Some((0, PointerButton::Left)),
        MouseButton::Right => Some((1, PointerButton::Right)),
        MouseButton::Middle => Some((2, PointerButton::Middle)),
        _ => None,
    }
}

/// Maps a winit named key and location to the platform-independent widget key.
pub(super) fn named_to_widget_key(named: &NamedKey, location: KeyLocation) -> Option<WidgetKey> {
    match named {
        NamedKey::Tab => Some(WidgetKey::Tab),
        NamedKey::Enter => Some(WidgetKey::Enter),
        NamedKey::Space => Some(WidgetKey::Space),
        NamedKey::Escape => Some(WidgetKey::Escape),
        NamedKey::Backspace => Some(WidgetKey::Backspace),
        NamedKey::Insert => Some(WidgetKey::Insert),
        NamedKey::Delete => Some(WidgetKey::Delete),
        NamedKey::F1 => Some(WidgetKey::F1),
        NamedKey::F2 => Some(WidgetKey::F2),
        NamedKey::F3 => Some(WidgetKey::F3),
        NamedKey::F4 => Some(WidgetKey::F4),
        NamedKey::F5 => Some(WidgetKey::F5),
        NamedKey::F6 => Some(WidgetKey::F6),
        NamedKey::F7 => Some(WidgetKey::F7),
        NamedKey::F8 => Some(WidgetKey::F8),
        NamedKey::F9 => Some(WidgetKey::F9),
        NamedKey::F10 => Some(WidgetKey::F10),
        NamedKey::F11 => Some(WidgetKey::F11),
        NamedKey::F12 => Some(WidgetKey::F12),
        NamedKey::ArrowUp => Some(WidgetKey::ArrowUp),
        NamedKey::ArrowDown => Some(WidgetKey::ArrowDown),
        NamedKey::ArrowLeft => Some(WidgetKey::ArrowLeft),
        NamedKey::ArrowRight => Some(WidgetKey::ArrowRight),
        NamedKey::Home => Some(WidgetKey::Home),
        NamedKey::End => Some(WidgetKey::End),
        NamedKey::PageUp => Some(WidgetKey::PageUp),
        NamedKey::PageDown => Some(WidgetKey::PageDown),
        NamedKey::CapsLock => Some(WidgetKey::CapsLock),
        NamedKey::NumLock => Some(WidgetKey::NumLock),
        NamedKey::ScrollLock => Some(WidgetKey::ScrollLock),
        NamedKey::PrintScreen => Some(WidgetKey::PrintScreen),
        NamedKey::Pause => Some(WidgetKey::Pause),
        NamedKey::ContextMenu => Some(WidgetKey::Menu),
        NamedKey::Shift => Some(match location {
            KeyLocation::Right => WidgetKey::ShiftRight,
            _ => WidgetKey::ShiftLeft,
        }),
        NamedKey::Control => Some(match location {
            KeyLocation::Right => WidgetKey::ControlRight,
            _ => WidgetKey::ControlLeft,
        }),
        NamedKey::Alt => Some(match location {
            KeyLocation::Right => WidgetKey::AltRight,
            _ => WidgetKey::AltLeft,
        }),
        NamedKey::Super | NamedKey::Meta => Some(match location {
            KeyLocation::Right => WidgetKey::SuperRight,
            _ => WidgetKey::SuperLeft,
        }),
        _ => None,
    }
}

pub(super) fn map_key_location(location: KeyLocation) -> WidgetKeyLocation {
    match location {
        KeyLocation::Standard => WidgetKeyLocation::Standard,
        KeyLocation::Left => WidgetKeyLocation::Left,
        KeyLocation::Right => WidgetKeyLocation::Right,
        KeyLocation::Numpad => WidgetKeyLocation::Numpad,
    }
}

pub(super) fn physical_key_to_base_layout_char(physical_key: PhysicalKey) -> Option<char> {
    let PhysicalKey::Code(code) = physical_key else {
        return None;
    };
    Some(match code {
        KeyCode::KeyA => 'a',
        KeyCode::KeyB => 'b',
        KeyCode::KeyC => 'c',
        KeyCode::KeyD => 'd',
        KeyCode::KeyE => 'e',
        KeyCode::KeyF => 'f',
        KeyCode::KeyG => 'g',
        KeyCode::KeyH => 'h',
        KeyCode::KeyI => 'i',
        KeyCode::KeyJ => 'j',
        KeyCode::KeyK => 'k',
        KeyCode::KeyL => 'l',
        KeyCode::KeyM => 'm',
        KeyCode::KeyN => 'n',
        KeyCode::KeyO => 'o',
        KeyCode::KeyP => 'p',
        KeyCode::KeyQ => 'q',
        KeyCode::KeyR => 'r',
        KeyCode::KeyS => 's',
        KeyCode::KeyT => 't',
        KeyCode::KeyU => 'u',
        KeyCode::KeyV => 'v',
        KeyCode::KeyW => 'w',
        KeyCode::KeyX => 'x',
        KeyCode::KeyY => 'y',
        KeyCode::KeyZ => 'z',
        KeyCode::Digit0 => '0',
        KeyCode::Digit1 => '1',
        KeyCode::Digit2 => '2',
        KeyCode::Digit3 => '3',
        KeyCode::Digit4 => '4',
        KeyCode::Digit5 => '5',
        KeyCode::Digit6 => '6',
        KeyCode::Digit7 => '7',
        KeyCode::Digit8 => '8',
        KeyCode::Digit9 => '9',
        KeyCode::Minus => '-',
        KeyCode::Equal => '=',
        KeyCode::BracketLeft => '[',
        KeyCode::BracketRight => ']',
        KeyCode::Backslash => '\\',
        KeyCode::Semicolon => ';',
        KeyCode::Quote => '\'',
        KeyCode::Backquote => '`',
        KeyCode::Comma => ',',
        KeyCode::Period => '.',
        KeyCode::Slash => '/',
        _ => return None,
    })
}

pub(super) fn modifiers_to_widget(modifiers: ModifiersState) -> Modifiers {
    Modifiers {
        shift: modifiers.shift_key(),
        ctrl: modifiers.control_key(),
        alt: modifiers.alt_key(),
        meta: modifiers.super_key(),
    }
}

fn is_altgr_character(
    logical_key: &Key,
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    associated_text: Option<&str>,
    unshifted_key: Option<char>,
) -> bool {
    if !(modifiers.control_key() && modifiers.alt_key() && !modifiers.super_key())
        || location == KeyLocation::Numpad
    {
        return false;
    }
    let Key::Character(logical_text) = logical_key else {
        return false;
    };
    let Some(logical_ch) = logical_text.chars().next() else {
        return false;
    };
    match state {
        ElementState::Pressed => associated_text.is_some(),
        ElementState::Released => unshifted_key.is_some_and(|unshifted| {
            logical_ch != unshifted
                && !(modifiers.shift_key() && unshifted.to_ascii_uppercase() == logical_ch)
        }),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn keyboard_to_uievent(
    logical_key: &Key,
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    ime_composing: bool,
) -> Option<UiEvent> {
    keyboard_to_uievent_with_metadata(
        logical_key,
        state,
        location,
        modifiers,
        ime_composing,
        &NativeKeyboardMetadata::default(),
    )
}

fn named_key_to_widget_key(named: &NamedKey, location: KeyLocation) -> Option<WidgetKey> {
    if *named == NamedKey::Enter && location == KeyLocation::Numpad {
        Some(WidgetKey::NumpadEnter)
    } else {
        named_to_widget_key(named, location)
    }
}

enum UnidentifiedKeyResolution {
    Key {
        key: WidgetKey,
        unshifted_key: Option<char>,
        shifted_key: Option<char>,
    },
    Ime(String),
}

fn resolve_unidentified_key(
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    ime_composing: bool,
    native_metadata: &NativeKeyboardMetadata,
    associated_text: &mut Option<String>,
) -> Option<UnidentifiedKeyResolution> {
    let is_numpad = location == KeyLocation::Numpad;
    let has_chord_modifiers =
        modifiers.control_key() || modifiers.alt_key() || modifiers.super_key();

    // Priority 1: injected Unicode packets (e.g. SendInput KEYEVENTF_UNICODE / VK_PACKET).
    if state == ElementState::Pressed {
        if let Some(text) = associated_text.as_deref() {
            if text.chars().count() > 1 {
                return associated_text.take().map(UnidentifiedKeyResolution::Ime);
            }
            if let Some(ch) = text.chars().next() {
                let key = if ch == ' ' && !is_numpad {
                    WidgetKey::Space
                } else if is_numpad {
                    WidgetKey::NumpadCharacter(ch)
                } else {
                    WidgetKey::Character(ch)
                };
                return Some(UnidentifiedKeyResolution::Key {
                    key,
                    unshifted_key: None,
                    shifted_key: None,
                });
            }
        } else if !has_chord_modifiers {
            let control_key = match native_metadata.text.as_deref() {
                Some("\r" | "\n") => Some(if is_numpad {
                    WidgetKey::NumpadEnter
                } else {
                    WidgetKey::Enter
                }),
                Some("\t") => Some(WidgetKey::Tab),
                Some("\x08") => Some(WidgetKey::Backspace),
                Some("\x1b") => Some(WidgetKey::Escape),
                _ => None,
            };
            if let Some(key) = control_key {
                return Some(UnidentifiedKeyResolution::Key {
                    key,
                    unshifted_key: None,
                    shifted_key: None,
                });
            }
        }
    }

    // Priority 2: WM_KEYDOWN/WM_KEYUP missing WM_CHAR but carrying key_without_modifiers.
    match native_metadata.key_without_modifiers.as_ref() {
        Some(Key::Named(named)) => {
            named_key_to_widget_key(named, location).map(|key| UnidentifiedKeyResolution::Key {
                key,
                unshifted_key: None,
                shifted_key: None,
            })
        }
        Some(Key::Character(unshifted_text)) => {
            if ime_suppresses_character_input(state, location, modifiers, ime_composing) {
                return None;
            }
            let raw_ch = unshifted_text.chars().next()?;
            let ch = if !has_chord_modifiers
                && (modifiers.shift_key() ^ native_metadata.caps_lock)
                && raw_ch.is_ascii_lowercase()
            {
                raw_ch.to_ascii_uppercase()
            } else {
                raw_ch
            };
            let (unshifted_key, shifted_key) = if ch != raw_ch {
                (Some(raw_ch), modifiers.shift_key().then_some(ch))
            } else {
                (None, None)
            };
            if state == ElementState::Pressed && !has_chord_modifiers && !ch.is_control() {
                *associated_text = Some(ch.to_string());
            }
            let key = if is_numpad {
                WidgetKey::NumpadCharacter(ch)
            } else {
                WidgetKey::Character(ch)
            };
            Some(UnidentifiedKeyResolution::Key {
                key,
                unshifted_key,
                shifted_key,
            })
        }
        _ => None,
    }
}

pub(super) fn keyboard_to_uievent_with_metadata(
    logical_key: &Key,
    state: ElementState,
    location: KeyLocation,
    modifiers: ModifiersState,
    ime_composing: bool,
    native_metadata: &NativeKeyboardMetadata,
) -> Option<UiEvent> {
    if ime_suppresses_keyboard_with_metadata(
        logical_key,
        state,
        location,
        modifiers,
        ime_composing,
        native_metadata,
    ) {
        return None;
    }

    let is_numpad = location == KeyLocation::Numpad;
    let (mut unshifted_key, mut shifted_key) =
        match (logical_key, native_metadata.key_without_modifiers.as_ref()) {
            (Key::Character(logical_text), Some(Key::Character(unshifted_text))) => {
                match (logical_text.chars().next(), unshifted_text.chars().next()) {
                    (Some(logical_ch), Some(unshifted_ch)) if logical_ch != unshifted_ch => (
                        Some(unshifted_ch),
                        modifiers.shift_key().then_some(logical_ch),
                    ),
                    _ => (None, None),
                }
            }
            _ => (None, None),
        };

    let mut associated_text = if state == ElementState::Pressed {
        native_metadata
            .text
            .as_deref()
            .filter(|t| !t.is_empty() && !t.chars().all(char::is_control))
            .map(str::to_owned)
    } else {
        None
    };

    let key = match logical_key {
        Key::Named(named) => named_key_to_widget_key(named, location)?,
        Key::Character(text) if is_numpad => WidgetKey::NumpadCharacter(text.chars().next()?),
        Key::Character(text) => WidgetKey::Character(text.chars().next()?),
        Key::Unidentified(_) => match resolve_unidentified_key(
            state,
            location,
            modifiers,
            ime_composing,
            native_metadata,
            &mut associated_text,
        )? {
            UnidentifiedKeyResolution::Ime(text) => {
                return Some(UiEvent::Keyboard(KeyboardEvent::Ime(text)));
            }
            UnidentifiedKeyResolution::Key {
                key,
                unshifted_key: resolved_unshifted,
                shifted_key: resolved_shifted,
            } => {
                unshifted_key = resolved_unshifted;
                shifted_key = resolved_shifted;
                key
            }
        },
        _ => return None,
    };

    let is_altgr = is_altgr_character(
        logical_key,
        state,
        location,
        modifiers,
        associated_text.as_deref(),
        unshifted_key,
    );
    let mut widget_modifiers = modifiers_to_widget(modifiers);
    if is_altgr {
        // Windows synthesizes Ctrl+Alt for AltGr; emit the produced character without fake chords.
        widget_modifiers.ctrl = false;
        widget_modifiers.alt = false;
        unshifted_key = None;
        shifted_key = None;
    }

    let metadata = KeyMetadata {
        repeat: native_metadata.repeat && state == ElementState::Pressed,
        location: map_key_location(location),
        unshifted_key,
        shifted_key,
        base_layout_key: native_metadata
            .physical_key
            .and_then(physical_key_to_base_layout_char),
        text: associated_text,
        caps_lock: native_metadata.caps_lock,
        num_lock: native_metadata.num_lock,
    };

    let event = match state {
        ElementState::Pressed => KeyboardEvent::KeyDown {
            key,
            modifiers: widget_modifiers,
            metadata,
        },
        ElementState::Released => KeyboardEvent::KeyUp {
            key,
            modifiers: widget_modifiers,
            metadata,
        },
    };
    Some(UiEvent::Keyboard(event))
}
