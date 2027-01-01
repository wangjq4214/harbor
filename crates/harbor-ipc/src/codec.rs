//! Compact, bounds-checked length-prefixed binary framing codec.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;

use harbor_config::{
    AccessibilityOverride, AgentInvocation, AppearanceMode, AppearanceSettings, Color,
    CursorSettings, Diagnostic, DiagnosticLevel, EditorSettings, ExitBehavior, FontSettings,
    GpuPreference, GpuSettings, Palette, ProfileId, ProjectEnvironment, ProjectRecipe,
    RawKeybinding, RawKeybindings, Rgba, SessionProfile, ShellSettings, UiFontSettings,
    UnfocusedCursorStyle,
};
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};
use harbor_terminal::ext::CopyModeKey;
use harbor_terminal::graphics::{
    ImagePlacementDescriptor, MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION, PlacementZBand,
};
use harbor_terminal::input::{
    InputModes, MouseTrackingMode, Preedit, TerminalEvent, TerminalFocusEvent, TerminalKey,
    TerminalKeyLocation, TerminalKeyMetadata, TerminalKeyboardEvent, TerminalModifiers,
    TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_terminal::snapshot::{
    CommandDurationStatus, CommandMarkKind, CursorShape, DirtyRange, ScrollbarCommandMark,
    SelectionBounds, SelectionMode, VisibleCommandDuration,
};

use crate::protocol::RgbaImagePayload;
use crate::{IpcError, MAX_FRAME_BYTES};

/// Writes one `u32` little-endian length-prefixed frame.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), IpcError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            len: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// Reads one `u32` little-endian length-prefixed frame.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Vec<u8>, IpcError> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(IpcError::UnexpectedEof);
        }
        Err(err) => return Err(IpcError::Io(err)),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut payload = vec![0u8; len];
    match reader.read_exact(&mut payload) {
        Ok(()) => Ok(payload),
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Err(IpcError::UnexpectedEof),
        Err(err) => Err(IpcError::Io(err)),
    }
}

/// Serializes and writes an IPC message as a framed payload.
pub fn write_message<W: Write, T: Encode>(writer: &mut W, msg: &T) -> Result<(), IpcError> {
    let mut buf = Vec::with_capacity(256);
    msg.encode(&mut buf)?;
    write_frame(writer, &buf)
}

/// Reads and deserializes one framed IPC message.
pub fn read_message<R: Read, T: Decode>(reader: &mut R) -> Result<T, IpcError> {
    let payload = read_frame(reader)?;
    let mut cursor = Cursor::new(&payload);
    let value = T::decode(&mut cursor)?;
    if cursor.remaining() != 0 {
        return Err(IpcError::Codec(format!(
            "trailing {} bytes after decoding message",
            cursor.remaining()
        )));
    }
    Ok(value)
}

pub trait Encode {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError>;
}

pub trait Decode: Sized {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError>;
}

pub struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], IpcError> {
        if self.remaining() < len {
            return Err(IpcError::Codec("truncated binary payload".to_owned()));
        }
        let slice = &self.bytes[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }
}

fn push_len(out: &mut Vec<u8>, len: usize) -> Result<(), IpcError> {
    let len = u32::try_from(len).map_err(|_| IpcError::Codec("sequence too large".to_owned()))?;
    out.extend_from_slice(&len.to_le_bytes());
    Ok(())
}

fn read_len(input: &mut Cursor<'_>) -> Result<usize, IpcError> {
    let len = u32::decode(input)? as usize;
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    Ok(len)
}

impl Encode for bool {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(u8::from(*self));
        Ok(())
    }
}
impl Decode for bool {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(IpcError::Codec(format!("invalid bool tag {other}"))),
        }
    }
}

impl Encode for u8 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(*self);
        Ok(())
    }
}
impl Decode for u8 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(input.read_bytes(1)?[0])
    }
}

macro_rules! impl_le_primitive {
    ($($ty:ty => $bytes:literal),+ $(,)?) => {
        $(
            impl Encode for $ty {
                fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
                    out.extend_from_slice(&self.to_le_bytes());
                    Ok(())
                }
            }
            impl Decode for $ty {
                fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
                    Ok(<$ty>::from_le_bytes(input.read_bytes($bytes)?.try_into().unwrap()))
                }
            }
        )+
    };
}

