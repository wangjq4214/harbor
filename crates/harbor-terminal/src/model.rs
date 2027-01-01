//! Terminal protocol and screen-state types.

use harbor_config::Color;
use std::borrow::Cow;
use std::sync::Arc;

// ── CellAttrs ─────────────────────────────────────────────────────────────────

/// An explicit SGR underline, independent of hyperlink fallback and color.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum UnderlineStyle {
    #[default]
    Off = 0,
    Single = 1,
    Double = 2,
    Curly = 3,
    Dotted = 4,
    Dashed = 5,
}

impl UnderlineStyle {
    pub(crate) fn from_sgr(code: usize) -> Option<Self> {
        Some(match code {
            0 => Self::Off,
            1 => Self::Single,
            2 => Self::Double,
            3 => Self::Curly,
            4 => Self::Dotted,
            5 => Self::Dashed,
            _ => return None,
        })
    }
}

/// Text attributes plus one authoritative underline style.
/// The legacy UNDERLINE selector accesses the style; it is not a second flag.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CellAttrs(u16);

impl CellAttrs {
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const BLINK: u16 = 1 << 4;
    pub const INVERSE: u16 = 1 << 5;
    pub const STRIKETHROUGH: u16 = 1 << 6;
    /// Presentation only: source text and background remain intact.
    pub const CONCEAL: u16 = 1 << 7;
    pub const OVERLINE: u16 = 1 << 11;
    const UNDERLINE_MASK: u16 = 7 << 8;

    /// Wraps raw attribute bitflags serialized across process boundaries.
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw attribute bitflags.
    pub const fn raw(self) -> u16 {
        self.0
    }

    pub fn underline_style(self) -> UnderlineStyle {
        UnderlineStyle::from_sgr(usize::from((self.0 & Self::UNDERLINE_MASK) >> 8))
            .expect("underline bits are only written by set_underline_style")
    }

    pub fn set_underline_style(&mut self, style: UnderlineStyle) {
        self.0 = (self.0 & !Self::UNDERLINE_MASK) | ((style as u16) << 8);
    }

