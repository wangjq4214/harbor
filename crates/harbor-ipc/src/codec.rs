//! Compact, bounds-checked length-prefixed binary framing codec.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use harbor_config::{Color, Osc52WritePolicy, Palette, RawKeybinding, RawKeybindings, Rgba};
use harbor_terminal::{
    CursorShape, DirtyRange, InputModes, MouseTrackingMode, Preedit, SelectionBounds,
    TerminalEvent, TerminalFocusEvent, TerminalKey, TerminalKeyLocation, TerminalKeyMetadata,
    TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
    TerminalPointerPhase,
};

use crate::protocol::{
    CellDto, ClientHello, ClientMessage, ConfigUpdateDto, ConnectMode, DirtyCellRunDto,
    HandshakeOutcome, HostEffectDto, PaneActionDto, PaneGeometryDto, PaneIdDto, PaneNodeDto,
    PaneResizeDto, ProjectionCellsDto, ScrollActionDto, SearchStepDto, ServerHello, ServerMessage,
    ServerStatusDto, SessionIdDto, SessionSnapshotDto, SplitAxisDto, TabActionDto, TabIdDto,
    TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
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

impl Encode for ConnectMode {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Self::Attach => 0,
            Self::FocusOnly => 1,
            Self::ProbeStatus => 2,
            Self::RequestQuit => 3,
        });
        Ok(())
    }
}
impl Decode for ConnectMode {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Attach),
            1 => Ok(Self::FocusOnly),
            2 => Ok(Self::ProbeStatus),
            3 => Ok(Self::RequestQuit),
            other => Err(IpcError::Codec(format!("invalid ConnectMode {other}"))),
        }
    }
}

impl Encode for ClientHello {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.protocol_version.encode(out)?;
        self.client_pid.encode(out)?;
        self.mode.encode(out)
    }
}
impl Decode for ClientHello {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            protocol_version: u32::decode(input)?,
            client_pid: u32::decode(input)?,
            mode: ConnectMode::decode(input)?,
        })
    }
}

impl Encode for ServerStatusDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.server_pid.encode(out)?;
        self.tab_count.encode(out)?;
        self.attached.encode(out)?;
        self.portable.encode(out)
    }
}
impl Decode for ServerStatusDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            server_pid: u32::decode(input)?,
            tab_count: usize::decode(input)?,
            attached: bool::decode(input)?,
            portable: bool::decode(input)?,
        })
    }
}

impl Encode for HandshakeOutcome {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::Accepted => out.push(0),
            Self::VersionMismatch { server_version } => {
                out.push(1);
                server_version.encode(out)?;
            }
            Self::FocusedExisting => out.push(2),
            Self::AlreadyAttached => out.push(3),
            Self::Status(status) => {
                out.push(4);
                status.encode(out)?;
            }
            Self::Quitting => out.push(5),
        }
        Ok(())
    }
}
impl Decode for HandshakeOutcome {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Accepted),
            1 => Ok(Self::VersionMismatch {
                server_version: u32::decode(input)?,
            }),
            2 => Ok(Self::FocusedExisting),
            3 => Ok(Self::AlreadyAttached),
            4 => Ok(Self::Status(ServerStatusDto::decode(input)?)),
            5 => Ok(Self::Quitting),
            other => Err(IpcError::Codec(format!("invalid HandshakeOutcome {other}"))),
        }
    }
}

impl Encode for ServerHello {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.protocol_version.encode(out)?;
        self.server_pid.encode(out)?;
        self.outcome.encode(out)
    }
}
impl Decode for ServerHello {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            protocol_version: u32::decode(input)?,
            server_pid: u32::decode(input)?,
            outcome: HandshakeOutcome::decode(input)?,
        })
    }
}

impl Encode for TabIdDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.0.encode(out)
    }
}
impl Decode for TabIdDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self(u64::decode(input)?))
    }
}

impl Encode for PaneIdDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.0.encode(out)
    }
}
impl Decode for PaneIdDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self(u64::decode(input)?))
    }
}

impl Encode for SessionIdDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.0.encode(out)
    }
}
impl Decode for SessionIdDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self(u64::decode(input)?))
    }
}

impl Encode for SplitAxisDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Self::Horizontal => 0,
            Self::Vertical => 1,
        });
        Ok(())
    }
}
impl Decode for SplitAxisDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Horizontal),
            1 => Ok(Self::Vertical),
            other => Err(IpcError::Codec(format!("invalid SplitAxisDto {other}"))),
        }
    }
}

impl Encode for PaneNodeDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::Leaf {
                pane_id,
                session_id,
            } => {
                out.push(0);
                pane_id.encode(out)?;
                session_id.encode(out)?;
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                out.push(1);
                axis.encode(out)?;
                ratio.encode(out)?;
                first.encode(out)?;
                second.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for PaneNodeDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Leaf {
                pane_id: PaneIdDto::decode(input)?,
                session_id: SessionIdDto::decode(input)?,
            }),
            1 => Ok(Self::Split {
                axis: SplitAxisDto::decode(input)?,
                ratio: f32::decode(input)?,
                first: Box::new(PaneNodeDto::decode(input)?),
                second: Box::new(PaneNodeDto::decode(input)?),
            }),
            other => Err(IpcError::Codec(format!("invalid PaneNodeDto {other}"))),
        }
    }
}

