//! Terminal-owned boundary vocabulary for render geometry and input events.
//!
//! These types intentionally mirror current `UiEvent` semantics without depending
//! on widget types. Conversions from widget events live outside this crate.

use std::time::Instant;

use harbor_config::{Palette, Rgba};

/// Validated, platform-neutral working-directory metadata reported by OSC 7 or OSC 9;9.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkingDirectoryMetadata {
    pub(crate) host: Option<String>,
    pub(crate) path: String,
}

impl WorkingDirectoryMetadata {
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Validated, platform-neutral semantic prompt marker reported by OSC 133.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellIntegrationMarker {
    /// Prompt start (`OSC 133 ; A`).
    PromptStart,
    /// Prompt end / command input start (`OSC 133 ; B`).
    PromptEnd,
    /// Command executed / command output start (`OSC 133 ; C`).
    CommandExecuted,
    /// Command finished (`OSC 133 ; D [; exit-code]`).
    CommandFinished(Option<i32>),
}

impl ShellIntegrationMarker {
    /// Returns the optional exit code associated with a command finished marker.
    pub const fn exit_code(&self) -> Option<i32> {
        match self {
            Self::CommandFinished(code) => *code,
            _ => None,
        }
    }
}

/// Classification of a completed OSC 133 command mark on the scrollbar.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CommandMarkKind {
    Pass,
    Fail,
}

/// Primary-buffer OSC 133 command mark projected for scrollbar rendering.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ScrollbarCommandMark {
    pub generation: u64,
    pub kind: CommandMarkKind,
}

/// Maximum number of primary-buffer terminal rows pinned in the sticky prompt header.
pub const MAX_STICKY_PROMPT_ROWS: usize = 2;

/// Minimum visible viewport rows required before showing the sticky prompt header.
pub const MIN_STICKY_PROMPT_VIEWPORT_ROWS: usize = 5;

/// Completion status tone for a tracked OSC 133 command duration badge.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CommandDurationStatus {
    Pass,
    Fail,
    Neutral,
}

/// Primary-buffer OSC 133 completed command duration projected for a visible prompt row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct VisibleCommandDuration {
    pub row: usize,
    pub duration_ms: u64,
    pub status: CommandDurationStatus,
}

/// Formats a millisecond command duration compactly (`<1ms`, `42ms`, `1.2s`, `2m 05s`, `1h 05m`).
pub fn format_command_duration(duration_ms: u64) -> String {
    if duration_ms == 0 {
        return "<1ms".to_owned();
    }
    if duration_ms < 1_000 {
        return format!("{duration_ms}ms");
    }
    let tenths = duration_ms.saturating_add(50) / 100;
    if tenths < 600 {
        return format!("{}.{}s", tenths / 10, tenths % 10);
    }
    let total_secs = duration_ms.saturating_add(500) / 1_000;
    if total_secs < 3_600 {
        return format!("{}m {:02}s", total_secs / 60, total_secs % 60);
    }
    let total_mins = total_secs / 60;
    format!("{}h {:02}m", total_mins / 60, total_mins % 60)
}

/// Primary-buffer OSC 133 prompt rows pinned at the top of the viewport while reviewing scrollback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StickyPromptHeader {
    pub command_id: u64,
    pub start_generation: u64,
    pub cols: usize,
    pub rows: Vec<Vec<crate::model::Cell>>,
    pub duration_ms: Option<u64>,
    pub duration_status: Option<CommandDurationStatus>,
}

impl StickyPromptHeader {
    /// Returns the number of pinned physical rows in this header.
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
}

/// Latest primary-buffer shell command execution status derived from OSC 133 (`C` / `D`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandStatus {
    /// A command has started (`OSC 133 ; C`) and has not yet finished (`OSC 133 ; D`).
    Running,
    /// The latest command completed (`OSC 133 ; D [; exit-code]`).
    Finished(Option<i32>),
}

impl CommandStatus {
    /// Merges two optional command statuses by precedence:
    /// `Finished(Some(nonzero)) > Running > Finished(Some(0)) > Finished(None)`.
    pub const fn merge_active(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        const fn rank(status: Option<CommandStatus>) -> u8 {
            match status {
                None => 0,
                Some(CommandStatus::Finished(None)) => 1,
                Some(CommandStatus::Finished(Some(0))) => 2,
                Some(CommandStatus::Running) => 3,
                Some(CommandStatus::Finished(Some(_))) => 4,
            }
        }
        // Preserve the first nonzero exit code when both sides are nonzero.
        if rank(b) > rank(a) { b } else { a }
    }
}

/// Progress indicator state reported by `OSC 9;4;<state>[;<percent>]`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProgressState {
    #[default]
    Hidden,
    Normal(Option<u8>),
    Error(Option<u8>),
    Indeterminate,
    Paused(Option<u8>),
}