    pub fn contains(self, bits: u16) -> bool {
        self.0 & (bits & !(Self::UNDERLINE | Self::UNDERLINE_MASK)) != 0
            || (bits & Self::UNDERLINE != 0 && self.underline_style() != UnderlineStyle::Off)
    }
    pub fn set(&mut self, bits: u16) {
        self.0 |= bits & !(Self::UNDERLINE | Self::UNDERLINE_MASK);
        if bits & Self::UNDERLINE != 0 {
            self.set_underline_style(UnderlineStyle::Single);
        }
    }
    pub fn toggle(&mut self, bits: u16) {
        self.0 ^= bits & !(Self::UNDERLINE | Self::UNDERLINE_MASK);
        if bits & Self::UNDERLINE != 0 {
            self.set_underline_style(if self.underline_style() == UnderlineStyle::Off {
                UnderlineStyle::Single
            } else {
                UnderlineStyle::Off
            });
        }
    }
    pub fn clear(&mut self, bits: u16) {
        self.0 &= !(bits & !(Self::UNDERLINE | Self::UNDERLINE_MASK));
        if bits & Self::UNDERLINE != 0 {
            self.set_underline_style(UnderlineStyle::Off);
        }
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Compact screen-local identity for an OSC 8 hyperlink.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct HyperlinkId(std::num::NonZeroU32);

impl HyperlinkId {
    pub(crate) const fn from_nonzero(value: std::num::NonZeroU32) -> Self {
        Self(value)
    }

    /// Reconstructs a screen-local hyperlink ID from a non-zero u32.
    pub const fn from_u32(value: u32) -> Option<Self> {
        match std::num::NonZeroU32::new(value) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Returns the underlying non-zero u32 value.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Returns whether a character is a Unicode variation selector.
pub(crate) const fn is_selector(ch: char) -> bool {
    matches!(ch, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

// ── Cell ──────────────────────────────────────────────────────────────────────

/// Fixed UTF-8 source-byte ceiling, including the leading scalar (ADR 0075).
pub(crate) const MAX_TEXT_UNIT_BYTES: usize = 1024;

/// Bounded admission bookkeeping, not retained or recoverable source text.
/// Cloning a cell preserves this state; replacing its text resets it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextUnitOverflow {
    // None before overflow; afterwards remember only the latest input tail.
    tail_is_zwj: Option<bool>,
}

impl TextUnitOverflow {
    /// Reconstructs overflow bookkeeping from serialized state.
    pub const fn from_tail_is_zwj(tail_is_zwj: Option<bool>) -> Self {
        Self { tail_is_zwj }
    }

    /// Returns the retained overflow tail state, if overflow occurred.
    pub const fn tail_is_zwj(self) -> Option<bool> {
        self.tail_is_zwj
    }
}

/// Cold, infrequently populated per-cell metadata boxed out of `Cell` to keep
/// the primary grid cell compact (`<= 32` bytes).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CellExtra {
    /// Original trailing scalars, never including a synthetic presentation cue.
    pub suffix: String,
    /// Overflow recognition state; content consumers use only `ch` and `suffix`.
    pub text_overflow: TextUnitOverflow,
    /// Independent underline color; Default follows the effective foreground.
    pub underline_color: Color,
    /// Screen-local OSC 8 hyperlink identity, if any.
    pub hyperlink: Option<HyperlinkId>,
}

impl Default for CellExtra {
    fn default() -> Self {
        Self {
            suffix: String::new(),
            text_overflow: TextUnitOverflow::default(),
            underline_color: Color::Default,
            hyperlink: None,
        }
    }
}

impl CellExtra {
    /// Returns true when every cold field holds its default value.
    #[inline]
    pub fn is_default(&self) -> bool {
        self.suffix.is_empty()
            && self.text_overflow == TextUnitOverflow::default()
            && self.underline_color == Color::Default
            && self.hyperlink.is_none()
    }

    /// Wraps non-default extra metadata into `Some(Arc::new(self))`, collapsing default values to `None`.
    #[inline]
    pub fn into_option(self) -> Option<Arc<Self>> {
        if self.is_default() {
            None
        } else {
            Some(Arc::new(self))
        }
    }
}

/// One visible terminal grid cell.
#[derive(Clone, Debug, Eq)]
pub struct Cell {
    /// Leading scalar; retained source after it is stored in `suffix`.
    pub ch: char,
    /// Assigned grid width of this text unit (zero for a wide continuation).
    pub width: u8,
    /// An isolated combining mark needs a display-only dotted-circle cue.
    pub isolated_mark: bool,
    /// True when this cell is the hidden trailing half of a double-width character.
    pub wide_continuation: bool,
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Text style attributes.
    pub attrs: CellAttrs,
    /// True if this character is protected against selective erasure (DECSCA).
    pub protected: bool,
    /// Shared copy-on-write cold metadata (`suffix`, `text_overflow`, `underline_color`, `hyperlink`).
    pub extra: Option<Arc<CellExtra>>,
}

impl PartialEq for Cell {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.ch == other.ch
            && self.width == other.width
            && self.isolated_mark == other.isolated_mark
            && self.wide_continuation == other.wide_continuation
            && self.fg == other.fg
            && self.bg == other.bg
            && self.attrs == other.attrs
            && self.protected == other.protected
            && match (&self.extra, &other.extra) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                (Some(a), None) | (None, Some(a)) => a.is_default(),
            }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            width: 1,
            isolated_mark: false,
            wide_continuation: false,
            fg: Color::Default,
            bg: Color::Default,
            attrs: CellAttrs::default(),
            protected: false,
            extra: None,
        }
    }
}

impl Cell {
    #[inline]
    fn extra_mut(&mut self) -> &mut CellExtra {
        Arc::make_mut(
            self.extra
                .get_or_insert_with(|| Arc::new(CellExtra::default())),
        )
    }

    /// Trailing scalars stored for this cell (empty when no extra metadata is allocated).
    #[inline]
    pub fn suffix(&self) -> &str {
        self.extra.as_deref().map_or("", |e| e.suffix.as_str())
    }

    #[inline]
    pub fn suffix_capacity(&self) -> usize {
        self.extra.as_deref().map_or(0, |e| e.suffix.capacity())
    }

    #[inline]
    pub fn push_suffix(&mut self, ch: char) {
        self.extra_mut().suffix.push(ch);
    }

    #[inline]
    pub fn push_suffix_str(&mut self, s: &str) {
        if !s.is_empty() {
            self.extra_mut().suffix.push_str(s);
        }
    }

    #[inline]
    pub fn set_suffix(&mut self, suffix: String) {
        if suffix.is_empty() {
            self.clear_suffix();
        } else {
            self.extra_mut().suffix = suffix;
        }
    }

    #[inline]
    pub fn clear_suffix(&mut self) {
        if self.extra.as_deref().is_some_and(|e| !e.suffix.is_empty()) {
            let extra = Arc::make_mut(self.extra.as_mut().expect("checked Some"));
            extra.suffix.clear();
            if extra.is_default() {
                self.extra = None;
            }
        }
    }

    #[inline]
    pub fn underline_color(&self) -> Color {
        self.extra
            .as_deref()
            .map_or(Color::Default, |e| e.underline_color)
    }

