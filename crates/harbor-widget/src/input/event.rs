use crate::layout::Point;

// ── UiEvent ─────────────────────────────────────────────────────────────────

/// All input events dispatched through the widget tree.
#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    Pointer(PointerEvent),
    /// Synthetic boundary event derived from hit-test path changes.
    PointerBoundary(PointerBoundaryEvent),
    Keyboard(KeyboardEvent),
    /// Transient IME composition text delivered to the focused widget.
    ImePreedit(ImePreedit),
    Focus(FocusEvent),
    /// Delivered only through Runtime::complete_clipboard to the requesting editor.
    Clipboard {
        request: u64,
        result: Result<String, crate::effects::ClipboardEffectError>,
    },
}

/// Pointer enter/leave information delivered independently from pointer buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct PointerBoundaryEvent {
    pub pointer_id: u64,
    pub position: Option<Point>,
    pub kind: PointerBoundaryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerBoundaryKind {
    Enter,
    Leave,
}

// ── PointerEvent ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct PointerEvent {
    pub position: Point,
    pub phase: PointerPhase,
    pub button: PointerButton,
    pub pointer_id: u64,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
    WheelLine { dx: f32, dy: f32 },
    WheelPixel { dx: f32, dy: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Right,
    Middle,
}

// ── KeyboardEvent ───────────────────────────────────────────────────────────

/// Physical location of a key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyLocation {
    #[default]
    Standard,
    Left,
    Right,
    Numpad,
}

/// Platform-neutral keyboard metadata preserved for terminal protocol encoding.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyMetadata {
    pub repeat: bool,
    pub location: KeyLocation,
    pub unshifted_key: Option<char>,
    pub shifted_key: Option<char>,
    pub base_layout_key: Option<char>,
    pub text: Option<String>,
    pub caps_lock: bool,
    pub num_lock: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyboardEvent {
    KeyDown {
        key: Key,
        modifiers: Modifiers,
        metadata: KeyMetadata,
    },
    KeyUp {
        key: Key,
        modifiers: Modifiers,
        metadata: KeyMetadata,
    },
    Ime(String),
}

impl KeyboardEvent {
    /// Constructs a `KeyDown` with default empty [`KeyMetadata`].
    pub fn key_down(key: Key, modifiers: Modifiers) -> Self {
        Self::KeyDown {
            key,
            modifiers,
            metadata: KeyMetadata::default(),
        }
    }

    /// Constructs a `KeyUp` with default empty [`KeyMetadata`].
    pub fn key_up(key: Key, modifiers: Modifiers) -> Self {
        Self::KeyUp {
            key,
            modifiers,
            metadata: KeyMetadata::default(),
        }
    }
}

/// Platform-neutral transient IME composition update.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImePreedit {
    pub text: String,
    /// UTF-8 byte range reported by the platform for the composition caret/selection.
    pub cursor_range: Option<(usize, usize)>,
}

impl ImePreedit {
    pub fn new(text: impl Into<String>, cursor_range: Option<(usize, usize)>) -> Self {
        Self {
            text: text.into(),
            cursor_range,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Tab,
    Enter,
    Space,
    Escape,
    Backspace,
    Insert,
    Delete,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    /// Character emitted from the numeric keypad.
    NumpadCharacter(char),
    /// Enter emitted from the numeric keypad.
    NumpadEnter,
    Character(char),
    CapsLock,
    NumLock,
    ScrollLock,
    PrintScreen,
    Pause,
    Menu,
    ShiftLeft,
    ShiftRight,
    ControlLeft,
    ControlRight,
    AltLeft,
    AltRight,
    SuperLeft,
    SuperRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

// ── FocusEvent ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusEvent {
    /// Focus gained with the default keyboard-visible treatment.
    Gained,
    /// Focus gained via keyboard traversal or a shortcut.
    GainedVisible,
    /// The focus target stayed the same but its visible affordance changed.
    VisibilityChanged(bool),
    Lost,
}

// ── UiEvent helpers ─────────────────────────────────────────────────────────

impl UiEvent {
    /// Returns the pointer_id if this is a Pointer event.
    pub fn pointer_id(&self) -> Option<u64> {
        match self {
            UiEvent::Pointer(pe) => Some(pe.pointer_id),
            _ => None,
        }
    }

    /// Returns true if this is a pointer event with the given phase.
    pub fn is_pointer_phase(&self, phase: PointerPhase) -> bool {
        matches!(self, UiEvent::Pointer(pe) if pe.phase == phase)
    }
}

impl PointerEvent {
    pub fn new(
        position: Point,
        phase: PointerPhase,
        button: PointerButton,
        pointer_id: u64,
    ) -> Self {
        PointerEvent {
            position,
            phase,
            button,
            pointer_id,
            modifiers: Modifiers::default(),
        }
    }

    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_event_construction() {
        let evt = PointerEvent::new(
            Point::new(100.0, 200.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        );
        assert_eq!(evt.position, Point::new(100.0, 200.0));
        assert_eq!(evt.phase, PointerPhase::Down);
        assert_eq!(evt.button, PointerButton::Left);
        assert_eq!(evt.pointer_id, 1);
    }

    #[test]
    fn ui_event_pointer_id() {
        let pe = PointerEvent::new(Point::ZERO, PointerPhase::Move, PointerButton::Left, 42);
        let event = UiEvent::Pointer(pe);
        assert_eq!(event.pointer_id(), Some(42));

        let kb = UiEvent::Keyboard(KeyboardEvent::key_down(Key::Enter, Modifiers::default()));
        assert_eq!(kb.pointer_id(), None);
    }

    #[test]
    fn is_pointer_phase_match() {
        for (phase, mismatch) in [
            (PointerPhase::Up, PointerPhase::Down),
            (
                PointerPhase::WheelLine { dx: 0.0, dy: 10.5 },
                PointerPhase::WheelLine { dx: 0.0, dy: 10.0 },
            ),
            (
                PointerPhase::WheelPixel { dx: 1.0, dy: 40.0 },
                PointerPhase::WheelPixel { dx: 0.0, dy: 40.0 },
            ),
        ] {
            let event = UiEvent::Pointer(PointerEvent::new(
                Point::ZERO,
                phase,
                PointerButton::Left,
                1,
            ));
            assert!(event.is_pointer_phase(phase), "{phase:?}");
            assert!(
                !event.is_pointer_phase(mismatch),
                "{phase:?} vs {mismatch:?}"
            );
        }
    }

    #[test]
    fn modifiers_default() {
        let m = Modifiers::default();
        assert!(!m.shift);
        assert!(!m.ctrl);
        assert!(!m.alt);
        assert!(!m.meta);
    }
}
