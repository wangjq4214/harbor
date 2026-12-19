//! Compact, bounds-checked length-prefixed binary framing codec.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;

use harbor_config::{
    AccessibilityOverride, AgentInvocation, AppearanceMode, AppearanceSettings, Color,
    Osc52WritePolicy, Palette, ProfileId, ProjectEnvironment, ProjectRecipe, RawKeybinding,
    RawKeybindings, Rgba, SessionProfile, ShellSettings,
};
use harbor_terminal::graphics::{MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION};
use harbor_terminal::{
    CursorShape, DirtyRange, InputModes, MouseTrackingMode, Preedit, SelectionBounds,
    TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyLocation, TerminalKeyMetadata,
    TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
    TerminalPointerPhase,
};

use crate::protocol::{
    CellDto, ClientHello, ClientMessage, CommandStatusDto, ConfigUpdateDto, ConnectMode,
    DirtyCellRunDto, GroupActionDto, GroupIdDto, HandshakeOutcome, HostEffectDto,
    ImagePlacementDescriptorDto, PaneActionDto, PaneDirectionDto, PaneGeometryDto, PaneIdDto,
    PaneNodeDto, PaneResizeDto, PlacementZBandDto, ProjectionCellsDto, QuickSaveDraftDto,
    RailItemDto, ScrollActionDto, SearchStepDto, ServerHello, ServerMessage, ServerStatusDto,
    SessionIdDto, SessionSnapshotDto, SplitAxisDto, SplitBranchDto, TabActionDto, TabGroupDto,
    TabIdDto, TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
};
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

impl Encode for u16 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.extend_from_slice(&self.to_le_bytes());
        Ok(())
    }
}
impl Decode for u16 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(u16::from_le_bytes(input.read_bytes(2)?.try_into().unwrap()))
    }
}

impl Encode for u32 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.extend_from_slice(&self.to_le_bytes());
        Ok(())
    }
}
impl Decode for u32 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(u32::from_le_bytes(input.read_bytes(4)?.try_into().unwrap()))
    }
}

impl Encode for i32 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.extend_from_slice(&self.to_le_bytes());
        Ok(())
    }
}
impl Decode for i32 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(i32::from_le_bytes(input.read_bytes(4)?.try_into().unwrap()))
    }
}

impl Encode for u64 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.extend_from_slice(&self.to_le_bytes());
        Ok(())
    }
}
impl Decode for u64 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(u64::from_le_bytes(input.read_bytes(8)?.try_into().unwrap()))
    }
}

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

impl Encode for f32 {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.extend_from_slice(&self.to_le_bytes());
        Ok(())
    }
}
impl Decode for f32 {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(f32::from_le_bytes(input.read_bytes(4)?.try_into().unwrap()))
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

macro_rules! impl_newtype_codec {
    ($($ty:ty => $inner:ty),* $(,)?) => {
        $(
            impl Encode for $ty {
                fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
                    self.0.encode(out)
                }
            }
            impl Decode for $ty {
                fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
                    Ok(Self(<$inner>::decode(input)?))
                }
            }
        )*
    };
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

impl_newtype_codec! {
    TabIdDto => u64,
    PaneIdDto => u64,
    SessionIdDto => u64,
    GroupIdDto => u64,
}

impl_enum_codec!(ConnectMode, "ConnectMode" {
    0 => Attach,
    1 => FocusOnly,
    2 => ProbeStatus,
    3 => RequestQuit,
});

impl_struct_codec!(ClientHello {
    protocol_version: u32,
    client_pid: u32,
    mode: ConnectMode,
});

impl_struct_codec!(ServerStatusDto {
    server_pid: u32,
    tab_count: usize,
    attached: bool,
    portable: bool,
});

impl_enum_codec!(HandshakeOutcome, "HandshakeOutcome" {
    0 => Accepted,
    1 => VersionMismatch { server_version: u32 },
    2 => FocusedExisting,
    3 => AlreadyAttached,
    4 => Status(ServerStatusDto),
    5 => Quitting,
});

impl_struct_codec!(ServerHello {
    protocol_version: u32,
    server_pid: u32,
    outcome: HandshakeOutcome,
});

impl_enum_codec!(SplitAxisDto, "SplitAxisDto" {
    0 => Horizontal,
    1 => Vertical,
});