impl Encode for TabSummaryDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.id.encode(out)?;
        self.title.encode(out)?;
        self.focused_pane.encode(out)?;
        self.maximized_pane.encode(out)?;
        self.unread.encode(out)?;
        self.working_directory.encode(out)?;
        self.tree.encode(out)
    }
}
impl Decode for TabSummaryDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            id: TabIdDto::decode(input)?,
            title: String::decode(input)?,
            focused_pane: PaneIdDto::decode(input)?,
            maximized_pane: Option::<PaneIdDto>::decode(input)?,
            unread: bool::decode(input)?,
            working_directory: Option::<String>::decode(input)?,
            tree: PaneNodeDto::decode(input)?,
        })
    }
}

impl Encode for WorkspaceTopologyDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.tabs.encode(out)?;
        self.active_tab.encode(out)
    }
}
impl Decode for WorkspaceTopologyDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            tabs: Vec::<TabSummaryDto>::decode(input)?,
            active_tab: Option::<TabIdDto>::decode(input)?,
        })
    }
}

impl Encode for Color {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Color::Default => out.push(0),
            Color::Named(n) => {
                out.push(1);
                n.encode(out)?;
            }
            Color::Bright(n) => {
                out.push(2);
                n.encode(out)?;
            }
            Color::Indexed(n) => {
                out.push(3);
                n.encode(out)?;
            }
            Color::Rgb(r, g, b) => {
                out.push(4);
                r.encode(out)?;
                g.encode(out)?;
                b.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for Color {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Color::Default),
            1 => Ok(Color::Named(u8::decode(input)?)),
            2 => Ok(Color::Bright(u8::decode(input)?)),
            3 => Ok(Color::Indexed(u8::decode(input)?)),
            4 => Ok(Color::Rgb(
                u8::decode(input)?,
                u8::decode(input)?,
                u8::decode(input)?,
            )),
            other => Err(IpcError::Codec(format!("invalid Color {other}"))),
        }
    }
}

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
            normal,
            bright,
            extended,
        })
    }
}

impl Encode for CellDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.ch.encode(out)?;
        self.suffix.encode(out)?;
        self.overflow_tail_is_zwj.encode(out)?;
        self.width.encode(out)?;
        self.isolated_mark.encode(out)?;
        self.wide_continuation.encode(out)?;
        self.fg.encode(out)?;
        self.bg.encode(out)?;
        self.attrs.encode(out)?;
        self.underline_color.encode(out)?;
        self.protected.encode(out)?;
        self.hyperlink.encode(out)
    }
}
impl Decode for CellDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            ch: char::decode(input)?,
            suffix: String::decode(input)?,
            overflow_tail_is_zwj: Option::<bool>::decode(input)?,
            width: u8::decode(input)?,
            isolated_mark: bool::decode(input)?,
            wide_continuation: bool::decode(input)?,
            fg: Color::decode(input)?,
            bg: Color::decode(input)?,
            attrs: u16::decode(input)?,
            underline_color: Color::decode(input)?,
            protected: bool::decode(input)?,
            hyperlink: Option::<u32>::decode(input)?,
        })
    }
}

impl Encode for DirtyCellRunDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.row.encode(out)?;
        self.start_col.encode(out)?;
        self.cells.encode(out)
    }
}
impl Decode for DirtyCellRunDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            row: usize::decode(input)?,
            start_col: usize::decode(input)?,
            cells: Vec::<CellDto>::decode(input)?,
        })
    }
}

impl Encode for ProjectionCellsDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::Full(cells) => {
                out.push(0);
                cells.encode(out)?;
            }
            Self::Delta(runs) => {
                out.push(1);
                runs.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for ProjectionCellsDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Full(Vec::<CellDto>::decode(input)?)),
            1 => Ok(Self::Delta(Vec::<DirtyCellRunDto>::decode(input)?)),
            other => Err(IpcError::Codec(format!(
                "invalid ProjectionCellsDto {other}"
            ))),
        }
    }
}

impl Encode for CursorShape {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            CursorShape::Block => 0,
            CursorShape::Underline => 1,
            CursorShape::Bar => 2,
        });
        Ok(())
    }
}
impl Decode for CursorShape {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(CursorShape::Block),
            1 => Ok(CursorShape::Underline),
            2 => Ok(CursorShape::Bar),
            other => Err(IpcError::Codec(format!("invalid CursorShape {other}"))),
        }
    }
}