impl_le_primitive!(
    u16 => 2,
    u32 => 4,
    i32 => 4,
    u64 => 8,
    f32 => 4,
);

impl Encode for usize {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        (*self as u64).encode(out)
    }
}
impl Decode for usize {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let value = u64::decode(input)?;
        usize::try_from(value).map_err(|_| IpcError::Codec("usize overflow".to_owned()))
    }
}

/// Encodes/decodes fixed-size arrays with NO length prefix (exact N elements on the wire).
impl<T: Encode, const N: usize> Encode for [T; N] {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        for item in self {
            item.encode(out)?;
        }
        Ok(())
    }
}
impl<T: Decode, const N: usize> Decode for [T; N] {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let mut items = Vec::with_capacity(N);
        for _ in 0..N {
            items.push(T::decode(input)?);
        }
        items
            .try_into()
            .map_err(|_| IpcError::Codec("fixed array length mismatch".to_owned()))
    }
}

impl Encode for char {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        (*self as u32).encode(out)
    }
}
impl Decode for char {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let code = u32::decode(input)?;
        char::from_u32(code).ok_or_else(|| IpcError::Codec(format!("invalid char 0x{code:x}")))
    }
}

impl Encode for String {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        push_len(out, self.len())?;
        out.extend_from_slice(self.as_bytes());
        Ok(())
    }
}
impl Decode for String {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let len = read_len(input)?;
        let bytes = input.read_bytes(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| IpcError::Codec("invalid UTF-8 string".to_owned()))
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            None => out.push(0),
            Some(value) => {
                out.push(1);
                value.encode(out)?;
            }
        }
        Ok(())
    }
}
impl<T: Decode> Decode for Option<T> {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(input)?)),
            other => Err(IpcError::Codec(format!("invalid Option tag {other}"))),
        }
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        push_len(out, self.len())?;
        for item in self {
            item.encode(out)?;
        }
        Ok(())
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let len = read_len(input)?;
        let mut items = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            if input.remaining() == 0 {
                return Err(IpcError::Codec("truncated Vec elements".to_owned()));
            }
            items.push(T::decode(input)?);
        }
        Ok(items)
    }
}

impl<A: Encode, B: Encode> Encode for (A, B) {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.0.encode(out)?;
        self.1.encode(out)
    }
}
impl<A: Decode, B: Decode> Decode for (A, B) {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok((A::decode(input)?, B::decode(input)?))
    }
}

impl<A: Encode, B: Encode, C: Encode> Encode for (A, B, C) {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.0.encode(out)?;
        self.1.encode(out)?;
        self.2.encode(out)
    }
}
impl<A: Decode, B: Decode, C: Decode> Decode for (A, B, C) {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok((A::decode(input)?, B::decode(input)?, C::decode(input)?))
    }
}

impl<T: Encode> Encode for Box<T> {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        (**self).encode(out)
    }
}
impl<T: Decode> Decode for Box<T> {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Box::new(T::decode(input)?))
    }
}

impl<K: Encode, V: Encode> Encode for BTreeMap<K, V> {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        push_len(out, self.len())?;
        for (k, v) in self {
            k.encode(out)?;
            v.encode(out)?;
        }
        Ok(())
    }
}
impl<K: Decode + Ord, V: Decode> Decode for BTreeMap<K, V> {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let len = read_len(input)?;
        let mut map = BTreeMap::new();
        for _ in 0..len {
            if input.remaining() == 0 {
                return Err(IpcError::Codec("truncated BTreeMap entries".to_owned()));
            }
            let k = K::decode(input)?;
            let v = V::decode(input)?;
            map.insert(k, v);
        }
        Ok(map)
    }
}

impl Encode for () {
    fn encode(&self, _out: &mut Vec<u8>) -> Result<(), IpcError> {
        Ok(())
    }
}
impl Decode for () {
    fn decode(_input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(())
    }
}

impl<T: Encode, E: Encode> Encode for Result<T, E> {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Ok(value) => {
                out.push(0);
                value.encode(out)
            }
            Err(err) => {
                out.push(1);
                err.encode(out)
            }
        }
    }
}
impl<T: Decode, E: Decode> Decode for Result<T, E> {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Ok(T::decode(input)?)),
            1 => Ok(Err(E::decode(input)?)),
            other => Err(IpcError::Codec(format!("invalid Result tag {other}"))),
        }
    }
}