impl_enum_codec!(PaneNodeDto, "PaneNodeDto" {
    0 => Leaf { pane_id: PaneIdDto, session_id: SessionIdDto },
    1 => Split { axis: SplitAxisDto, ratio: f32, first: Box<PaneNodeDto>, second: Box<PaneNodeDto> },
});

impl_enum_codec!(CommandStatusDto, "CommandStatusDto" {
    0 => Running,
    1 => Finished(Option<i32>),
});

impl_struct_codec!(TabGroupDto {
    id: GroupIdDto,
    name: String,
    default_directory: Option<String>,
    collapsed: bool,
    persistent: bool,
});

impl_enum_codec!(RailItemDto, "RailItemDto" {
    0 => Tab(TabIdDto),
    1 => Group(GroupIdDto),
});

impl_struct_codec!(TabSummaryDto {
    id: TabIdDto,
    group_id: Option<GroupIdDto>,
    title: String,
    focused_pane: PaneIdDto,
    maximized_pane: Option<PaneIdDto>,
    unread: bool,
    working_directory: Option<String>,
    command_status: Option<CommandStatusDto>,
    broadcast_input: bool,
    tree: PaneNodeDto,
});

impl_struct_codec!(WorkspaceTopologyDto {
    groups: Vec<TabGroupDto>,
    rail_order: Vec<RailItemDto>,
    tabs: Vec<TabSummaryDto>,
    active_tab: Option<TabIdDto>,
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

impl Encode for Palette {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.foreground.encode(out)?;
        self.background.encode(out)?;
        self.cursor.encode(out)?;
        self.selection.encode(out)?;
        self.selection_foreground.encode(out)?;
        for c in self.normal {
            c.encode(out)?;
        }
        for c in self.bright {
            c.encode(out)?;
        }
        for c in self.extended {
            c.encode(out)?;
        }
        Ok(())
    }
}
impl Decode for Palette {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let foreground = Rgba::decode(input)?;
        let background = Rgba::decode(input)?;
        let cursor = Rgba::decode(input)?;
        let selection = Rgba::decode(input)?;
        let selection_foreground = Option::<Rgba>::decode(input)?;
        let mut normal = [Rgba::new(0.0, 0.0, 0.0, 1.0); 8];
        for slot in &mut normal {
            *slot = Rgba::decode(input)?;
        }
        let mut bright = [Rgba::new(0.0, 0.0, 0.0, 1.0); 8];
        for slot in &mut bright {
            *slot = Rgba::decode(input)?;
        }
        let mut extended = [Rgba::new(0.0, 0.0, 0.0, 1.0); 240];
        for slot in &mut extended {
            *slot = Rgba::decode(input)?;
        }
        Ok(Palette {
            foreground,
            background,
            cursor,
            selection,
            selection_foreground,
            normal,
            bright,
            extended,
        })
    }
}

impl_struct_codec!(CellDto {
    ch: char,
    suffix: String,
    overflow_tail_is_zwj: Option<bool>,
    width: u8,
    isolated_mark: bool,
    wide_continuation: bool,
    fg: Color,
    bg: Color,
    attrs: u16,
    underline_color: Color,
    protected: bool,
    hyperlink: Option<u32>,
});

impl_struct_codec!(DirtyCellRunDto {
    row: usize,
    start_col: usize,
    cells: Vec<CellDto>,
});

impl_enum_codec!(ProjectionCellsDto, "ProjectionCellsDto" {
    0 => Full(Vec<CellDto>),
    1 => Delta(Vec<DirtyCellRunDto>),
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
});

impl_struct_codec!(DirtyRange {
    row: usize,
    start_col: usize,
    end_col: usize,
});

impl_struct_codec!(SelectionBounds {
    start_row: u64,
    start_col: usize,
    end_row: u64,
    end_col: usize,
});

impl_struct_codec!(Preedit {
    text: String,
    cursor_range: Option<(usize, usize)>,
});

impl_enum_codec!(PlacementZBandDto, "PlacementZBandDto" {
    0 => BelowText,
    1 => AboveText,
});