/// Validated, bounded terminal notification emitted by `OSC 9` or `OSC 777;notify`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalNotification {
    pub title: Option<String>,
    pub body: String,
}

/// Strict-allowlist program status kind reported by `OSC 7501`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStatusKind {
    Running,
    WaitingInput,
    Idle,
    Error,
}

impl ProgramStatusKind {
    /// Severity rank used to roll up multi-pane tabs and tab groups:
    /// `waiting_input` > `error` > `running` > `idle`.
    pub const fn severity(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Running => 1,
            Self::Error => 2,
            Self::WaitingInput => 3,
        }
    }

    /// Merges two optional active statuses by highest severity, ignoring `Idle`.
    pub const fn merge_active(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        let a = match a {
            Some(Self::Idle) | None => None,
            Some(kind) => Some(kind),
        };
        let b = match b {
            Some(Self::Idle) | None => None,
            Some(kind) => Some(kind),
        };
        match (a, b) {
            (None, other) | (other, None) => other,
            (Some(x), Some(y)) => {
                if y.severity() > x.severity() {
                    Some(y)
                } else {
                    Some(x)
                }
            }
        }
    }
}

/// Validated program status reported by `OSC 7501;<state>[;<message>]`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramStatus {
    pub kind: ProgramStatusKind,
    pub message: Option<String>,
}

/// Validated UTF-8 clipboard text. Construction enforces the fixed byte bound and no NUL.
/// Debug intentionally exposes size only, never clipboard contents.
#[derive(Clone, Eq, PartialEq)]
pub struct ClipboardWrite(String);

impl ClipboardWrite {
    pub const MAX_BYTES: usize = 4_194_304;

    pub fn new(text: String) -> Option<Self> {
        (text.len() <= Self::MAX_BYTES && !text.as_bytes().contains(&0)).then_some(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_text(self) -> String {
        self.0
    }
}

impl std::fmt::Debug for ClipboardWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardWrite")
            .field("bytes", &self.0.len())
            .finish()
    }
}

/// Pending clipboard retention only; the host still owns authorization and OS effects.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ClipboardDelivery {
    /// Replace an unexecuted write with the newest valid write.
    #[default]
    Latest,
    /// Preserve the original pending write until events are drained.
    First,
    /// Drop new writes and release any already pending write.
    Discard,
}

/// Authenticated OSC 7577 v0.6 program-resume event.
///
/// `Debug` intentionally redacts `argv` and `cwd` values so sensitive arguments are not logged.
#[derive(Clone, Eq, PartialEq)]
pub enum Osc7577Event {
    Report {
        pid: u32,
        time: u64,
        argv: Vec<String>,
        cwd: Option<String>,
    },
    Clear {
        pid: u32,
        time: u64,
    },
    Rejected {
        pid: u32,
        time: u64,
    },
}

impl std::fmt::Debug for Osc7577Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Report {
                pid,
                time,
                argv,
                cwd,
            } => f
                .debug_struct("Report")
                .field("pid", pid)
                .field("time", time)
                .field("arg_count", &argv.len())
                .field("has_cwd", &cwd.is_some())
                .finish(),
            Self::Clear { pid, time } => f
                .debug_struct("Clear")
                .field("pid", pid)
                .field("time", time)
                .finish(),
            Self::Rejected { pid, time } => f
                .debug_struct("Rejected")
                .field("pid", pid)
                .field("time", time)
                .finish(),
        }
    }
}

/// Host-neutral side effects produced while parsing terminal output.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TerminalOutputEvent {
    ClipboardWrite(ClipboardWrite),
    TitleChanged(String),
    TitleReset,
    WorkingDirectoryChanged(WorkingDirectoryMetadata),
    WorkingDirectoryReset,
    ShellIntegration(ShellIntegrationMarker),
    ShellIntegrationReset,
    ProgressChanged(ProgressState),
    Notification(TerminalNotification),
    ProgramStatusChanged(ProgramStatus),
    ProgramStatusReset,
    ProgramResume(Osc7577Event),
    /// Bounded host-neutral `OSC 777` extension payload (excluding `notify;`), up to 4096 bytes.
    Osc777Extension(Vec<u8>),
}

/// Terminal-owned visual policy for the startup palette and backdrop fallback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalAppearance {
    palette: Palette,
}

impl TerminalAppearance {
    /// Preserves the legacy construction seam while replacing only the default background.
    pub fn new(rgba: [f32; 4]) -> Self {
        let palette = Palette {
            background: Rgba::new(rgba[0], rgba[1], rgba[2], rgba[3]),
            ..Palette::default()
        };
        Self { palette }
    }