    #[inline]
    pub fn set_underline_color(&mut self, color: Color) {
        if color == Color::Default {
            if self
                .extra
                .as_deref()
                .is_some_and(|e| e.underline_color != Color::Default)
            {
                let extra = Arc::make_mut(self.extra.as_mut().expect("checked Some"));
                extra.underline_color = Color::Default;
                if extra.is_default() {
                    self.extra = None;
                }
            }
        } else if self.underline_color() != color {
            self.extra_mut().underline_color = color;
        }
    }

    #[inline]
    pub fn hyperlink(&self) -> Option<HyperlinkId> {
        self.extra.as_deref().and_then(|e| e.hyperlink)
    }

    #[inline]
    pub fn set_hyperlink(&mut self, link: Option<HyperlinkId>) {
        if link.is_none() {
            if self.extra.as_deref().is_some_and(|e| e.hyperlink.is_some()) {
                let extra = Arc::make_mut(self.extra.as_mut().expect("checked Some"));
                extra.hyperlink = None;
                if extra.is_default() {
                    self.extra = None;
                }
            }
        } else if self.hyperlink() != link {
            self.extra_mut().hyperlink = link;
        }
    }

    #[inline]
    pub fn text_overflow(&self) -> TextUnitOverflow {
        self.extra
            .as_deref()
            .map_or_else(TextUnitOverflow::default, |e| e.text_overflow)
    }

    #[inline]
    pub fn set_text_overflow(&mut self, overflow: TextUnitOverflow) {
        if overflow == TextUnitOverflow::default() {
            if self
                .extra
                .as_deref()
                .is_some_and(|e| e.text_overflow != TextUnitOverflow::default())
            {
                let extra = Arc::make_mut(self.extra.as_mut().expect("checked Some"));
                extra.text_overflow = overflow;
                if extra.is_default() {
                    self.extra = None;
                }
            }
        } else if self.text_overflow() != overflow {
            self.extra_mut().text_overflow = overflow;
        }
    }

    pub(crate) fn can_extend_text(&self, ch: char) -> bool {
        let Some(extra) = self.extra.as_deref() else {
            return true;
        };
        extra.text_overflow.tail_is_zwj.is_none()
            && extra.suffix.len() <= MAX_TEXT_UNIT_BYTES - self.ch.len_utf8() - ch.len_utf8()
    }

    pub(crate) fn input_ends_with_zwj(&self) -> bool {
        let Some(extra) = self.extra.as_deref() else {
            return false;
        };
        extra
            .text_overflow
            .tail_is_zwj
            .unwrap_or_else(|| extra.suffix.ends_with('\u{200d}'))
    }

    pub(crate) fn discard_text_extension(&mut self, ch: char) {
        self.extra_mut().text_overflow.tail_is_zwj = Some(ch == '\u{200d}');
    }

    /// Grid width, including legacy callers constructing a wide `ch` directly.
    #[inline]
    pub fn grid_width(&self) -> u8 {
        if self.width == 1
            && !self.ch.is_ascii()
            && unicode_width::UnicodeWidthChar::width(self.ch) == Some(2)
        {
            2
        } else {
            self.width
        }
    }

    pub fn raw_text(&self) -> String {
        if self.wide_continuation {
            return String::new();
        }
        let mut text = self.ch.to_string();
        text.push_str(self.suffix());
        text
    }

    /// The hidden trailing half of a double-width unit painted with `base`'s style.
    pub(crate) fn wide_continuation_of(base: &Cell) -> Self {
        let extra = base.extra.as_deref().and_then(|e| {
            CellExtra {
                underline_color: e.underline_color,
                hyperlink: e.hyperlink,
                ..CellExtra::default()
            }
            .into_option()
        });
        Self {
            ch: ' ',
            width: 0,
            isolated_mark: false,
            wide_continuation: true,
            fg: base.fg,
            bg: base.bg,
            attrs: base.attrs,
            protected: base.protected,
            extra,
        }
    }

    /// Whether a blank carries normally visible styling worth retaining.
    ///
    /// Underlines/overlines paint spaces; hyperlink fallback and strike do not.
    /// Background and inverse video also paint the cell rectangle. Conceal is
    /// deliberately ignored here: hidden styled contents remain retained.
    pub(crate) fn is_visibly_meaningful_blank(&self) -> bool {
        self.ch == ' '
            && (self.bg != Color::Default
                || self
                    .attrs
                    .contains(CellAttrs::INVERSE | CellAttrs::UNDERLINE | CellAttrs::OVERLINE))
    }