impl Encode for MouseTrackingMode {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            MouseTrackingMode::Disabled => 0,
            MouseTrackingMode::Button => 1,
            MouseTrackingMode::ButtonMotion => 2,
            MouseTrackingMode::AnyMotion => 3,
        });
        Ok(())
    }
}
impl Decode for MouseTrackingMode {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(MouseTrackingMode::Disabled),
            1 => Ok(MouseTrackingMode::Button),
            2 => Ok(MouseTrackingMode::ButtonMotion),
            3 => Ok(MouseTrackingMode::AnyMotion),
            other => Err(IpcError::Codec(format!(
                "invalid MouseTrackingMode {other}"
            ))),
        }
    }
}

impl Encode for InputModes {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.application_cursor.encode(out)?;
        self.application_keypad.encode(out)?;
        self.bracketed_paste.encode(out)?;
        self.mouse_tracking.encode(out)?;
        self.mouse_sgr.encode(out)?;
        self.mouse_utf8.encode(out)?;
        self.mouse_urxvt.encode(out)?;
        self.mouse_sgr_pixel.encode(out)?;
        self.kitty_keyboard_flags.encode(out)
    }
}
impl Decode for InputModes {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(InputModes {
            application_cursor: bool::decode(input)?,
            application_keypad: bool::decode(input)?,
            bracketed_paste: bool::decode(input)?,
            mouse_tracking: MouseTrackingMode::decode(input)?,
            mouse_sgr: bool::decode(input)?,
            mouse_utf8: bool::decode(input)?,
            mouse_urxvt: bool::decode(input)?,
            mouse_sgr_pixel: bool::decode(input)?,
            kitty_keyboard_flags: u8::decode(input)?,
        })
    }
}

impl Encode for DirtyRange {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.row.encode(out)?;
        self.start_col.encode(out)?;
        self.end_col.encode(out)
    }
}
impl Decode for DirtyRange {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(DirtyRange {
            row: usize::decode(input)?,
            start_col: usize::decode(input)?,
            end_col: usize::decode(input)?,
        })
    }
}

impl Encode for SelectionBounds {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.start_row.encode(out)?;
        self.start_col.encode(out)?;
        self.end_row.encode(out)?;
        self.end_col.encode(out)
    }
}
impl Decode for SelectionBounds {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(SelectionBounds {
            start_row: u64::decode(input)?,
            start_col: usize::decode(input)?,
            end_row: u64::decode(input)?,
            end_col: usize::decode(input)?,
        })
    }
}

impl Encode for Preedit {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.text.encode(out)?;
        self.cursor_range.encode(out)
    }
}
impl Decode for Preedit {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Preedit {
            text: String::decode(input)?,
            cursor_range: Option::<(usize, usize)>::decode(input)?,
        })
    }
}

impl Encode for TerminalProjectionDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.rows.encode(out)?;
        self.cols.encode(out)?;
        self.cells.encode(out)?;
        self.cursor_x.encode(out)?;
        self.cursor_y.encode(out)?;
        self.cursor_visible.encode(out)?;
        self.cursor_blink.encode(out)?;
        self.cursor_shape.encode(out)?;
        self.scroll_count.encode(out)?;
        self.view_offset.encode(out)?;
        self.history_start.encode(out)?;
        self.wrapped.encode(out)?;
        self.is_alt.encode(out)?;
        self.input_modes.encode(out)?;
        self.dirty_ranges.encode(out)?;
        self.selection.encode(out)?;
        self.preedit.encode(out)?;
        self.palette.encode(out)?;
        self.backdrop_available.encode(out)?;
        self.redraw_now.encode(out)?;
        self.deadline_after_ms.encode(out)?;
        self.ordinary_present_eligible.encode(out)?;
        self.blink_visible.encode(out)
    }
}
impl Decode for TerminalProjectionDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            rows: usize::decode(input)?,
            cols: usize::decode(input)?,
            cells: ProjectionCellsDto::decode(input)?,
            cursor_x: usize::decode(input)?,
            cursor_y: usize::decode(input)?,
            cursor_visible: bool::decode(input)?,
            cursor_blink: bool::decode(input)?,
            cursor_shape: CursorShape::decode(input)?,
            scroll_count: usize::decode(input)?,
            view_offset: usize::decode(input)?,
            history_start: u64::decode(input)?,
            wrapped: Vec::<bool>::decode(input)?,
            is_alt: bool::decode(input)?,
            input_modes: InputModes::decode(input)?,
            dirty_ranges: Vec::<DirtyRange>::decode(input)?,
            selection: Option::<SelectionBounds>::decode(input)?,
            preedit: Option::<Preedit>::decode(input)?,
            palette: Palette::decode(input)?,
            backdrop_available: bool::decode(input)?,
            redraw_now: bool::decode(input)?,
            deadline_after_ms: Option::<u64>::decode(input)?,
            ordinary_present_eligible: bool::decode(input)?,
            blink_visible: bool::decode(input)?,
        })
    }
}