impl Encode for PathBuf {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        let s = self
            .to_str()
            .ok_or_else(|| IpcError::Codec("non-UTF-8 path".to_owned()))?;
        push_len(out, s.len())?;
        out.extend_from_slice(s.as_bytes());
        Ok(())
    }
}
impl Decode for PathBuf {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(PathBuf::from(String::decode(input)?))
    }
}

macro_rules! impl_struct_codec {
    ($ty:path { $($field:ident : $fty:ty),* $(,)? }) => {
        impl Encode for $ty {
            fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
                $(self.$field.encode(out)?;)*
                Ok(())
            }
        }
        impl Decode for $ty {
            fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
                Ok(Self {
                    $($field: <$fty>::decode(input)?,)*
                })
            }
        }
    };
}

macro_rules! impl_enum_codec {
    (@enc_arms $self:ident, $out:ident, [ $($acc:tt)* ], ) => {
        match $self {
            $($acc)*
        }
    };
    (@enc_arms $self:ident, $out:ident, [ $($acc:tt)* ], $tag:literal => $var:ident { $($fname:ident : $fty:ty),+ $(,)? } $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @enc_arms $self, $out,
            [ $($acc)* Self::$var { $($fname),+ } => { $out.push($tag); $($fname.encode($out)?;)+ }, ],
            $($($tail)*)?
        )
    };
    (@enc_arms $self:ident, $out:ident, [ $($acc:tt)* ], $tag:literal => $var:ident ($a:ty) $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @enc_arms $self, $out,
            [ $($acc)* Self::$var(v0) => { $out.push($tag); v0.encode($out)?; }, ],
            $($($tail)*)?
        )
    };
    (@enc_arms $self:ident, $out:ident, [ $($acc:tt)* ], $tag:literal => $var:ident ($a:ty, $b:ty, $c:ty) $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @enc_arms $self, $out,
            [ $($acc)* Self::$var(v0, v1, v2) => { $out.push($tag); v0.encode($out)?; v1.encode($out)?; v2.encode($out)?; }, ],
            $($($tail)*)?
        )
    };
    (@enc_arms $self:ident, $out:ident, [ $($acc:tt)* ], $tag:literal => $var:ident $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @enc_arms $self, $out,
            [ $($acc)* Self::$var => $out.push($tag), ],
            $($($tail)*)?
        )
    };

    (@dec_arms $input:ident, $name:literal, [ $($acc:tt)* ], ) => {
        match u8::decode($input)? {
            $($acc)*
            other => Err(IpcError::Codec(format!(concat!("invalid ", $name, " {}"), other))),
        }
    };
    (@dec_arms $input:ident, $name:literal, [ $($acc:tt)* ], $tag:literal => $var:ident { $($fname:ident : $fty:ty),+ $(,)? } $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @dec_arms $input, $name,
            [ $($acc)* $tag => Ok(Self::$var { $($fname: <$fty>::decode($input)?,)+ }), ],
            $($($tail)*)?
        )
    };
    (@dec_arms $input:ident, $name:literal, [ $($acc:tt)* ], $tag:literal => $var:ident ($a:ty) $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @dec_arms $input, $name,
            [ $($acc)* $tag => Ok(Self::$var(<$a>::decode($input)?)), ],
            $($($tail)*)?
        )
    };
    (@dec_arms $input:ident, $name:literal, [ $($acc:tt)* ], $tag:literal => $var:ident ($a:ty, $b:ty, $c:ty) $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @dec_arms $input, $name,
            [ $($acc)* $tag => Ok(Self::$var(<$a>::decode($input)?, <$b>::decode($input)?, <$c>::decode($input)?)), ],
            $($($tail)*)?
        )
    };
    (@dec_arms $input:ident, $name:literal, [ $($acc:tt)* ], $tag:literal => $var:ident $(, $($tail:tt)* )?) => {
        impl_enum_codec!(
            @dec_arms $input, $name,
            [ $($acc)* $tag => Ok(Self::$var), ],
            $($($tail)*)?
        )
    };

    ($ty:path, $name:literal { $($body:tt)* }) => {
        impl Encode for $ty {
            fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
                impl_enum_codec!(@enc_arms self, out, [], $($body)*);
                Ok(())
            }
        }
        impl Decode for $ty {
            fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
                impl_enum_codec!(@dec_arms input, $name, [], $($body)*)
            }
        }
    };
}