    /// Whether a cell paints no glyph, suffix, wide marker, background,
    /// decoration, or hyperlink on screen.
    ///
    /// Unlike [`Self::is_visibly_meaningful_blank`], this includes strikethrough
    /// and hyperlinks because it is used for visual placement (sticky prompts
    /// and duration pills) rather than reflow blank retention.
    pub(crate) fn is_visually_blank(&self) -> bool {
        self.ch == ' '
            && self.suffix().is_empty()
            && !self.isolated_mark
            && !self.wide_continuation
            && self.bg == Color::Default
            && !self.attrs.contains(CellAttrs::INVERSE)
            && !self.attrs.contains(CellAttrs::STRIKETHROUGH)
            && !self.attrs.contains(CellAttrs::OVERLINE)
            && self.attrs.underline_style() == UnderlineStyle::Off
            && self.hyperlink().is_none()
    }

    /// Sets the public cell fields and clears any screen-local hyperlink identity.
    pub fn set(&mut self, ch: char, fg: Color, bg: Color, attrs: CellAttrs, protected: bool) {
        self.set_with_hyperlink(ch, fg, bg, attrs, protected, None);
    }

    pub(crate) fn set_with_hyperlink(
        &mut self,
        ch: char,
        fg: Color,
        bg: Color,
        attrs: CellAttrs,
        protected: bool,
        hyperlink: Option<HyperlinkId>,
    ) {
        self.ch = ch;
        self.width = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .clamp(1, 2) as u8;
        self.isolated_mark = false;
        self.wide_continuation = false;
        self.fg = fg;
        self.bg = bg;
        self.attrs = attrs;
        self.protected = protected;
        self.extra = hyperlink.map(|link| {
            Arc::new(CellExtra {
                hyperlink: Some(link),
                ..CellExtra::default()
            })
        });
    }

    /// Applies a single SGR (Select Graphic Rendition) code to this cell,
    /// mutating foreground, background, attributes, and protection in place.
    pub fn apply_sgr(&mut self, code: usize) {
        let mut underline_color = self.underline_color();
        apply_scalar_sgr(
            code,
            &mut self.fg,
            &mut self.bg,
            &mut self.attrs,
            &mut underline_color,
        );
        self.set_underline_color(underline_color);
        if code == 0 {
            self.protected = false;
        }
    }

    /// Toggles a single SGR attribute on this cell (used by DECRARA).
    /// Only supports attribute codes (bold, dim, italic, underline, blink,
    /// inverse, strikethrough); color codes are silently ignored.
    pub fn toggle_sgr(&mut self, code: usize) {
        match code {
            1 => self.attrs.toggle(CellAttrs::BOLD),
            2 => self.attrs.toggle(CellAttrs::DIM),
            3 => self.attrs.toggle(CellAttrs::ITALIC),
            4 => self.attrs.toggle(CellAttrs::UNDERLINE),
            5 => self.attrs.toggle(CellAttrs::BLINK),
            7 => self.attrs.toggle(CellAttrs::INVERSE),
            9 => self.attrs.toggle(CellAttrs::STRIKETHROUGH),
            _ => {}
        }
    }
}

/// Applies one scalar SGR styling code, without changing protection or hyperlink lifetime.
/// Parameter-list forms (styled underlines and extended colors) remain parser-owned.
pub(crate) fn apply_scalar_sgr(
    code: usize,
    fg: &mut Color,
    bg: &mut Color,
    attrs: &mut CellAttrs,
    underline_color: &mut Color,
) {
    match code {
        0 => {
            *fg = Color::Default;
            *bg = Color::Default;
            *attrs = CellAttrs::default();
            *underline_color = Color::Default;
        }
        1 => attrs.set(CellAttrs::BOLD),
        2 => attrs.set(CellAttrs::DIM),
        3 => attrs.set(CellAttrs::ITALIC),
        4 => attrs.set(CellAttrs::UNDERLINE),
        5 => attrs.set(CellAttrs::BLINK),
        7 => attrs.set(CellAttrs::INVERSE),
        8 => attrs.set(CellAttrs::CONCEAL),
        9 => attrs.set(CellAttrs::STRIKETHROUGH),
        21 => attrs.set_underline_style(UnderlineStyle::Double),
        22 => attrs.clear(CellAttrs::BOLD | CellAttrs::DIM),
        23 => attrs.clear(CellAttrs::ITALIC),
        24 => attrs.clear(CellAttrs::UNDERLINE),
        25 => attrs.clear(CellAttrs::BLINK),
        27 => attrs.clear(CellAttrs::INVERSE),
        28 => attrs.clear(CellAttrs::CONCEAL),
        29 => attrs.clear(CellAttrs::STRIKETHROUGH),
        30..=37 => *fg = Color::Named((code - 30) as u8),
        40..=47 => *bg = Color::Named((code - 40) as u8),
        39 => *fg = Color::Default,
        49 => *bg = Color::Default,
        53 => attrs.set(CellAttrs::OVERLINE),
        55 => attrs.clear(CellAttrs::OVERLINE),
        59 => *underline_color = Color::Default,
        90..=97 => *fg = Color::Bright((code - 90) as u8),
        100..=107 => *bg = Color::Bright((code - 100) as u8),
        _ => {}
    }
}

// ── CursorShape ───────────────────────────────────────────────────────────────

pub use harbor_config::CursorShape;
#[cfg(feature = "render-pipeline")]
pub use harbor_config::UnfocusedCursorStyle;

/// Parameter for DECSCUSR (CSI Ps SP q) — cursor style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorStyleArg {
    /// Ps = 0 or 1: blinking block (default).
    #[default]
    BlinkingBlock,
    /// Ps = 2: steady (non-blinking) block.
    SteadyBlock,
    /// Ps = 3: blinking underline.
    BlinkingUnderline,
    /// Ps = 4: steady underline.
    SteadyUnderline,
    /// Ps = 5: blinking bar.
    BlinkingBar,
    /// Ps = 6: steady bar.
    SteadyBar,
}