impl Encode for SessionSnapshotDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.session_id.encode(out)?;
        self.title.encode(out)?;
        self.update_id.encode(out)?;
        self.projection.encode(out)
    }
}
impl Decode for SessionSnapshotDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            session_id: SessionIdDto::decode(input)?,
            title: String::decode(input)?,
            update_id: u64::decode(input)?,
            projection: TerminalProjectionDto::decode(input)?,
        })
    }
}

impl Encode for TerminalModifiers {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.shift.encode(out)?;
        self.ctrl.encode(out)?;
        self.alt.encode(out)?;
        self.meta.encode(out)?;
        self.caps_lock.encode(out)?;
        self.num_lock.encode(out)
    }
}
impl Decode for TerminalModifiers {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(TerminalModifiers {
            shift: bool::decode(input)?,
            ctrl: bool::decode(input)?,
            alt: bool::decode(input)?,
            meta: bool::decode(input)?,
            caps_lock: bool::decode(input)?,
            num_lock: bool::decode(input)?,
        })
    }
}

impl Encode for TerminalKeyLocation {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            TerminalKeyLocation::Standard => out.push(0),
            TerminalKeyLocation::Left => out.push(1),
            TerminalKeyLocation::Right => out.push(2),
            TerminalKeyLocation::Numpad => out.push(3),
        }
        Ok(())
    }
}
impl Decode for TerminalKeyLocation {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalKeyLocation::Standard),
            1 => Ok(TerminalKeyLocation::Left),
            2 => Ok(TerminalKeyLocation::Right),
            3 => Ok(TerminalKeyLocation::Numpad),
            other => Err(IpcError::Codec(format!(
                "invalid TerminalKeyLocation {other}"
            ))),
        }
    }
}

impl Encode for TerminalKeyMetadata {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.repeat.encode(out)?;
        self.location.encode(out)?;
        self.unshifted_key.encode(out)?;
        self.shifted_key.encode(out)?;
        self.base_layout_key.encode(out)?;
        self.text.encode(out)
    }
}
impl Decode for TerminalKeyMetadata {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(TerminalKeyMetadata {
            repeat: bool::decode(input)?,
            location: TerminalKeyLocation::decode(input)?,
            unshifted_key: Option::<char>::decode(input)?,
            shifted_key: Option::<char>::decode(input)?,
            base_layout_key: Option::<char>::decode(input)?,
            text: Option::<String>::decode(input)?,
        })
    }
}

impl Encode for TerminalKey {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            TerminalKey::Tab => out.push(0),
            TerminalKey::Enter => out.push(1),
            TerminalKey::Space => out.push(2),
            TerminalKey::Escape => out.push(3),
            TerminalKey::Backspace => out.push(4),
            TerminalKey::Insert => out.push(5),
            TerminalKey::Delete => out.push(6),
            TerminalKey::F1 => out.push(7),
            TerminalKey::F2 => out.push(8),
            TerminalKey::F3 => out.push(9),
            TerminalKey::F4 => out.push(10),
            TerminalKey::F5 => out.push(11),
            TerminalKey::F6 => out.push(12),
            TerminalKey::F7 => out.push(13),
            TerminalKey::F8 => out.push(14),
            TerminalKey::F9 => out.push(15),
            TerminalKey::F10 => out.push(16),
            TerminalKey::F11 => out.push(17),
            TerminalKey::F12 => out.push(18),
            TerminalKey::ArrowUp => out.push(19),
            TerminalKey::ArrowDown => out.push(20),
            TerminalKey::ArrowLeft => out.push(21),
            TerminalKey::ArrowRight => out.push(22),
            TerminalKey::Home => out.push(23),
            TerminalKey::End => out.push(24),
            TerminalKey::PageUp => out.push(25),
            TerminalKey::PageDown => out.push(26),
            TerminalKey::NumpadCharacter(ch) => {
                out.push(27);
                ch.encode(out)?;
            }
            TerminalKey::NumpadEnter => out.push(28),
            TerminalKey::Character(ch) => {
                out.push(29);
                ch.encode(out)?;
            }
            TerminalKey::CapsLock => out.push(30),
            TerminalKey::NumLock => out.push(31),
            TerminalKey::ScrollLock => out.push(32),
            TerminalKey::PrintScreen => out.push(33),
            TerminalKey::Pause => out.push(34),
            TerminalKey::Menu => out.push(35),
            TerminalKey::ShiftLeft => out.push(36),
            TerminalKey::ShiftRight => out.push(37),
            TerminalKey::ControlLeft => out.push(38),
            TerminalKey::ControlRight => out.push(39),
            TerminalKey::AltLeft => out.push(40),
            TerminalKey::AltRight => out.push(41),
            TerminalKey::SuperLeft => out.push(42),
            TerminalKey::SuperRight => out.push(43),
        }
        Ok(())
    }
}
impl Decode for TerminalKey {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalKey::Tab),
            1 => Ok(TerminalKey::Enter),
            2 => Ok(TerminalKey::Space),
            3 => Ok(TerminalKey::Escape),
            4 => Ok(TerminalKey::Backspace),
            5 => Ok(TerminalKey::Insert),
            6 => Ok(TerminalKey::Delete),
            7 => Ok(TerminalKey::F1),
            8 => Ok(TerminalKey::F2),
            9 => Ok(TerminalKey::F3),
            10 => Ok(TerminalKey::F4),
            11 => Ok(TerminalKey::F5),
            12 => Ok(TerminalKey::F6),
            13 => Ok(TerminalKey::F7),
            14 => Ok(TerminalKey::F8),
            15 => Ok(TerminalKey::F9),
            16 => Ok(TerminalKey::F10),
            17 => Ok(TerminalKey::F11),
            18 => Ok(TerminalKey::F12),
            19 => Ok(TerminalKey::ArrowUp),
            20 => Ok(TerminalKey::ArrowDown),
            21 => Ok(TerminalKey::ArrowLeft),
            22 => Ok(TerminalKey::ArrowRight),
            23 => Ok(TerminalKey::Home),
            24 => Ok(TerminalKey::End),
            25 => Ok(TerminalKey::PageUp),
            26 => Ok(TerminalKey::PageDown),
            27 => Ok(TerminalKey::NumpadCharacter(char::decode(input)?)),
            28 => Ok(TerminalKey::NumpadEnter),
            29 => Ok(TerminalKey::Character(char::decode(input)?)),
            30 => Ok(TerminalKey::CapsLock),
            31 => Ok(TerminalKey::NumLock),
            32 => Ok(TerminalKey::ScrollLock),
            33 => Ok(TerminalKey::PrintScreen),
            34 => Ok(TerminalKey::Pause),
            35 => Ok(TerminalKey::Menu),
            36 => Ok(TerminalKey::ShiftLeft),
            37 => Ok(TerminalKey::ShiftRight),
            38 => Ok(TerminalKey::ControlLeft),
            39 => Ok(TerminalKey::ControlRight),
            40 => Ok(TerminalKey::AltLeft),
            41 => Ok(TerminalKey::AltRight),
            42 => Ok(TerminalKey::SuperLeft),
            43 => Ok(TerminalKey::SuperRight),
            other => Err(IpcError::Codec(format!("invalid TerminalKey {other}"))),
        }
    }
}

