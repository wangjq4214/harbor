//! Pure UI-to-terminal event mapping and host input gating helpers.

use harbor_terminal::{
    Preedit, TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyLocation,
    TerminalKeyMetadata, TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton,
    TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_widget::input::event::{
    FocusEvent, Key, KeyLocation, KeyMetadata, KeyboardEvent, Modifiers, PointerButton,
    PointerPhase, UiEvent,
};

/// Maps a widget [`UiEvent`] onto the terminal-owned [`TerminalEvent`] vocabulary.
///
/// Pointer-boundary events are consumed by widget-level mouse regions and have no terminal
/// equivalent, so they are deliberately not bridged to the terminal engine.
pub(crate) fn terminal_event_from_ui_event(event: UiEvent) -> Option<TerminalEvent> {
    match event {
        UiEvent::Keyboard(KeyboardEvent::KeyDown {
            key,
            modifiers,
            metadata,
        }) => {
            let caps_lock = metadata.caps_lock;
            let num_lock = metadata.num_lock;
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: map_key(key),
                modifiers: map_modifiers_with_locks(modifiers, caps_lock, num_lock),
                metadata: map_key_metadata(metadata),
            }))
        }
        UiEvent::Keyboard(KeyboardEvent::KeyUp {
            key,
            modifiers,
            metadata,
        }) => {
            let caps_lock = metadata.caps_lock;
            let num_lock = metadata.num_lock;
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
                key: map_key(key),
                modifiers: map_modifiers_with_locks(modifiers, caps_lock, num_lock),
                metadata: map_key_metadata(metadata),
            }))
        }
        UiEvent::ImePreedit(preedit) => Some(TerminalEvent::Preedit(Preedit::new(
            preedit.text,
            preedit.cursor_range,
        ))),
        UiEvent::Keyboard(KeyboardEvent::Ime(text)) => {
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(text)))
        }
        UiEvent::Pointer(pointer) => Some(TerminalEvent::Pointer(
            TerminalPointerEvent::new(
                (pointer.position.x, pointer.position.y),
                map_pointer_phase(pointer.phase),
                map_pointer_button(pointer.button),
                pointer.pointer_id,
            )
            .with_modifiers(map_modifiers(pointer.modifiers)),
        )),
        UiEvent::PointerBoundary(_) => None,
        UiEvent::Clipboard { .. } => None,
        UiEvent::Focus(FocusEvent::Gained | FocusEvent::GainedVisible) => {
            Some(TerminalEvent::Focus(TerminalFocusEvent::Gained))
        }
        UiEvent::Focus(FocusEvent::Lost) => Some(TerminalEvent::Focus(TerminalFocusEvent::Lost)),
        UiEvent::Focus(FocusEvent::VisibilityChanged(_)) => None,
    }
}

fn map_key(key: Key) -> TerminalKey {
    match key {
        Key::Tab => TerminalKey::Tab,
        Key::Enter => TerminalKey::Enter,
        Key::Space => TerminalKey::Space,
        Key::Escape => TerminalKey::Escape,
        Key::Backspace => TerminalKey::Backspace,
        Key::Insert => TerminalKey::Insert,
        Key::Delete => TerminalKey::Delete,
        Key::F1 => TerminalKey::F1,
        Key::F2 => TerminalKey::F2,
        Key::F3 => TerminalKey::F3,
        Key::F4 => TerminalKey::F4,
        Key::F5 => TerminalKey::F5,
        Key::F6 => TerminalKey::F6,
        Key::F7 => TerminalKey::F7,
        Key::F8 => TerminalKey::F8,
        Key::F9 => TerminalKey::F9,
        Key::F10 => TerminalKey::F10,
        Key::F11 => TerminalKey::F11,
        Key::F12 => TerminalKey::F12,
        Key::ArrowUp => TerminalKey::ArrowUp,
        Key::ArrowDown => TerminalKey::ArrowDown,
        Key::ArrowLeft => TerminalKey::ArrowLeft,
        Key::ArrowRight => TerminalKey::ArrowRight,
        Key::Home => TerminalKey::Home,
        Key::End => TerminalKey::End,
        Key::PageUp => TerminalKey::PageUp,
        Key::PageDown => TerminalKey::PageDown,
        Key::NumpadCharacter(c) => TerminalKey::NumpadCharacter(c),
        Key::NumpadEnter => TerminalKey::NumpadEnter,
        Key::Character(c) => TerminalKey::Character(c),
        Key::CapsLock => TerminalKey::CapsLock,
        Key::NumLock => TerminalKey::NumLock,
        Key::ScrollLock => TerminalKey::ScrollLock,
        Key::PrintScreen => TerminalKey::PrintScreen,
        Key::Pause => TerminalKey::Pause,
        Key::Menu => TerminalKey::Menu,
        Key::ShiftLeft => TerminalKey::ShiftLeft,
        Key::ShiftRight => TerminalKey::ShiftRight,
        Key::ControlLeft => TerminalKey::ControlLeft,
        Key::ControlRight => TerminalKey::ControlRight,
        Key::AltLeft => TerminalKey::AltLeft,
        Key::AltRight => TerminalKey::AltRight,
        Key::SuperLeft => TerminalKey::SuperLeft,
        Key::SuperRight => TerminalKey::SuperRight,
    }
}