impl CursorStyleArg {
    /// Convert from a DECSCUSR Ps parameter, falling back to `BlinkingBlock`.
    pub fn from_param(ps: usize) -> Self {
        match ps {
            0 | 1 => Self::BlinkingBlock,
            2 => Self::SteadyBlock,
            3 => Self::BlinkingUnderline,
            4 => Self::SteadyUnderline,
            5 => Self::BlinkingBar,
            6 => Self::SteadyBar,
            _ => Self::default(),
        }
    }
}

/// Parameter for DECSCA (CSI Ps " q) — character protection mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CharacterProtection {
    /// Ps = 0 or 2: subsequent characters are NOT protected.
    #[default]
    Unprotected,
    /// Ps = 1: subsequent characters are protected from selective erase.
    Protected,
}

impl CharacterProtection {
    /// Convert from a DECSCA Ps parameter, falling back to `Unprotected`.
    pub fn from_param(ps: usize) -> Self {
        match ps {
            1 => Self::Protected,
            _ => Self::Unprotected,
        }
    }
}

// ── SelectionBounds ───────────────────────────────────────────────────────────

/// Geometry and copy semantics of a text selection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectionMode {
    /// Reading-order span from `(start_row, start_col)` to `(end_row, end_col)`.
    #[default]
    Linear,
    /// Rectangular block covering `start_row..=end_row` × `start_col..=end_col`.
    Block,
}

/// Display-coordinate bounds of a text selection, inclusive.
/// `start_row` / `end_row` are **generations** (stable scrollback coordinates).
/// For [`SelectionMode::Linear`], bounds are in row-major reading order.
/// For [`SelectionMode::Block`], `start_row <= end_row` and `start_col <= end_col`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SelectionBounds {
    pub start_row: u64,
    pub start_col: usize,
    pub end_row: u64,
    pub end_col: usize,
    pub mode: SelectionMode,
}

impl SelectionBounds {
    pub const fn linear(start_row: u64, start_col: usize, end_row: u64, end_col: usize) -> Self {
        Self {
            start_row,
            start_col,
            end_row,
            end_col,
            mode: SelectionMode::Linear,
        }
    }

    pub const fn block(start_row: u64, start_col: usize, end_row: u64, end_col: usize) -> Self {
        Self {
            start_row,
            start_col,
            end_row,
            end_col,
            mode: SelectionMode::Block,
        }
    }
}

// ── DirtyRange ────────────────────────────────────────────────────────────────

/// Dirty cell range in character-cell coordinate space.
///
/// `start_col` is inclusive, `end_col` is exclusive: `[start_col, end_col)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRange {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
}

// ── TerminalSize ──────────────────────────────────────────────────────────────

pub use harbor_pty::TerminalSize;

// ── InputModes ────────────────────────────────────────────────────────────────

/// VT mouse-reporting mode selected by DEC private modes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MouseTrackingMode {
    #[default]
    Disabled,
    Button,
    ButtonMotion,
    AnyMotion,
}

/// Effective wire encoding, independent of mouse tracking eligibility.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MouseEncoding {
    #[default]
    Legacy,
    Utf8,
    Urxvt,
    Sgr,
    SgrPixel,
}