impl Encode for TerminalKeyboardEvent {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            TerminalKeyboardEvent::KeyDown {
                key,
                modifiers,
                metadata,
            } => {
                out.push(0);
                key.encode(out)?;
                modifiers.encode(out)?;
                metadata.encode(out)?;
            }
            TerminalKeyboardEvent::KeyUp {
                key,
                modifiers,
                metadata,
            } => {
                out.push(1);
                key.encode(out)?;
                modifiers.encode(out)?;
                metadata.encode(out)?;
            }
            TerminalKeyboardEvent::Ime(text) => {
                out.push(2);
                text.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for TerminalKeyboardEvent {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalKeyboardEvent::KeyDown {
                key: TerminalKey::decode(input)?,
                modifiers: TerminalModifiers::decode(input)?,
                metadata: TerminalKeyMetadata::decode(input)?,
            }),
            1 => Ok(TerminalKeyboardEvent::KeyUp {
                key: TerminalKey::decode(input)?,
                modifiers: TerminalModifiers::decode(input)?,
                metadata: TerminalKeyMetadata::decode(input)?,
            }),
            2 => Ok(TerminalKeyboardEvent::Ime(String::decode(input)?)),
            other => Err(IpcError::Codec(format!(
                "invalid TerminalKeyboardEvent {other}"
            ))),
        }
    }
}

impl Encode for TerminalPointerPhase {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            TerminalPointerPhase::Down => out.push(0),
            TerminalPointerPhase::Move => out.push(1),
            TerminalPointerPhase::Up => out.push(2),
            TerminalPointerPhase::Cancel => out.push(3),
            TerminalPointerPhase::WheelLine { dx, dy } => {
                out.push(4);
                dx.encode(out)?;
                dy.encode(out)?;
            }
            TerminalPointerPhase::WheelPixel { dx, dy } => {
                out.push(5);
                dx.encode(out)?;
                dy.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for TerminalPointerPhase {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalPointerPhase::Down),
            1 => Ok(TerminalPointerPhase::Move),
            2 => Ok(TerminalPointerPhase::Up),
            3 => Ok(TerminalPointerPhase::Cancel),
            4 => Ok(TerminalPointerPhase::WheelLine {
                dx: f32::decode(input)?,
                dy: f32::decode(input)?,
            }),
            5 => Ok(TerminalPointerPhase::WheelPixel {
                dx: f32::decode(input)?,
                dy: f32::decode(input)?,
            }),
            other => Err(IpcError::Codec(format!(
                "invalid TerminalPointerPhase {other}"
            ))),
        }
    }
}