impl_enum_codec!(CommandStatus, "CommandStatus" {
    0 => Running,
    1 => Finished(Option<i32>),
});

impl_enum_codec!(ProgressState, "ProgressState" {
    0 => Hidden,
    1 => Normal(Option<u8>),
    2 => Error(Option<u8>),
    3 => Indeterminate,
    4 => Paused(Option<u8>),
});

impl_enum_codec!(ProgramStatusKind, "ProgramStatusKind" {
    0 => Running,
    1 => WaitingInput,
    2 => Idle,
    3 => Error,
});

impl_enum_codec!(CopyModeKey, "CopyModeKey" {
    0 => Left,
    1 => Down,
    2 => Up,
    3 => Right,
    4 => LineStart,
    5 => FirstNonBlank,
    6 => LineEnd,
    7 => WordForward,
    8 => WordBackward,
    9 => WordEnd,
    10 => BigWordForward,
    11 => BigWordBackward,
    12 => BigWordEnd,
    13 => ViewportTop,
    14 => ViewportMiddle,
    15 => ViewportBottom,
    16 => PendingG,
    17 => BottomOrLine,
    18 => HalfPageUp,
    19 => HalfPageDown,
    20 => PageUp,
    21 => PageDown,
    22 => Digit(u8),
    23 => ToggleVisualChar,
    24 => ToggleVisualLine,
    25 => ToggleVisualBlock,
    26 => SwapAnchor,
    27 => Yank,
    28 => ConfirmYank,
    29 => Escape,
    30 => Exit,
});

impl_enum_codec!(Color, "Color" {
    0 => Default,
    1 => Named(u8),
    2 => Bright(u8),
    3 => Indexed(u8),
    4 => Rgb(u8, u8, u8),
});

impl Encode for Rgba {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        for c in self.components() {
            c.encode(out)?;
        }
        Ok(())
    }
}
impl Decode for Rgba {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Rgba::new(
            f32::decode(input)?,
            f32::decode(input)?,
            f32::decode(input)?,
            f32::decode(input)?,
        ))
    }
}

impl_struct_codec!(Palette {
    foreground: Rgba,
    background: Rgba,
    cursor: Rgba,
    selection: Rgba,
    selection_foreground: Option<Rgba>,
    normal: [Rgba; 8],
    bright: [Rgba; 8],
    extended: [Rgba; 240],
});

impl_enum_codec!(CursorShape, "CursorShape" {
    0 => Block,
    1 => Underline,
    2 => Bar,
});

impl_enum_codec!(MouseTrackingMode, "MouseTrackingMode" {
    0 => Disabled,
    1 => Button,
    2 => ButtonMotion,
    3 => AnyMotion,
});

impl_struct_codec!(InputModes {
    application_cursor: bool,
    application_keypad: bool,
    bracketed_paste: bool,
    mouse_tracking: MouseTrackingMode,
    mouse_sgr: bool,
    mouse_utf8: bool,
    mouse_urxvt: bool,
    mouse_sgr_pixel: bool,
    kitty_keyboard_flags: u8,
    modify_other_keys: u8,
    win32_input_mode: bool,
});

impl_struct_codec!(DirtyRange {
    row: usize,
    start_col: usize,
    end_col: usize,
});

impl_enum_codec!(SelectionMode, "SelectionMode" {
    0 => Linear,
    1 => Block,
});

impl_struct_codec!(SelectionBounds {
    start_row: u64,
    start_col: usize,
    end_row: u64,
    end_col: usize,
    mode: SelectionMode,
});

impl_enum_codec!(CommandMarkKind, "CommandMarkKind" {
    0 => Pass,
    1 => Fail,
});

impl_struct_codec!(ScrollbarCommandMark {
    generation: u64,
    kind: CommandMarkKind,
});

impl_enum_codec!(CommandDurationStatus, "CommandDurationStatus" {
    0 => Pass,
    1 => Fail,
    2 => Neutral,
});

impl_struct_codec!(VisibleCommandDuration {
    row: usize,
    duration_ms: u64,
    status: CommandDurationStatus,
});

impl_struct_codec!(Preedit {
    text: String,
    cursor_range: Option<(usize, usize)>,
});