impl_struct_codec!(ImagePlacementDescriptorDto {
    image_id: u32,
    image_revision: u64,
    placement_id: u32,
    placement_order: u64,
    z_index: i32,
    z_band: PlacementZBandDto,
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

impl_struct_codec!(TerminalProjectionDto {
    rows: usize,
    cols: usize,
    cells: ProjectionCellsDto,
    cursor_x: usize,
    cursor_y: usize,
    cursor_visible: bool,
    cursor_blink: bool,
    cursor_shape: CursorShape,
    scroll_count: usize,
    view_offset: usize,
    history_start: u64,
    wrapped: Vec<bool>,
    is_alt: bool,
    input_modes: InputModes,
    dirty_ranges: Vec<DirtyRange>,
    selection: Option<SelectionBounds>,
    preedit: Option<Preedit>,
    palette: Palette,
    backdrop_available: bool,
    redraw_now: bool,
    deadline_after_ms: Option<u64>,
    ordinary_present_eligible: bool,
    blink_visible: bool,
    image_placements: Vec<ImagePlacementDescriptorDto>,
    image_inventory_revision: u64,
});

impl_struct_codec!(SessionSnapshotDto {
    session_id: SessionIdDto,
    title: String,
    update_id: u64,
    projection: TerminalProjectionDto,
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

impl_enum_codec!(TabActionDto, "TabActionDto" {
    0 => New,
    1 => Close(TabIdDto),
    2 => CloseActive,
    3 => Activate(TabIdDto),
    4 => Next,
    5 => Previous,
    6 => Numeric(u8),
    7 => NewInGroup(GroupIdDto),
});

impl_enum_codec!(GroupActionDto, "GroupActionDto" {
    0 => Create { name: String, default_directory: Option<String>, persistent: bool },
    1 => Update { group_id: GroupIdDto, name: String, default_directory: Option<String> },
    2 => SetCollapsed { group_id: GroupIdDto, collapsed: bool },
    3 => SetPersistent { group_id: GroupIdDto, persistent: bool },
    4 => Delete { group_id: GroupIdDto },
    5 => MoveTab { tab_id: TabIdDto, group_id: Option<GroupIdDto>, index: Option<usize> },
    6 => CreateFromTabs { dragged_tab: TabIdDto, target_tab: TabIdDto },
});

impl_enum_codec!(SplitBranchDto, "SplitBranchDto" {
    0 => First,
    1 => Second,
});

impl_enum_codec!(PaneDirectionDto, "PaneDirectionDto" {
    0 => Left,
    1 => Right,
    2 => Up,
    3 => Down,
});

impl_enum_codec!(PaneActionDto, "PaneActionDto" {
    0 => SplitHorizontal,
    1 => SplitVertical,
    2 => Close,
    3 => Next,
    4 => Previous,
    5 => Maximize,
    6 => FocusDirection(PaneDirectionDto),
    7 => ResizeDirection(PaneDirectionDto),
    8 => SetSplitRatio { path: Vec<SplitBranchDto>, ratio: f32 },
    9 => ToggleBroadcastInput,
});

impl_enum_codec!(ScrollActionDto, "ScrollActionDto" {
    0 => PageUp,
    1 => PageDown,
    2 => Top,
    3 => Bottom,
});

impl_enum_codec!(SearchStepDto, "SearchStepDto" {
    0 => Next,
    1 => Previous,
});

impl_struct_codec!(PaneResizeDto {
    session_id: SessionIdDto,
    rows: usize,
    cols: usize,
});

impl_struct_codec!(PaneGeometryDto {
    session_id: SessionIdDto,
    allocation_origin: (f32, f32),
    allocation_size: (u32, u32),
    surface_size: (u32, u32),
    scale_factor: f32,
    cell_width: f32,
    line_height: f32,
    ascent: f32,
    underline_position: f32,
    underline_thickness: f32,
    strikethrough_position: f32,
    strikethrough_thickness: f32,
});

impl_enum_codec!(ClientMessage, "ClientMessage" {
    0 => Detach,
    1 => QuitServer,
    2 => TerminalInput { session_id: SessionIdDto, event: TerminalEvent },
    3 => PasteText { session_id: SessionIdDto, text: String },
    4 => ResizePanes(Vec<PaneResizeDto>),
    5 => AcknowledgeUpdate { session_id: SessionIdDto, update_id: u64 },
    6 => RequestFullSync { session_id: SessionIdDto },
    7 => TabAction(TabActionDto),
    8 => PaneAction(PaneActionDto),
    9 => LaunchProfile { profile_id: String, in_new_tab: bool, source_session: Option<SessionIdDto>, target_group: Option<GroupIdDto> },
    10 => CopySelection { session_id: SessionIdDto },
    11 => ScrollAction { session_id: SessionIdDto, action: ScrollActionDto },
    12 => SearchQuery { session_id: SessionIdDto, query: Option<String>, step: Option<SearchStepDto> },
    13 => ReloadConfiguration,
    14 => ClipboardReadResponse { request_id: u64, text: Option<String> },
    15 => SetBackdropAvailable(bool),
    16 => Ping { seq: u64 },
    17 => SetPaneGeometry(Vec<PaneGeometryDto>),
    18 => RequestImageData { session_id: SessionIdDto, image_id: u32, image_revision: u64 },
    19 => PreviousPrompt { session_id: SessionIdDto },
    20 => NextPrompt { session_id: SessionIdDto },
    21 => CopyCommandOutput { session_id: SessionIdDto },
    22 => CaptureQuickSave { session_id: SessionIdDto },
    23 => RefreshQuickSaveBaseline,
    24 => CommitQuickSave { generation: u64, profile: SessionProfile },
    25 => CancelQuickSave,
    26 => GroupAction(GroupActionDto),
    27 => ClearScrollback { session_id: SessionIdDto },
    28 => ResetTerminal { session_id: SessionIdDto },
});

impl_enum_codec!(HostEffectDto, "HostEffectDto" {
    0 => SetClipboard(String),
    1 => RequestClipboardRead { request_id: u64 },
    2 => OpenHyperlink(String),
    3 => SetWindowTitle(String),
    4 => Notice { is_error: bool, message: String },
});

impl_enum_codec!(Osc52WritePolicy, "Osc52WritePolicy" {
    0 => Allow,
    1 => Deny,
    2 => Confirm,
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

impl Encode for RawKeybindings {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        push_len(out, self.entries.len())?;
        for (k, v) in &self.entries {
            k.encode(out)?;
            v.encode(out)?;
        }
        self.valid.encode(out)
    }
}
impl Decode for RawKeybindings {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        let len = read_len(input)?;
        let mut entries = BTreeMap::new();
        for _ in 0..len {
            let k = String::decode(input)?;
            let v = Vec::<RawKeybinding>::decode(input)?;
            entries.insert(k, v);
        }
        let valid = bool::decode(input)?;
        Ok(RawKeybindings { entries, valid })
    }
}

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

impl_struct_codec!(ShellSettings {
    program: Option<String>,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
    directory: Option<PathBuf>,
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

impl_struct_codec!(SessionProfile {
    name: String,
    launch: ShellSettings,
    project: Option<ProjectRecipe>,
});

impl_struct_codec!(QuickSaveDraftDto {
    session_id: SessionIdDto,
    launch: ShellSettings,
    project: Option<ProjectRecipe>,
});

impl_struct_codec!(ConfigUpdateDto {
    font_family: Option<String>,
    font_size: f32,
    palette: Palette,
    appearance: AppearanceSettings,
    osc52_write: Osc52WritePolicy,
    raw_keybindings: RawKeybindings,
    profiles: BTreeMap<ProfileId, SessionProfile>,
    diagnostics: Vec<(bool, String)>,
});

impl Encode for ServerMessage {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::WorkspaceSnapshot {
                topology,
                sessions,
                config,
            } => {
                out.push(0);
                topology.encode(out)?;
                sessions.encode(out)?;
                config.encode(out)
            }
            Self::WorkspaceTopologyChanged(v0) => {
                out.push(1);
                v0.encode(out)
            }
            Self::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                out.push(2);
                session_id.encode(out)?;
                update_id.encode(out)?;
                projection.encode(out)
            }
            Self::HostEffect(v0) => {
                out.push(3);
                v0.encode(out)
            }
            Self::FocusWindow => {
                out.push(4);
                Ok(())
            }
            Self::LastTabClosed => {
                out.push(5);
                Ok(())
            }
            Self::ServerQuitting => {
                out.push(6);
                Ok(())
            }
            Self::ConfigReloaded(v0) => {
                out.push(7);
                v0.encode(out)
            }
            Self::SearchMatches {
                session_id,
                active_index,
                total,
                spans,
            } => {
                out.push(8);
                session_id.encode(out)?;
                active_index.encode(out)?;
                total.encode(out)?;
                spans.encode(out)
            }
            Self::Pong { seq } => {
                out.push(9);
                seq.encode(out)
            }
            Self::TerminalImageData {
                session_id,
                image_id,
                image_revision,
                width,
                height,
                rgba,
            } => {
                if *width == 0
                    || *height == 0
                    || *width > MAX_IMAGE_DIMENSION
                    || *height > MAX_IMAGE_DIMENSION
                {
                    return Err(IpcError::Codec(format!(
                        "image dimensions {}x{} out of bounds",
                        width, height
                    )));
                }
                let expected = (*width as usize)
                    .checked_mul(*height as usize)
                    .and_then(|px| px.checked_mul(4))
                    .ok_or_else(|| IpcError::Codec("image byte length overflow".to_owned()))?;
                if rgba.len() != expected || rgba.len() > MAX_DECODED_RGBA_BYTES {
                    return Err(IpcError::Codec(format!(
                        "image payload {} bytes invalid for {}x{}",
                        rgba.len(),
                        width,
                        height
                    )));
                }
                out.push(10);
                session_id.encode(out)?;
                image_id.encode(out)?;
                image_revision.encode(out)?;
                width.encode(out)?;
                height.encode(out)?;
                push_len(out, rgba.len())?;
                out.extend_from_slice(rgba);
                Ok(())
            }
            Self::TerminalImageEvict {
                session_id,
                image_ids,
            } => {
                out.push(11);
                session_id.encode(out)?;
                image_ids.encode(out)
            }
            Self::QuickSaveCaptured { result } => {
                out.push(12);
                result.encode(out)
            }
            Self::QuickSaveFinished { generation, result } => {
                out.push(13);
                generation.encode(out)?;
                result.encode(out)
            }
        }
    }
}

impl Decode for ServerMessage {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::WorkspaceSnapshot {
                topology: WorkspaceTopologyDto::decode(input)?,
                sessions: Vec::<SessionSnapshotDto>::decode(input)?,
                config: ConfigUpdateDto::decode(input)?,
            }),
            1 => Ok(Self::WorkspaceTopologyChanged(
                WorkspaceTopologyDto::decode(input)?,
            )),
            2 => Ok(Self::TerminalUpdate {
                session_id: SessionIdDto::decode(input)?,
                update_id: u64::decode(input)?,
                projection: TerminalProjectionDto::decode(input)?,
            }),
            3 => Ok(Self::HostEffect(HostEffectDto::decode(input)?)),
            4 => Ok(Self::FocusWindow),
            5 => Ok(Self::LastTabClosed),
            6 => Ok(Self::ServerQuitting),
            7 => Ok(Self::ConfigReloaded(ConfigUpdateDto::decode(input)?)),
            8 => Ok(Self::SearchMatches {
                session_id: SessionIdDto::decode(input)?,
                active_index: Option::<usize>::decode(input)?,
                total: usize::decode(input)?,
                spans: Vec::<(u64, usize, usize)>::decode(input)?,
            }),
            9 => Ok(Self::Pong {
                seq: u64::decode(input)?,
            }),
            10 => {
                let session_id = SessionIdDto::decode(input)?;
                let image_id = u32::decode(input)?;
                let image_revision = u64::decode(input)?;
                let width = u32::decode(input)?;
                let height = u32::decode(input)?;
                if width == 0
                    || height == 0
                    || width > MAX_IMAGE_DIMENSION
                    || height > MAX_IMAGE_DIMENSION
                {
                    return Err(IpcError::Codec(format!(
                        "image dimensions {width}x{height} out of bounds"
                    )));
                }
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|px| px.checked_mul(4))
                    .ok_or_else(|| IpcError::Codec("image byte length overflow".to_owned()))?;
                let len = read_len(input)?;
                if len != expected || len > MAX_DECODED_RGBA_BYTES {
                    return Err(IpcError::Codec(format!(
                        "image payload {len} bytes invalid for {width}x{height}"
                    )));
                }
                let rgba = input.read_bytes(len)?.to_vec();
                Ok(Self::TerminalImageData {
                    session_id,
                    image_id,
                    image_revision,
                    width,
                    height,
                    rgba,
                })
            }
            11 => Ok(Self::TerminalImageEvict {
                session_id: SessionIdDto::decode(input)?,
                image_ids: Vec::<u32>::decode(input)?,
            }),
            12 => Ok(Self::QuickSaveCaptured {
                result: Result::<QuickSaveDraftDto, String>::decode(input)?,
            }),
            13 => Ok(Self::QuickSaveFinished {
                generation: u64::decode(input)?,
                result: Result::<(), String>::decode(input)?,
            }),
            other => Err(IpcError::Codec(format!("invalid ServerMessage {other}"))),
        }
    }
}

#[cfg(test)]
mod tests;