impl Encode for TerminalPointerButton {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            TerminalPointerButton::None => 0,
            TerminalPointerButton::Left => 1,
            TerminalPointerButton::Right => 2,
            TerminalPointerButton::Middle => 3,
        });
        Ok(())
    }
}
impl Decode for TerminalPointerButton {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalPointerButton::None),
            1 => Ok(TerminalPointerButton::Left),
            2 => Ok(TerminalPointerButton::Right),
            3 => Ok(TerminalPointerButton::Middle),
            other => Err(IpcError::Codec(format!(
                "invalid TerminalPointerButton {other}"
            ))),
        }
    }
}

impl Encode for TerminalPointerEvent {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.position.0.encode(out)?;
        self.position.1.encode(out)?;
        self.phase.encode(out)?;
        self.button.encode(out)?;
        self.pointer_id.encode(out)?;
        self.modifiers.encode(out)
    }
}
impl Decode for TerminalPointerEvent {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(TerminalPointerEvent {
            position: (f32::decode(input)?, f32::decode(input)?),
            phase: TerminalPointerPhase::decode(input)?,
            button: TerminalPointerButton::decode(input)?,
            pointer_id: u64::decode(input)?,
            modifiers: TerminalModifiers::decode(input)?,
        })
    }
}

impl Encode for TerminalFocusEvent {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            TerminalFocusEvent::Gained => 0,
            TerminalFocusEvent::Lost => 1,
        });
        Ok(())
    }
}
impl Decode for TerminalFocusEvent {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalFocusEvent::Gained),
            1 => Ok(TerminalFocusEvent::Lost),
            other => Err(IpcError::Codec(format!(
                "invalid TerminalFocusEvent {other}"
            ))),
        }
    }
}

impl Encode for TerminalEvent {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            TerminalEvent::Keyboard(ev) => {
                out.push(0);
                ev.encode(out)?;
            }
            TerminalEvent::Preedit(preedit) => {
                out.push(1);
                preedit.encode(out)?;
            }
            TerminalEvent::Pointer(ev) => {
                out.push(2);
                ev.encode(out)?;
            }
            TerminalEvent::Focus(ev) => {
                out.push(3);
                ev.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for TerminalEvent {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(TerminalEvent::Keyboard(TerminalKeyboardEvent::decode(
                input,
            )?)),
            1 => Ok(TerminalEvent::Preedit(Preedit::decode(input)?)),
            2 => Ok(TerminalEvent::Pointer(TerminalPointerEvent::decode(input)?)),
            3 => Ok(TerminalEvent::Focus(TerminalFocusEvent::decode(input)?)),
            other => Err(IpcError::Codec(format!("invalid TerminalEvent {other}"))),
        }
    }
}

impl Encode for TabActionDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::New => out.push(0),
            Self::Close(id) => {
                out.push(1);
                id.encode(out)?;
            }
            Self::CloseActive => out.push(2),
            Self::Activate(id) => {
                out.push(3);
                id.encode(out)?;
            }
            Self::Next => out.push(4),
            Self::Previous => out.push(5),
            Self::Numeric(n) => {
                out.push(6);
                n.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for TabActionDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::New),
            1 => Ok(Self::Close(TabIdDto::decode(input)?)),
            2 => Ok(Self::CloseActive),
            3 => Ok(Self::Activate(TabIdDto::decode(input)?)),
            4 => Ok(Self::Next),
            5 => Ok(Self::Previous),
            6 => Ok(Self::Numeric(u8::decode(input)?)),
            other => Err(IpcError::Codec(format!("invalid TabActionDto {other}"))),
        }
    }
}

impl Encode for PaneActionDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Self::SplitHorizontal => 0,
            Self::SplitVertical => 1,
            Self::Close => 2,
            Self::Next => 3,
            Self::Previous => 4,
            Self::Maximize => 5,
        });
        Ok(())
    }
}
impl Decode for PaneActionDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::SplitHorizontal),
            1 => Ok(Self::SplitVertical),
            2 => Ok(Self::Close),
            3 => Ok(Self::Next),
            4 => Ok(Self::Previous),
            5 => Ok(Self::Maximize),
            other => Err(IpcError::Codec(format!("invalid PaneActionDto {other}"))),
        }
    }
}

impl Encode for ScrollActionDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Self::PageUp => 0,
            Self::PageDown => 1,
            Self::Top => 2,
            Self::Bottom => 3,
        });
        Ok(())
    }
}
impl Decode for ScrollActionDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::PageUp),
            1 => Ok(Self::PageDown),
            2 => Ok(Self::Top),
            3 => Ok(Self::Bottom),
            other => Err(IpcError::Codec(format!("invalid ScrollActionDto {other}"))),
        }
    }
}

impl Encode for SearchStepDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Self::Next => 0,
            Self::Previous => 1,
        });
        Ok(())
    }
}
impl Decode for SearchStepDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Next),
            1 => Ok(Self::Previous),
            other => Err(IpcError::Codec(format!("invalid SearchStepDto {other}"))),
        }
    }
}