impl_enum_codec!(PlacementZBand, "PlacementZBand" {
    0 => BelowText,
    1 => AboveText,
});

impl_struct_codec!(ImagePlacementDescriptor {
    image_id: u32,
    image_revision: u64,
    placement_id: u32,
    placement_order: u64,
    z_index: i32,
    z_band: PlacementZBand,
    row: i32,
    col: i32,
    cols: u32,
    rows: u32,
    cell_x_offset: u32,
    cell_y_offset: u32,
    src_x: u32,
    src_y: u32,
    src_width: u32,
    src_height: u32,
    image_width: u32,
    image_height: u32,
    clip_row_start: u32,
    clip_row_end: u32,
    clip_col_start: u32,
    clip_col_end: u32,
});

impl_struct_codec!(TerminalModifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
    caps_lock: bool,
    num_lock: bool,
});

impl_enum_codec!(TerminalKeyLocation, "TerminalKeyLocation" {
    0 => Standard,
    1 => Left,
    2 => Right,
    3 => Numpad,
});

impl_struct_codec!(TerminalKeyMetadata {
    repeat: bool,
    location: TerminalKeyLocation,
    unshifted_key: Option<char>,
    shifted_key: Option<char>,
    base_layout_key: Option<char>,
    text: Option<String>,
});

impl_enum_codec!(TerminalKey, "TerminalKey" {
    0 => Tab,
    1 => Enter,
    2 => Space,
    3 => Escape,
    4 => Backspace,
    5 => Insert,
    6 => Delete,
    7 => F1,
    8 => F2,
    9 => F3,
    10 => F4,
    11 => F5,
    12 => F6,
    13 => F7,
    14 => F8,
    15 => F9,
    16 => F10,
    17 => F11,
    18 => F12,
    19 => ArrowUp,
    20 => ArrowDown,
    21 => ArrowLeft,
    22 => ArrowRight,
    23 => Home,
    24 => End,
    25 => PageUp,
    26 => PageDown,
    27 => NumpadCharacter(char),
    28 => NumpadEnter,
    29 => Character(char),
    30 => CapsLock,
    31 => NumLock,
    32 => ScrollLock,
    33 => PrintScreen,
    34 => Pause,
    35 => Menu,
    36 => ShiftLeft,
    37 => ShiftRight,
    38 => ControlLeft,
    39 => ControlRight,
    40 => AltLeft,
    41 => AltRight,
    42 => SuperLeft,
    43 => SuperRight,
});

impl_enum_codec!(TerminalKeyboardEvent, "TerminalKeyboardEvent" {
    0 => KeyDown { key: TerminalKey, modifiers: TerminalModifiers, metadata: TerminalKeyMetadata },
    1 => KeyUp { key: TerminalKey, modifiers: TerminalModifiers, metadata: TerminalKeyMetadata },
    2 => Ime(String),
});

impl_enum_codec!(TerminalPointerPhase, "TerminalPointerPhase" {
    0 => Down,
    1 => Move,
    2 => Up,
    3 => Cancel,
    4 => WheelLine { dx: f32, dy: f32 },
    5 => WheelPixel { dx: f32, dy: f32 },
});

impl_enum_codec!(TerminalPointerButton, "TerminalPointerButton" {
    0 => None,
    1 => Left,
    2 => Right,
    3 => Middle,
});

impl_struct_codec!(TerminalPointerEvent {
    position: (f32, f32),
    phase: TerminalPointerPhase,
    button: TerminalPointerButton,
    pointer_id: u64,
    modifiers: TerminalModifiers,
});

impl_enum_codec!(TerminalFocusEvent, "TerminalFocusEvent" {
    0 => Gained,
    1 => Lost,
});

impl_enum_codec!(TerminalEvent, "TerminalEvent" {
    0 => Keyboard(TerminalKeyboardEvent),
    1 => Preedit(Preedit),
    2 => Pointer(TerminalPointerEvent),
    3 => Focus(TerminalFocusEvent),
});

impl_enum_codec!(AppearanceMode, "AppearanceMode" {
    0 => System,
    1 => Dark,
    2 => Light,
    3 => HighContrast,
});

impl_enum_codec!(AccessibilityOverride, "AccessibilityOverride" {
    0 => System,
    1 => Enabled,
    2 => Disabled,
});