/// Kitty keyboard progressive enhancement flag bits (Spec 0057 / ADR 0117).
pub const KITTY_KEYBOARD_FLAG_DISAMBIGUATE: u8 = 1 << 0;
pub const KITTY_KEYBOARD_FLAG_REPORT_EVENTS: u8 = 1 << 1;
pub const KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES: u8 = 1 << 2;
pub const KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS: u8 = 1 << 3;
pub const KITTY_KEYBOARD_FLAG_REPORT_TEXT: u8 = 1 << 4;
/// Bitmask of all 5 defined Kitty keyboard progressive enhancement flags (`1..=31`).
pub const KITTY_KEYBOARD_FLAGS_MASK: u8 = KITTY_KEYBOARD_FLAG_DISAMBIGUATE
    | KITTY_KEYBOARD_FLAG_REPORT_EVENTS
    | KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES
    | KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS
    | KITTY_KEYBOARD_FLAG_REPORT_TEXT;
/// Strictly masks advertised (`CSI ? u`) and active (`InputModes`) Kitty keyboard flags
/// to implemented progressive enhancement bits.
pub const IMPLEMENTED_KITTY_KEYBOARD_FLAGS: u8 = KITTY_KEYBOARD_FLAGS_MASK;

/// Lightweight snapshot of terminal modes that affect input encoding.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InputModes {
    pub application_cursor: bool,
    pub application_keypad: bool,
    pub bracketed_paste: bool,
    pub mouse_tracking: MouseTrackingMode,
    pub mouse_sgr: bool,
    pub mouse_utf8: bool,
    pub mouse_urxvt: bool,
    pub mouse_sgr_pixel: bool,
    pub kitty_keyboard_flags: u8,
    pub modify_other_keys: u8,
    pub win32_input_mode: bool,
}

impl InputModes {
    /// Selects retained encoding flags in DEC mode priority, not command order.
    pub fn mouse_encoding(&self) -> MouseEncoding {
        if self.mouse_sgr_pixel {
            MouseEncoding::SgrPixel
        } else if self.mouse_sgr {
            MouseEncoding::Sgr
        } else if self.mouse_urxvt {
            MouseEncoding::Urxvt
        } else if self.mouse_utf8 {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Legacy
        }
    }

    /// Returns raw pasted bytes, framed with bracketed-paste markers when enabled.
    pub fn paste<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        if !self.bracketed_paste {
            return Cow::Borrowed(text);
        }
        let mut bytes = Vec::with_capacity(text.len() + b"\x1b[200~".len() + b"\x1b[201~".len());
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(text);
        bytes.extend_from_slice(b"\x1b[201~");
        Cow::Owned(bytes)
    }
}

// ── PasteDisposition ──────────────────────────────────────────────────────────

/// Disposition of a paste operation after checking multi-line and bracketed-paste state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PasteDisposition {
    /// Send directly to PTY — no confirmation needed.
    SendDirect,
    /// Confirmation required; holds the raw paste text.
    Confirm { raw_text: String },
}

impl PasteDisposition {
    /// Determines the paste disposition from InputModes and clipboard text.
    ///
    /// Returns `SendDirect` when bracketed paste is ON or the text has at most
    /// one meaningful line (after trimming trailing newlines). Returns `Confirm`
    /// when bracketed paste is OFF and the text contains real newlines.
    pub fn decide(modes: InputModes, text: &str) -> Self {
        if modes.bracketed_paste || !should_confirm_multiline(text) {
            PasteDisposition::SendDirect
        } else {
            PasteDisposition::Confirm {
                raw_text: text.to_owned(),
            }
        }
    }
}

// ── AltScreenAction ───────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltScreenAction {
    Enter { clear: bool },
    Exit,
}

// ── Utility functions ─────────────────────────────────────────────────────────

/// Returns `true` when `text` contains at least one newline after recursively
/// trimming all trailing newline sequences (`\r\n`, `\n`, `\r`).
///
/// Single-line text (with or without trailing newlines) and text that becomes
/// empty after trimming are not multi-line.
pub fn should_confirm_multiline(text: &str) -> bool {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    trimmed.contains('\n') || trimmed.contains('\r')
}

/// Escapes C0 control characters (U+0000–U+001F) and DEL (U+007F) in a single
/// line to visible Unicode markers. Tab is rendered as `→`. All other C0 chars
/// use the Unicode Control Pictures block (U+2400 + byte value). DEL uses U+2421.
///
/// LF (`\n`) and CR (`\r`) pass through unchanged — the caller is responsible
/// for line splitting; this function receives individual lines that should not
/// contain line-break characters.
pub fn safe_preview_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        match ch {
            '\t' => out.push('\u{2192}'), // →
            // LF and CR pass through (caller splits lines, not us)
            '\n' | '\r' => out.push(ch),
            c if (c as u32) <= 0x1F => {
                out.push(char::from_u32(0x2400 + c as u32).unwrap_or('?'));
            }
            '\x7F' => out.push('\u{2421}'), // ␡
            other => out.push(other),
        }
    }
    out
}