impl Encode for PaneResizeDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.session_id.encode(out)?;
        self.rows.encode(out)?;
        self.cols.encode(out)
    }
}
impl Decode for PaneResizeDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            session_id: SessionIdDto::decode(input)?,
            rows: usize::decode(input)?,
            cols: usize::decode(input)?,
        })
    }
}

impl Encode for PaneGeometryDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.session_id.encode(out)?;
        self.allocation_origin.0.encode(out)?;
        self.allocation_origin.1.encode(out)?;
        self.allocation_size.0.encode(out)?;
        self.allocation_size.1.encode(out)?;
        self.surface_size.0.encode(out)?;
        self.surface_size.1.encode(out)?;
        self.scale_factor.encode(out)?;
        self.cell_width.encode(out)?;
        self.line_height.encode(out)?;
        self.ascent.encode(out)?;
        self.underline_position.encode(out)?;
        self.underline_thickness.encode(out)?;
        self.strikethrough_position.encode(out)?;
        self.strikethrough_thickness.encode(out)
    }
}
impl Decode for PaneGeometryDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            session_id: SessionIdDto::decode(input)?,
            allocation_origin: (f32::decode(input)?, f32::decode(input)?),
            allocation_size: (u32::decode(input)?, u32::decode(input)?),
            surface_size: (u32::decode(input)?, u32::decode(input)?),
            scale_factor: f32::decode(input)?,
            cell_width: f32::decode(input)?,
            line_height: f32::decode(input)?,
            ascent: f32::decode(input)?,
            underline_position: f32::decode(input)?,
            underline_thickness: f32::decode(input)?,
            strikethrough_position: f32::decode(input)?,
            strikethrough_thickness: f32::decode(input)?,
        })
    }
}

impl Encode for ClientMessage {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::Detach => out.push(0),
            Self::QuitServer => out.push(1),
            Self::TerminalInput { session_id, event } => {
                out.push(2);
                session_id.encode(out)?;
                event.encode(out)?;
            }
            Self::PasteText { session_id, text } => {
                out.push(3);
                session_id.encode(out)?;
                text.encode(out)?;
            }
            Self::ResizePanes(panes) => {
                out.push(4);
                panes.encode(out)?;
            }
            Self::AcknowledgeUpdate {
                session_id,
                update_id,
            } => {
                out.push(5);
                session_id.encode(out)?;
                update_id.encode(out)?;
            }
            Self::RequestFullSync { session_id } => {
                out.push(6);
                session_id.encode(out)?;
            }
            Self::TabAction(action) => {
                out.push(7);
                action.encode(out)?;
            }
            Self::PaneAction(action) => {
                out.push(8);
                action.encode(out)?;
            }
            Self::LaunchProfile {
                profile_id,
                in_new_tab,
            } => {
                out.push(9);
                profile_id.encode(out)?;
                in_new_tab.encode(out)?;
            }
            Self::CopySelection { session_id } => {
                out.push(10);
                session_id.encode(out)?;
            }
            Self::ScrollAction { session_id, action } => {
                out.push(11);
                session_id.encode(out)?;
                action.encode(out)?;
            }
            Self::SearchQuery {
                session_id,
                query,
                step,
            } => {
                out.push(12);
                session_id.encode(out)?;
                query.encode(out)?;
                step.encode(out)?;
            }
            Self::ReloadConfiguration => out.push(13),
            Self::ClipboardReadResponse { request_id, text } => {
                out.push(14);
                request_id.encode(out)?;
                text.encode(out)?;
            }
            Self::SetBackdropAvailable(available) => {
                out.push(15);
                available.encode(out)?;
            }
            Self::Ping { seq } => {
                out.push(16);
                seq.encode(out)?;
            }
            Self::SetPaneGeometry(geometries) => {
                out.push(17);
                geometries.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for ClientMessage {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::Detach),
            1 => Ok(Self::QuitServer),
            2 => Ok(Self::TerminalInput {
                session_id: SessionIdDto::decode(input)?,
                event: TerminalEvent::decode(input)?,
            }),
            3 => Ok(Self::PasteText {
                session_id: SessionIdDto::decode(input)?,
                text: String::decode(input)?,
            }),
            4 => Ok(Self::ResizePanes(Vec::<PaneResizeDto>::decode(input)?)),
            5 => Ok(Self::AcknowledgeUpdate {
                session_id: SessionIdDto::decode(input)?,
                update_id: u64::decode(input)?,
            }),
            6 => Ok(Self::RequestFullSync {
                session_id: SessionIdDto::decode(input)?,
            }),
            7 => Ok(Self::TabAction(TabActionDto::decode(input)?)),
            8 => Ok(Self::PaneAction(PaneActionDto::decode(input)?)),
            9 => Ok(Self::LaunchProfile {
                profile_id: String::decode(input)?,
                in_new_tab: bool::decode(input)?,
            }),
            10 => Ok(Self::CopySelection {
                session_id: SessionIdDto::decode(input)?,
            }),
            11 => Ok(Self::ScrollAction {
                session_id: SessionIdDto::decode(input)?,
                action: ScrollActionDto::decode(input)?,
            }),
            12 => Ok(Self::SearchQuery {
                session_id: SessionIdDto::decode(input)?,
                query: Option::<String>::decode(input)?,
                step: Option::<SearchStepDto>::decode(input)?,
            }),
            13 => Ok(Self::ReloadConfiguration),
            14 => Ok(Self::ClipboardReadResponse {
                request_id: u64::decode(input)?,
                text: Option::<String>::decode(input)?,
            }),
            15 => Ok(Self::SetBackdropAvailable(bool::decode(input)?)),
            16 => Ok(Self::Ping {
                seq: u64::decode(input)?,
            }),
            17 => Ok(Self::SetPaneGeometry(Vec::<PaneGeometryDto>::decode(
                input,
            )?)),
            other => Err(IpcError::Codec(format!("invalid ClientMessage {other}"))),
        }
    }
}