impl_struct_codec!(AppearanceSettings {
    mode: AppearanceMode,
    reduced_transparency: AccessibilityOverride,
    reduced_motion: AccessibilityOverride,
});

impl_struct_codec!(RawKeybinding {
    modifiers: Vec<String>,
    key: String,
});

impl_struct_codec!(RawKeybindings {
    entries: BTreeMap<String, Vec<RawKeybinding>>,
    valid: bool,
});

impl Encode for ProfileId {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        push_len(out, self.as_str().len())?;
        out.extend_from_slice(self.as_str().as_bytes());
        Ok(())
    }
}
impl Decode for ProfileId {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let raw = String::decode(input)?;
        ProfileId::new(raw).ok_or_else(|| IpcError::Codec("invalid ProfileId".to_owned()))
    }
}

impl_struct_codec!(UiFontSettings {
    family: Option<String>,
    size: f32,
    fallback: Vec<String>,
});

impl_struct_codec!(FontSettings {
    family: Option<String>,
    size: f32,
    fallback: Vec<String>,
    ui: UiFontSettings,
});

impl_enum_codec!(DiagnosticLevel, "DiagnosticLevel" {
    0 => Warning,
    1 => Error,
});

impl_struct_codec!(Diagnostic {
    level: DiagnosticLevel,
    message: String,
});

impl_struct_codec!(EditorSettings {
    program: String,
    args: Vec<String>,
});

impl_enum_codec!(ExitBehavior, "ExitBehavior" {
    0 => Close,
    1 => Hold,
    2 => HoldOnError,
});

impl_struct_codec!(ShellSettings {
    program: Option<String>,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
    directory: Option<PathBuf>,
    integration: bool,
    exit_behavior: ExitBehavior,
});

impl_struct_codec!(AgentInvocation {
    program: String,
    args: Vec<String>,
});

impl_enum_codec!(ProjectEnvironment, "ProjectEnvironment" {
    0 => LocalPwsh,
    1 => Wsl { distribution: String },
    2 => Ssh { destination: String },
});

impl_struct_codec!(ProjectRecipe {
    environment: ProjectEnvironment,
    directory: String,
    agent: Option<AgentInvocation>,
});

impl_enum_codec!(UnfocusedCursorStyle, "UnfocusedCursorStyle" {
    0 => Hidden,
    1 => Hollow,
});

impl_struct_codec!(CursorSettings {
    shape: CursorShape,
    blink: bool,
    unfocused: UnfocusedCursorStyle,
});

impl_enum_codec!(GpuPreference, "GpuPreference" {
    0 => Auto,
    1 => LowPower,
    2 => HighPerformance,
});

impl_struct_codec!(GpuSettings {
    preference: GpuPreference,
});

impl_struct_codec!(SessionProfile {
    name: String,
    launch: ShellSettings,
    project: Option<ProjectRecipe>,
    integration: Option<bool>,
    exit_behavior: Option<ExitBehavior>,
});

impl RgbaImagePayload {
    fn validated_byte_len(width: u32, height: u32) -> Result<usize, IpcError> {
        if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION
        {
            return Err(IpcError::Codec(format!(
                "image dimensions {width}x{height} out of bounds"
            )));
        }
        (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| IpcError::Codec("image byte length overflow".to_owned()))
    }
}

impl Encode for RgbaImagePayload {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        let expected = Self::validated_byte_len(self.width, self.height)?;
        if self.rgba.len() != expected || self.rgba.len() > MAX_DECODED_RGBA_BYTES {
            return Err(IpcError::Codec(format!(
                "image payload {} bytes invalid for {}x{}",
                self.rgba.len(),
                self.width,
                self.height
            )));
        }
        self.width.encode(out)?;
        self.height.encode(out)?;
        push_len(out, self.rgba.len())?;
        out.extend_from_slice(&self.rgba);
        Ok(())
    }
}

impl Decode for RgbaImagePayload {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let width = u32::decode(input)?;
        let height = u32::decode(input)?;
        let expected = Self::validated_byte_len(width, height)?;
        let len = read_len(input)?;
        if len != expected || len > MAX_DECODED_RGBA_BYTES {
            return Err(IpcError::Codec(format!(
                "image payload {len} bytes invalid for {width}x{height}"
            )));
        }
        let rgba = input.read_bytes(len)?.to_vec();
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests;