fn map_key_location(location: KeyLocation) -> TerminalKeyLocation {
    match location {
        KeyLocation::Standard => TerminalKeyLocation::Standard,
        KeyLocation::Left => TerminalKeyLocation::Left,
        KeyLocation::Right => TerminalKeyLocation::Right,
        KeyLocation::Numpad => TerminalKeyLocation::Numpad,
    }
}

fn map_key_metadata(metadata: KeyMetadata) -> TerminalKeyMetadata {
    TerminalKeyMetadata {
        repeat: metadata.repeat,
        location: map_key_location(metadata.location),
        unshifted_key: metadata.unshifted_key,
        shifted_key: metadata.shifted_key,
        base_layout_key: metadata.base_layout_key,
        text: metadata.text,
    }
}

fn map_modifiers(modifiers: Modifiers) -> TerminalModifiers {
    map_modifiers_with_locks(modifiers, false, false)
}

fn map_modifiers_with_locks(
    modifiers: Modifiers,
    caps_lock: bool,
    num_lock: bool,
) -> TerminalModifiers {
    TerminalModifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        meta: modifiers.meta,
        caps_lock,
        num_lock,
    }
}

fn map_pointer_phase(phase: PointerPhase) -> TerminalPointerPhase {
    match phase {
        PointerPhase::Down => TerminalPointerPhase::Down,
        PointerPhase::Move => TerminalPointerPhase::Move,
        PointerPhase::Up => TerminalPointerPhase::Up,
        PointerPhase::Cancel => TerminalPointerPhase::Cancel,
        PointerPhase::WheelLine { dx, dy } => TerminalPointerPhase::WheelLine { dx, dy },
        PointerPhase::WheelPixel { dx, dy } => TerminalPointerPhase::WheelPixel { dx, dy },
    }
}

fn map_pointer_button(button: PointerButton) -> TerminalPointerButton {
    match button {
        PointerButton::Left => TerminalPointerButton::Left,
        PointerButton::Right => TerminalPointerButton::Right,
        PointerButton::Middle => TerminalPointerButton::Middle,
    }
}

pub(super) fn forward_hyperlink_activation(
    uri: Option<String>,
    callback: &(dyn Fn(String) + Send + Sync),
) {
    if let Some(uri) = uri {
        callback(uri);
    }
}

pub(super) fn is_terminal_wheel(event: &UiEvent) -> bool {
    matches!(
        event,
        UiEvent::Pointer(pointer)
            if matches!(
                pointer.phase,
                PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. }
            )
    )
}

/// Returns true when the Host gate should suppress delivery of this event.
pub(crate) fn gate_suppresses_event(gate_active: bool, event: &UiEvent) -> bool {
    gate_active
        && !is_terminal_wheel(event)
        && !matches!(event, UiEvent::Focus(FocusEvent::Lost))
        && !matches!(event, UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Cancel)
        && !matches!(event, UiEvent::ImePreedit(preedit) if preedit.text.is_empty())
}

pub(super) fn wakes_redraw_for_routed_input(event: &UiEvent) -> bool {
    matches!(event, UiEvent::Keyboard(KeyboardEvent::KeyDown { .. }))
}