impl Encode for HostEffectDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        match self {
            Self::SetClipboard(text) => {
                out.push(0);
                text.encode(out)?;
            }
            Self::RequestClipboardRead { request_id } => {
                out.push(1);
                request_id.encode(out)?;
            }
            Self::OpenHyperlink(uri) => {
                out.push(2);
                uri.encode(out)?;
            }
            Self::SetWindowTitle(title) => {
                out.push(3);
                title.encode(out)?;
            }
            Self::Notice { is_error, message } => {
                out.push(4);
                is_error.encode(out)?;
                message.encode(out)?;
            }
        }
        Ok(())
    }
}
impl Decode for HostEffectDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Self::SetClipboard(String::decode(input)?)),
            1 => Ok(Self::RequestClipboardRead {
                request_id: u64::decode(input)?,
            }),
            2 => Ok(Self::OpenHyperlink(String::decode(input)?)),
            3 => Ok(Self::SetWindowTitle(String::decode(input)?)),
            4 => Ok(Self::Notice {
                is_error: bool::decode(input)?,
                message: String::decode(input)?,
            }),
            other => Err(IpcError::Codec(format!("invalid HostEffectDto {other}"))),
        }
    }
}

impl Encode for Osc52WritePolicy {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        out.push(match self {
            Osc52WritePolicy::Allow => 0,
            Osc52WritePolicy::Deny => 1,
            Osc52WritePolicy::Confirm => 2,
        });
        Ok(())
    }
}
impl Decode for Osc52WritePolicy {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        match u8::decode(input)? {
            0 => Ok(Osc52WritePolicy::Allow),
            1 => Ok(Osc52WritePolicy::Deny),
            2 => Ok(Osc52WritePolicy::Confirm),
            other => Err(IpcError::Codec(format!("invalid Osc52WritePolicy {other}"))),
        }
    }
}

impl Encode for RawKeybinding {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.modifiers.encode(out)?;
        self.key.encode(out)
    }
}
impl Decode for RawKeybinding {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(RawKeybinding {
            modifiers: Vec::<String>::decode(input)?,
            key: String::decode(input)?,
        })
    }
}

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

impl Encode for ConfigUpdateDto {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), IpcError> {
        self.font_family.encode(out)?;
        self.font_size.encode(out)?;
        self.palette.encode(out)?;
        self.osc52_write.encode(out)?;
        self.raw_keybindings.encode(out)?;
        self.diagnostics.encode(out)
    }
}
impl Decode for ConfigUpdateDto {
    fn decode(input: &mut Cursor<'_>) -> Result<Self, IpcError> {
        Ok(Self {
            font_family: Option::<String>::decode(input)?,
            font_size: f32::decode(input)?,
            palette: Palette::decode(input)?,
            osc52_write: Osc52WritePolicy::decode(input)?,
            raw_keybindings: RawKeybindings::decode(input)?,
            diagnostics: Vec::<(bool, String)>::decode(input)?,
        })
    }
}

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
                config.encode(out)?;
            }
            Self::WorkspaceTopologyChanged(topology) => {
                out.push(1);
                topology.encode(out)?;
            }
            Self::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                out.push(2);
                session_id.encode(out)?;
                update_id.encode(out)?;
                projection.encode(out)?;
            }
            Self::HostEffect(effect) => {
                out.push(3);
                effect.encode(out)?;
            }
            Self::FocusWindow => out.push(4),
            Self::LastTabClosed => out.push(5),
            Self::ServerQuitting => out.push(6),
            Self::ConfigReloaded(config) => {
                out.push(7);
                config.encode(out)?;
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
                spans.encode(out)?;
            }
            Self::Pong { seq } => {
                out.push(9);
                seq.encode(out)?;
            }
        }
        Ok(())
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
            other => Err(IpcError::Codec(format!("invalid ServerMessage {other}"))),
        }
    }
}

#[cfg(test)]
mod tests;