    pub const fn from_palette(palette: Palette) -> Self {
        Self { palette }
    }

    pub const fn palette(self) -> Palette {
        self.palette
    }

    /// Returns the configured terminal background tint.
    pub const fn rgba(self) -> [f32; 4] {
        self.palette.background.components()
    }

    /// Selects the default clear color for the current host environment.
    pub const fn clear_rgba(self, backdrop_available: bool) -> [f32; 4] {
        let rgba = self.rgba();
        if backdrop_available {
            rgba
        } else {
            [rgba[0], rgba[1], rgba[2], 1.0]
        }
    }
}

impl Default for TerminalAppearance {
    fn default() -> Self {
        Self::from_palette(Palette::default())
    }
}

/// Host-neutral scheduling snapshot: immediate redraw need plus optional blink deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameDemand {
    /// True when the host should request a frame before waiting on `deadline`.
    pub redraw_now: bool,
    /// Earliest next cursor-blink phase boundary, when blinking is active.
    pub deadline: Option<Instant>,
    /// False when an ordinary present should be deferred. Default empty demand is eligible.
    pub ordinary_present_eligible: bool,
}

impl FrameDemand {
    /// Empty scheduling demand.
    pub const fn empty() -> Self {
        Self {
            redraw_now: false,
            deadline: None,
            ordinary_present_eligible: true,
        }
    }
}

impl Default for FrameDemand {
    fn default() -> Self {
        Self::empty()
    }
}

/// A terminal render allocation expressed entirely in physical surface coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderTarget {
    /// Physical origin of the allocation within the full surface (pixels).
    pub allocation_origin: (f32, f32),
    /// Physical size of the render allocation (pixels).
    pub allocation_size: (u32, u32),
    /// Full surface dimensions used for NDC normalization.
    pub surface_size: (u32, u32),
    /// Scale used to convert widget logical pointer coordinates to pixels.
    pub scale_factor: f32,
    /// Optional rounded clip `(rect_px [x0, y0, x1, y1], radii_px [tl, tr, br, bl])`
    /// applied directly inside terminal shaders to avoid offscreen mask passes.
    pub rounded_clip: Option<([f32; 4], [f32; 4])>,
    /// When `true`, `rounded_clip` uses binary hard-edge coverage instead of anti-aliasing.
    pub rounded_clip_hard_edge: bool,
}

impl RenderTarget {
    /// Constructs a render target, preserving all supplied values exactly.
    pub fn new(
        allocation_origin: (f32, f32),
        allocation_size: (u32, u32),
        surface_size: (u32, u32),
    ) -> Self {
        Self::new_with_scale(allocation_origin, allocation_size, surface_size, 1.0)
    }

    pub fn new_with_scale(
        allocation_origin: (f32, f32),
        allocation_size: (u32, u32),
        surface_size: (u32, u32),
        scale_factor: f32,
    ) -> Self {
        Self {
            allocation_origin,
            allocation_size,
            surface_size,
            scale_factor: scale_factor.max(0.001),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        }
    }

    /// Attaches a physical-pixel rounded clip `(rect [x0,y0,x1,y1], radii [tl,tr,br,bl])`
    /// so the terminal pipeline can clip directly in its fragment shaders.
    pub fn with_rounded_clip(mut self, clip: Option<([f32; 4], [f32; 4])>) -> Self {
        self.rounded_clip = clip;
        self
    }
    /// Configures whether [`Self::rounded_clip`] uses binary `HardEdge` coverage.
    pub fn with_rounded_clip_hard_edge(mut self, hard_edge: bool) -> Self {
        self.rounded_clip_hard_edge = hard_edge;
        self
    }
}

/// Transient IME composition state. This is presentation-only and is never encoded for the PTY.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// UTF-8 byte range for the platform-reported caret or selection.
    pub cursor_range: Option<(usize, usize)>,
}

impl Preedit {
    pub fn new(text: impl Into<String>, cursor_range: Option<(usize, usize)>) -> Self {
        Self {
            text: text.into(),
            cursor_range,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}
/// The complete platform-independent input message accepted by the terminal engine.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    Keyboard(TerminalKeyboardEvent),
    /// Transient IME composition update; empty text clears the current composition.
    Preedit(Preedit),
    Pointer(TerminalPointerEvent),
    Focus(TerminalFocusEvent),
}

/// Host-neutral effects produced while handling one terminal event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalEventOutcome {
    pub redraw: bool,
    pub capture_pointer: Option<u64>,
    pub release_pointer: Option<u64>,
    pub clipboard_text: Option<String>,
    /// URI requested by a completed local hyperlink click.
    pub hyperlink_activation: Option<String>,
}

/// Physical location of a terminal key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalKeyLocation {
    #[default]
    Standard,
    Left,
    Right,
    Numpad,
}