// ── Terminal worker contract ────────────────────────────────────────────────

/// Complete terminal state exchanged between the terminal model and the UI.
///
/// This is intentionally a domain snapshot. It contains no GPU handles, UVs,
/// or buffer offsets; the renderer derives its own projection from this data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalSnapshot {
    pub rows: usize,
    pub cols: usize,
    pub cells: crate::snapshot::SnapshotCells,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    pub cursor_blink: bool,
    pub cursor_shape: CursorShape,
    pub scroll_count: usize,
    pub view_offset: usize,
    pub history_start: u64,
    /// Soft-wrap marker for each currently displayed row.
    pub wrapped: Vec<bool>,
    pub is_alt: bool,
    pub input_modes: InputModes,
    pub dirty_ranges: Vec<DirtyRange>,
}

impl TerminalSnapshot {
    /// Returns a contiguous slice of cells for display `row`.
    #[inline]
    pub fn row(&self, row: usize) -> &[Cell] {
        self.cells.row_slice(row, self.cols)
    }

    /// Returns a reference to the cell at `(row, col)` in display coordinates.
    #[inline]
    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.row(row)[col]
    }

    /// Returns the character at `(row, col)` in display coordinates.
    #[inline]
    pub fn cell_char(&self, row: usize, col: usize) -> char {
        self.cells[row * self.cols + col].ch
    }

    /// Returns the oldest visible generation in the current scrollback offset.
    #[inline]
    pub const fn view_start_generation(&self) -> u64 {
        self.history_start + self.scroll_count.saturating_sub(self.view_offset) as u64
    }

    /// Returns the cell at the given scrollback generation and column.
    #[inline]
    pub fn cell_at_generation(&self, generation: u64, col: usize) -> Option<&Cell> {
        let visible_start = self.view_start_generation();
        let row = generation.checked_sub(visible_start)? as usize;
        if row >= self.rows || col >= self.cols {
            return None;
        }
        self.cells.get(row * self.cols + col)
    }

    /// Returns whether a visible generation continues the logical line above.
    pub fn is_wrapped_at_generation(&self, generation: u64) -> bool {
        let visible_start = self.view_start_generation();
        let row = generation
            .checked_sub(visible_start)
            .map(|row| row as usize);
        row.and_then(|row| self.wrapped.get(row))
            .copied()
            .unwrap_or(false)
    }
}

/// Damage carried by a complete update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateDamage {
    /// The listed ranges are sufficient for an incremental renderer upload.
    Ranges(Vec<DirtyRange>),
    /// The renderer must upload the complete visible grid.
    FullUpload,
}

#[cfg(test)]
mod tests {
    use super::{Color, CursorShape, CursorStyleArg};
    use harbor_config::{Palette, Rgba};

    #[test]
    fn cursor_shape_default_is_block() {
        assert_eq!(CursorShape::default(), CursorShape::Block);
    }

    #[test]
    fn cursor_style_from_param_maps_canonical_values() {
        assert_eq!(CursorStyleArg::from_param(0), CursorStyleArg::BlinkingBlock);
        assert_eq!(CursorStyleArg::from_param(1), CursorStyleArg::BlinkingBlock);
        assert_eq!(CursorStyleArg::from_param(2), CursorStyleArg::SteadyBlock);
        assert_eq!(
            CursorStyleArg::from_param(3),
            CursorStyleArg::BlinkingUnderline
        );
        assert_eq!(
            CursorStyleArg::from_param(4),
            CursorStyleArg::SteadyUnderline
        );
        assert_eq!(CursorStyleArg::from_param(5), CursorStyleArg::BlinkingBar);
        assert_eq!(CursorStyleArg::from_param(6), CursorStyleArg::SteadyBar);
        assert_eq!(
            CursorStyleArg::from_param(99),
            CursorStyleArg::BlinkingBlock
        );
    }

    #[test]
    fn rgba_parses_six_and_eight_digit_hex() {
        assert_eq!("#Aa10fF".parse(), Ok(Rgba::from_rgb8(0xaa, 0x10, 0xff)));
        assert_eq!(
            "#5C331440".parse(),
            Ok(Rgba::from_rgba8(0x5c, 0x33, 0x14, 0x40))
        );
        assert!("5C3314".parse::<Rgba>().is_err());
        assert!("#12345".parse::<Rgba>().is_err());
        assert!("#GG0000".parse::<Rgba>().is_err());
        assert!("#aééx".parse::<Rgba>().is_err());
    }
    #[test]
    fn default_palette_preserves_translucent_cursor() {
        assert_eq!(
            Palette::default().cursor,
            Rgba::from_rgba8(0xf5, 0xe0, 0xdc, 204)
        );
    }

    #[test]
    fn palette_resolves_semantic_and_low_index_colors() {
        let mut palette = Palette {
            foreground: Rgba::from_rgb8(1, 2, 3),
            ..Palette::default()
        };
        palette.normal[2] = Rgba::from_rgb8(4, 5, 6);
        palette.bright[2] = Rgba::from_rgb8(7, 8, 9);

        assert_eq!(
            palette.resolve(Color::Default),
            Rgba::from_rgb8(1, 2, 3).components()
        );
        assert_eq!(
            palette.resolve(Color::Named(2)),
            Rgba::from_rgb8(4, 5, 6).components()
        );
        assert_eq!(
            palette.resolve(Color::Bright(2)),
            Rgba::from_rgb8(7, 8, 9).components()
        );
        assert_eq!(
            palette.resolve(Color::Indexed(2)),
            Rgba::from_rgb8(4, 5, 6).components()
        );
        assert_eq!(
            palette.resolve(Color::Indexed(10)),
            Rgba::from_rgb8(7, 8, 9).components()
        );
    }

    #[test]
    fn palette_preserves_extended_index_formulas_and_truecolor() {
        let palette = Palette::default();
        assert_eq!(palette.resolve(Color::Indexed(16)), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(palette.resolve(Color::Indexed(231)), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(
            palette.resolve(Color::Indexed(232)),
            [8.0 / 255.0, 8.0 / 255.0, 8.0 / 255.0, 1.0]
        );
        assert_eq!(
            palette.resolve(Color::Rgb(10, 20, 30)),
            Rgba::from_rgb8(10, 20, 30).components()
        );
    }

    #[test]
    fn cell_stays_compact() {
        assert_eq!(std::mem::size_of::<super::Cell>(), 32);
    }

    #[test]
    fn cell_extra_arc_shares_on_clone_and_isolates_mutations() {
        use std::sync::Arc;

        let link1 = super::HyperlinkId::from_u32(1).unwrap();
        let link2 = super::HyperlinkId::from_u32(2).unwrap();
        let mut base = super::Cell {
            ch: 'e',
            ..super::Cell::default()
        };
        base.set_suffix("\u{301}".to_owned());
        base.set_underline_color(Color::Indexed(3));
        base.set_hyperlink(Some(link1));
        base.set_text_overflow(super::TextUnitOverflow::from_tail_is_zwj(Some(false)));

        let cloned = base.clone();
        assert!(Arc::ptr_eq(
            base.extra.as_ref().unwrap(),
            cloned.extra.as_ref().unwrap()
        ));
        assert_eq!(base, cloned);

        // No-op default setters on a clean field do not detach; setting a distinct
        // value clones on write without affecting the sibling.
        let mut s = base.clone();
        s.push_suffix('\u{302}');
        assert_eq!(base.suffix(), "\u{301}");
        assert_eq!(s.suffix(), "\u{301}\u{302}");
        assert!(!Arc::ptr_eq(
            base.extra.as_ref().unwrap(),
            s.extra.as_ref().unwrap()
        ));

        let mut s2 = base.clone();
        s2.set_suffix("\u{308}".to_owned());
        assert_eq!(base.suffix(), "\u{301}");
        assert_eq!(s2.suffix(), "\u{308}");

        let mut s3 = base.clone();
        s3.clear_suffix();
        assert_eq!(base.suffix(), "\u{301}");
        assert_eq!(s3.suffix(), "");

        let mut u = base.clone();
        u.set_underline_color(Color::Indexed(5));
        assert_eq!(base.underline_color(), Color::Indexed(3));
        assert_eq!(u.underline_color(), Color::Indexed(5));

        let mut h = base.clone();
        h.set_hyperlink(Some(link2));
        assert_eq!(base.hyperlink(), Some(link1));
        assert_eq!(h.hyperlink(), Some(link2));

        let mut o = base.clone();
        o.set_text_overflow(super::TextUnitOverflow::from_tail_is_zwj(Some(true)));
        assert_eq!(base.text_overflow().tail_is_zwj(), Some(false));
        assert_eq!(o.text_overflow().tail_is_zwj(), Some(true));

        // PartialEq treats None and Some(default) as equal.
        let none_cell = super::Cell::default();
        let default_extra = super::Cell {
            extra: Some(Arc::new(super::CellExtra::default())),
            ..super::Cell::default()
        };
        assert_eq!(none_cell, default_extra);
        assert_eq!(default_extra, none_cell);
        assert!(super::CellExtra::default().into_option().is_none());
    }
}