/// Rich keyboard metadata preserved for Kitty progressive enhancement flags `1..=16`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalKeyMetadata {
    pub repeat: bool,
    pub location: TerminalKeyLocation,
    pub unshifted_key: Option<char>,
    pub shifted_key: Option<char>,
    pub base_layout_key: Option<char>,
    pub text: Option<String>,
}

/// A terminal-relevant keyboard or IME state transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalKeyboardEvent {
    KeyDown {
        key: TerminalKey,
        modifiers: TerminalModifiers,
        metadata: TerminalKeyMetadata,
    },
    KeyUp {
        key: TerminalKey,
        modifiers: TerminalModifiers,
        metadata: TerminalKeyMetadata,
    },
    Ime(String),
}

impl TerminalKeyboardEvent {
    /// Constructs a `KeyDown` with default empty [`TerminalKeyMetadata`].
    pub fn key_down(key: TerminalKey, modifiers: TerminalModifiers) -> Self {
        Self::KeyDown {
            key,
            modifiers,
            metadata: TerminalKeyMetadata::default(),
        }
    }

    /// Constructs a `KeyUp` with default empty [`TerminalKeyMetadata`].
    pub fn key_up(key: TerminalKey, modifiers: TerminalModifiers) -> Self {
        Self::KeyUp {
            key,
            modifiers,
            metadata: TerminalKeyMetadata::default(),
        }
    }
}

/// The finite key vocabulary currently understood by terminal encoding and scrollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKey {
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

impl TerminalKey {
    /// Returns true for standalone modifier and lock keys that do not carry text/command input.
    pub const fn is_modifier_or_lock(self) -> bool {
        matches!(
            self,
            Self::ShiftLeft
                | Self::ShiftRight
                | Self::ControlLeft
                | Self::ControlRight
                | Self::AltLeft
                | Self::AltRight
                | Self::SuperLeft
                | Self::SuperRight
                | Self::CapsLock
                | Self::NumLock
                | Self::ScrollLock
        )
    }
}

/// The modifier state accompanying a terminal key transition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

/// A routed pointer sample delivered to the terminal allocation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalPointerEvent {
    pub position: (f32, f32),
    pub phase: TerminalPointerPhase,
    pub button: TerminalPointerButton,
    pub pointer_id: u64,
    pub modifiers: TerminalModifiers,
}

impl TerminalPointerEvent {
    pub fn new(
        position: (f32, f32),
        phase: TerminalPointerPhase,
        button: TerminalPointerButton,
        pointer_id: u64,
    ) -> Self {
        Self {
            position,
            phase,
            button,
            pointer_id,
            modifiers: TerminalModifiers::default(),
        }
    }

    pub fn with_modifiers(mut self, modifiers: TerminalModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
}

/// The lifecycle or wheel-unit meaning of a pointer sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TerminalPointerPhase {
    Down,
    Move,
    Up,
    Cancel,
    WheelLine { dx: f32, dy: f32 },
    WheelPixel { dx: f32, dy: f32 },
}

/// The pointer button identity preserved at the terminal boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalPointerButton {
    None,
    Left,
    Right,
    Middle,
}

/// A terminal focus transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalFocusEvent {
    Gained,
    Lost,
}

#[cfg(test)]
mod tests {
    use super::FrameDemand;

    #[test]
    fn should_report_eligible_present_when_frame_demand_is_empty() {
        // Arrange / Act
        let empty = FrameDemand::empty();

        // Assert
        assert_eq!(empty, FrameDemand::default());
        assert!(!empty.redraw_now);
        assert!(empty.deadline.is_none());
        assert!(empty.ordinary_present_eligible);
    }

    #[test]
    fn format_command_duration_covers_rounding_boundaries() {
        use super::format_command_duration;
        assert_eq!(format_command_duration(0), "<1ms");
        assert_eq!(format_command_duration(1), "1ms");
        assert_eq!(format_command_duration(42), "42ms");
        assert_eq!(format_command_duration(999), "999ms");
        assert_eq!(format_command_duration(1_000), "1.0s");
        assert_eq!(format_command_duration(1_240), "1.2s");
        assert_eq!(format_command_duration(1_250), "1.3s");
        assert_eq!(format_command_duration(59_949), "59.9s");
        assert_eq!(format_command_duration(59_950), "1m 00s");
        assert_eq!(format_command_duration(60_000), "1m 00s");
        assert_eq!(format_command_duration(135_000), "2m 15s");
        assert_eq!(format_command_duration(3_599_499), "59m 59s");
        assert_eq!(format_command_duration(3_599_500), "1h 00m");
        assert_eq!(format_command_duration(3_900_000), "1h 05m");
    }
}
