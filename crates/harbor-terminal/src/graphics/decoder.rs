//! Incremental Kitty graphics APC protocol decoder (`ESC _ G ... ST`).
//!
//! Pure protocol state machine with zero `Screen` or `wgpu` dependencies.
//! Supports direct transfer (`t=d`), chunking (`m=0/1`), `f=24`/`32`/`100`,
//! optional `o=z` zlib decompression, actions `a=q`/`t`/`T`/`p`/`d`, and
//! quiet-response modes `q=0/1/2` within hard per-frame/image ceilings.

use std::io::{Cursor, Read};

/// Maximum control header length before `;` in a single Kitty APC frame.
pub const MAX_CONTROL_HEADER_BYTES: usize = 4096;
/// Maximum encoded base64 payload bytes per transfer (across all chunks).
pub const MAX_ENCODED_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// Maximum decoded image width or height in pixels.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;
/// Maximum decoded RGBA byte count per image (`16 MiB`).
pub const MAX_DECODED_RGBA_BYTES: usize = 16 * 1024 * 1024;

/// Quiet-response mode (`q=` key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QuietMode {
    /// `q=0` (default): emit both `OK` and error replies.
    #[default]
    Normal = 0,
    /// `q=1`: suppress `OK` replies; still emit error replies.
    SuppressOk = 1,
    /// `q=2`: suppress all replies (`OK` and errors).
    SuppressAll = 2,
}

/// Transfer medium (`t=` key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransferMedium {
    /// `t=d` (default): direct inline base64 payload.
    #[default]
    Direct,
}

/// Pixel format (`f=` key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ImageFormat {
    /// `f=24`: 24-bit RGB.
    Rgb,
    /// `f=32` (default): 32-bit RGBA.
    #[default]
    Rgba,
    /// `f=100`: PNG compressed image.
    Png,
}

/// Optional payload compression (`o=` key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Compression {
    #[default]
    None,
    /// `o=z`: RFC 1950 zlib compressed stream.
    Zlib,
}

/// Cursor advancement behavior after displaying a placement (`C=` key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CursorMovement {
    /// `C=0` (default): advance cursor past placement.
    #[default]
    Move = 0,
    /// `C=1`: leave cursor stationary.
    Stay = 1,
}

/// Validated RGBA image produced by the decoder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Placement parameters for `a=T` and `a=p`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlacementSpec {
    pub placement_id: Option<u32>,
    pub src_x: u32,
    pub src_y: u32,
    pub src_width: u32,
    pub src_height: u32,
    pub cell_x_offset: u32,
    pub cell_y_offset: u32,
    pub cols: Option<u32>,
    pub rows: Option<u32>,
    pub z_index: i32,
    pub cursor_movement: CursorMovement,
}

/// Supported delete selectors (`a=d`, `d=` key).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeleteSelector {
    /// `a` / `A`: delete all visible placements.
    All,
    /// `i` / `I`: delete by image ID (and optional placement ID).
    ById { id: u32, placement_id: Option<u32> },
    /// `n` / `N`: delete by image number (and optional placement ID).
    ByNumber {
        image_number: u32,
        placement_id: Option<u32>,
    },
    /// `p` / `P`: delete at 1-based cell coordinates `(x, y)`.
    AtPosition { x: u32, y: u32 },
    /// `c` / `C`: delete placements intersecting the cursor cell.
    AtCursor,
    /// `x` / `X`: delete placements intersecting 1-based column `x`.
    AtColumn { x: u32 },
    /// `y` / `Y`: delete placements intersecting 1-based row `y`.
    AtRow { y: u32 },
    /// `z` / `Z`: delete placements with matching z-index `z`.
    AtZIndex { z: i32 },
    /// `r` / `R`: delete image IDs in inclusive range `min_id..=max_id`.
    ByIdRange { min_id: u32, max_id: u32 },
}

/// Constrained actions emitted by [`KittyGraphicsDecoder`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphicsAction {
    Query {
        id: Option<u32>,
        image_number: Option<u32>,
        quiet: QuietMode,
    },
    Transmit {
        image: DecodedImage,
        id: Option<u32>,
        image_number: Option<u32>,
        quiet: QuietMode,
        display: Option<PlacementSpec>,
    },
    Place {
        id: Option<u32>,
        image_number: Option<u32>,
        placement: PlacementSpec,
        quiet: QuietMode,
    },
    Delete {
        selector: DeleteSelector,
        free_data: bool,
        quiet: QuietMode,
    },
    Reply(Vec<u8>),
}

/// Formats a standard Kitty graphics APC reply (`ESC _ G ... ; <message> ESC \`).
pub fn format_kitty_reply(
    id: Option<u32>,
    image_number: Option<u32>,
    placement_id: Option<u32>,
    message: &str,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + message.len());
    out.extend_from_slice(b"\x1b_G");
    let mut has_meta = false;
    if let Some(id) = id {
        out.extend_from_slice(format!("i={id}").as_bytes());
        has_meta = true;
    }
    if let Some(number) = image_number {
        if has_meta {
            out.push(b',');
        }
        out.extend_from_slice(format!("I={number}").as_bytes());
        has_meta = true;
    }
    if let Some(pid) = placement_id {
        if has_meta {
            out.push(b',');
        }
        out.extend_from_slice(format!("p={pid}").as_bytes());
    }
    out.push(b';');
    out.extend_from_slice(message.as_bytes());
    out.extend_from_slice(b"\x1b\\");
    out
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ActionKind {
    Query,
    #[default]
    Transmit,
    TransmitAndDisplay,
    Place,
    Delete,
}

#[derive(Clone, Copy, Debug, Default)]
struct ParsedHeader {
    action: ActionKind,
    action_explicit: bool,
    transfer: TransferMedium,
    format: ImageFormat,
    compression: Compression,
    quiet: QuietMode,
    more: bool,
    id: Option<u32>,
    image_number: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    placement: PlacementSpec,
    delete_target: Option<u8>,
}

#[derive(Debug)]
struct ChunkedTransfer {
    header: ParsedHeader,
    encoded_payload: Vec<u8>,
    aborted: bool,
}

#[derive(Debug)]
enum DecodeError {
    Invalid(&'static str),
    Unsupported(&'static str),
    TooLarge(&'static str),
}

impl DecodeError {
    fn code_and_msg(&self) -> (&'static str, &'static str) {
        match self {
            Self::Invalid(msg) => ("EINVAL", msg),
            Self::Unsupported(msg) => ("ENOTSUP", msg),
            Self::TooLarge(msg) => ("EFBIG", msg),
        }
    }
}

/// Streaming Kitty graphics APC decoder with bounded staging buffers.
#[derive(Debug, Default)]
pub struct KittyGraphicsDecoder {
    header_buf: Vec<u8>,
    payload_buf: Vec<u8>,
    seen_semicolon: bool,
    header_overflow: bool,
    payload_overflow: bool,
    chunked: Option<ChunkedTransfer>,
}

impl KittyGraphicsDecoder {
    /// Clears both active frame and any in-flight chunked transfer state (e.g. on `RIS`).
    pub fn reset(&mut self) {
        self.clear_frame();
        self.chunked = None;
    }

    /// Starts collecting a new Kitty graphics APC frame (`ESC _ G`).
    pub fn start(&mut self) {
        self.clear_frame();
    }

    /// Feeds one raw byte between `ESC _ G` and `ST`/`CAN`/`SUB`.
    pub fn put(&mut self, byte: u8) {
        if !self.seen_semicolon {
            if byte == b';' {
                self.seen_semicolon = true;
            } else if self.header_buf.len() < MAX_CONTROL_HEADER_BYTES {
                self.header_buf.push(byte);
            } else {
                self.header_overflow = true;
            }
            return;
        }

        if self.payload_overflow || self.chunked.as_ref().is_some_and(|c| c.aborted) {
            return;
        }

        let prior_len = self
            .chunked
            .as_ref()
            .map_or(0, |chunked| chunked.encoded_payload.len());
        if prior_len + self.payload_buf.len() < MAX_ENCODED_PAYLOAD_BYTES {
            self.payload_buf.push(byte);
        } else {
            self.payload_overflow = true;
            self.payload_buf.clear();
        }
    }

    /// Completes the current Kitty APC frame.
    ///
    /// When `terminated` is `false` (`CAN`/`SUB`), discards both the current
    /// frame and any in-flight chunked transfer silently.
    pub fn finish(&mut self, terminated: bool) -> Option<GraphicsAction> {
        if !terminated {
            self.reset();
            return None;
        }

        let header_buf = std::mem::take(&mut self.header_buf);
        let payload_buf = std::mem::take(&mut self.payload_buf);
        let header_overflow = self.header_overflow;
        let payload_overflow = self.payload_overflow;
        self.clear_frame();

        if header_overflow {
            let quiet = self
                .chunked
                .as_ref()
                .map_or(QuietMode::Normal, |c| c.header.quiet);
            let id = self.chunked.as_ref().and_then(|c| c.header.id);
            let num = self.chunked.as_ref().and_then(|c| c.header.image_number);
            let pid = self
                .chunked
                .as_ref()
                .and_then(|c| c.header.placement.placement_id);
            self.chunked = None;
            return error_reply(
                id,
                num,
                pid,
                quiet,
                DecodeError::TooLarge("control header exceeds 4096 bytes"),
            );
        }

        let parsed = match parse_header(&header_buf) {
            Ok(parsed) => parsed,
            Err((partial, err)) => {
                let quiet = self
                    .chunked
                    .as_ref()
                    .map_or(partial.quiet, |c| c.header.quiet);
                let id = self
                    .chunked
                    .as_ref()
                    .and_then(|c| c.header.id)
                    .or(partial.id);
                let num = self
                    .chunked
                    .as_ref()
                    .and_then(|c| c.header.image_number)
                    .or(partial.image_number);
                let pid = self
                    .chunked
                    .as_ref()
                    .and_then(|c| c.header.placement.placement_id)
                    .or(partial.placement.placement_id);
                let already_aborted = self.chunked.as_ref().is_some_and(|c| c.aborted);
                if partial.more {
                    if let Some(chunked) = self.chunked.as_mut() {
                        chunked.aborted = true;
                        chunked.encoded_payload.clear();
                    } else {
                        self.chunked = Some(ChunkedTransfer {
                            header: partial,
                            encoded_payload: Vec::new(),
                            aborted: true,
                        });
                    }
                } else {
                    self.chunked = None;
                }
                if already_aborted {
                    return None;
                }
                return error_reply(id, num, pid, quiet, err);
            }
        };

        if let Some(mut chunked) = self.chunked.take() {
            if parsed.action_explicit
                && matches!(
                    parsed.action,
                    ActionKind::Place | ActionKind::Delete | ActionKind::Query
                )
                && parsed.action != chunked.header.action
            {
                // New independent non-transmit command cancels any unfinished chunked transfer.
            } else {
                if chunked.aborted {
                    if parsed.more {
                        self.chunked = Some(chunked);
                    }
                    return None;
                }

                if payload_overflow
                    || chunked.encoded_payload.len() + payload_buf.len() > MAX_ENCODED_PAYLOAD_BYTES
                {
                    let reply = error_reply(
                        chunked.header.id,
                        chunked.header.image_number,
                        chunked.header.placement.placement_id,
                        chunked.header.quiet,
                        DecodeError::TooLarge("encoded payload exceeds 16 MiB"),
                    );
                    if parsed.more {
                        chunked.aborted = true;
                        chunked.encoded_payload.clear();
                        self.chunked = Some(chunked);
                    }
                    return reply;
                }

                chunked.encoded_payload.extend_from_slice(&payload_buf);
                if parsed.more {
                    self.chunked = Some(chunked);
                    return None;
                }

                return decode_complete(chunked.header, &chunked.encoded_payload);
            }
        }

        if payload_overflow || payload_buf.len() > MAX_ENCODED_PAYLOAD_BYTES {
            let reply = error_reply(
                parsed.id,
                parsed.image_number,
                parsed.placement.placement_id,
                parsed.quiet,
                DecodeError::TooLarge("encoded payload exceeds 16 MiB"),
            );
            if parsed.more {
                self.chunked = Some(ChunkedTransfer {
                    header: parsed,
                    encoded_payload: Vec::new(),
                    aborted: true,
                });
            }
            return reply;
        }

        if parsed.more {
            if !matches!(
                parsed.action,
                ActionKind::Transmit | ActionKind::TransmitAndDisplay | ActionKind::Query
            ) {
                let reply = error_reply(
                    parsed.id,
                    parsed.image_number,
                    parsed.placement.placement_id,
                    parsed.quiet,
                    DecodeError::Invalid("chunking is only valid for transmit/query actions"),
                );
                self.chunked = Some(ChunkedTransfer {
                    header: parsed,
                    encoded_payload: Vec::new(),
                    aborted: true,
                });
                return reply;
            }

            self.chunked = Some(ChunkedTransfer {
                header: parsed,
                encoded_payload: payload_buf,
                aborted: false,
            });
            return None;
        }

        decode_complete(parsed, &payload_buf)
    }

    fn clear_frame(&mut self) {
        self.header_buf.clear();
        self.payload_buf.clear();
        self.seen_semicolon = false;
        self.header_overflow = false;
        self.payload_overflow = false;
    }
}

fn error_reply(
    id: Option<u32>,
    image_number: Option<u32>,
    placement_id: Option<u32>,
    quiet: QuietMode,
    err: DecodeError,
) -> Option<GraphicsAction> {
    if quiet == QuietMode::SuppressAll {
        return None;
    }
    let (code, msg) = err.code_and_msg();
    let formatted = format!("{code}:{msg}");
    Some(GraphicsAction::Reply(format_kitty_reply(
        id,
        image_number,
        placement_id,
        &formatted,
    )))
}

fn parse_header(raw: &[u8]) -> Result<ParsedHeader, (ParsedHeader, DecodeError)> {
    let mut header = ParsedHeader::default();
    if raw.is_empty() {
        return Ok(header);
    }

    // Parse all key=value pairs first so quiet/id metadata can be honored on errors.
    let mut deferred_error: Option<DecodeError> = None;
    let mut set_err = |err: DecodeError| {
        if deferred_error.is_none() {
            deferred_error = Some(err);
        }
    };

    for segment in raw.split(|&b| b == b',') {
        if segment.is_empty() {
            set_err(DecodeError::Invalid("empty control segment"));
            continue;
        }
        let Some(eq_pos) = segment.iter().position(|&b| b == b'=') else {
            set_err(DecodeError::Invalid("missing '=' in control segment"));
            continue;
        };
        let key = &segment[..eq_pos];
        let val = &segment[eq_pos + 1..];
        if key.len() != 1 || val.is_empty() {
            set_err(DecodeError::Invalid("malformed key=value pair"));
            continue;
        }

        match key[0] {
            b'a' => {
                header.action_explicit = true;
                match val {
                    b"q" => header.action = ActionKind::Query,
                    b"t" => header.action = ActionKind::Transmit,
                    b"T" => header.action = ActionKind::TransmitAndDisplay,
                    b"p" => header.action = ActionKind::Place,
                    b"d" => header.action = ActionKind::Delete,
                    _ => set_err(DecodeError::Invalid("unsupported action key")),
                }
            }
            b't' => match val {
                b"d" => header.transfer = TransferMedium::Direct,
                b"f" | b"t" | b"s" => set_err(DecodeError::Unsupported(
                    "only direct transfer (t=d) is supported",
                )),
                _ => set_err(DecodeError::Invalid("invalid transfer medium")),
            },
            b'f' => match parse_u32(val) {
                Some(24) => header.format = ImageFormat::Rgb,
                Some(32) => header.format = ImageFormat::Rgba,
                Some(100) => header.format = ImageFormat::Png,
                Some(_) => set_err(DecodeError::Unsupported("unsupported pixel format")),
                None => set_err(DecodeError::Invalid("invalid pixel format value")),
            },
            b'o' => match val {
                b"z" => header.compression = Compression::Zlib,
                _ => set_err(DecodeError::Unsupported("unsupported compression mode")),
            },
            b'm' => match val {
                b"0" => header.more = false,
                b"1" => header.more = true,
                _ => set_err(DecodeError::Invalid("invalid chunk continuation flag")),
            },
            b'q' => match val {
                b"0" => header.quiet = QuietMode::Normal,
                b"1" => header.quiet = QuietMode::SuppressOk,
                b"2" => header.quiet = QuietMode::SuppressAll,
                _ => set_err(DecodeError::Invalid("invalid quiet mode")),
            },
            b'i' => match parse_u32(val) {
                Some(v) => header.id = (v > 0).then_some(v),
                None => set_err(DecodeError::Invalid("invalid image id")),
            },
            b'I' => match parse_u32(val) {
                Some(v) => header.image_number = (v > 0).then_some(v),
                None => set_err(DecodeError::Invalid("invalid image number")),
            },
            b'p' => match parse_u32(val) {
                Some(v) => header.placement.placement_id = (v > 0).then_some(v),
                None => set_err(DecodeError::Invalid("invalid placement id")),
            },
            b's' => match parse_u32(val) {
                Some(v) => header.width = Some(v),
                None => set_err(DecodeError::Invalid("invalid image width")),
            },
            b'v' => match parse_u32(val) {
                Some(v) => header.height = Some(v),
                None => set_err(DecodeError::Invalid("invalid image height")),
            },
            b'x' => match parse_u32(val) {
                Some(v) => header.placement.src_x = v,
                None => set_err(DecodeError::Invalid("invalid x coordinate")),
            },
            b'y' => match parse_u32(val) {
                Some(v) => header.placement.src_y = v,
                None => set_err(DecodeError::Invalid("invalid y coordinate")),
            },
            b'w' => match parse_u32(val) {
                Some(v) => header.placement.src_width = v,
                None => set_err(DecodeError::Invalid("invalid source width")),
            },
            b'h' => match parse_u32(val) {
                Some(v) => header.placement.src_height = v,
                None => set_err(DecodeError::Invalid("invalid source height")),
            },
            b'X' => match parse_u32(val) {
                Some(v) => header.placement.cell_x_offset = v,
                None => set_err(DecodeError::Invalid("invalid cell X offset")),
            },
            b'Y' => match parse_u32(val) {
                Some(v) => header.placement.cell_y_offset = v,
                None => set_err(DecodeError::Invalid("invalid cell Y offset")),
            },
            b'c' => match parse_u32(val) {
                Some(v) => header.placement.cols = (v > 0).then_some(v),
                None => set_err(DecodeError::Invalid("invalid columns value")),
            },
            b'r' => match parse_u32(val) {
                Some(v) => header.placement.rows = (v > 0).then_some(v),
                None => set_err(DecodeError::Invalid("invalid rows value")),
            },
            b'z' => match parse_i32(val) {
                Some(v) => header.placement.z_index = v,
                None => set_err(DecodeError::Invalid("invalid z-index")),
            },
            b'C' => match val {
                b"0" => header.placement.cursor_movement = CursorMovement::Move,
                b"1" => header.placement.cursor_movement = CursorMovement::Stay,
                _ => set_err(DecodeError::Invalid("invalid cursor movement flag")),
            },
            b'd' => {
                if val.len() == 1 {
                    header.delete_target = Some(val[0]);
                } else {
                    set_err(DecodeError::Invalid("invalid delete target"));
                }
            }
            _ => {
                if !key[0].is_ascii_alphanumeric() {
                    set_err(DecodeError::Invalid("invalid control key"));
                }
            }
        }
    }

    if let Some(err) = deferred_error {
        return Err((header, err));
    }
    Ok(header)
}

fn parse_u32(bytes: &[u8]) -> Option<u32> {
    std::str::from_utf8(bytes).ok()?.parse::<u32>().ok()
}

fn parse_i32(bytes: &[u8]) -> Option<i32> {
    std::str::from_utf8(bytes).ok()?.parse::<i32>().ok()
}

fn decode_complete(header: ParsedHeader, encoded_payload: &[u8]) -> Option<GraphicsAction> {
    let pid = header.placement.placement_id;
    match header.action {
        ActionKind::Query => {
            if let Err(err) = validate_query_params(&header, encoded_payload) {
                return error_reply(header.id, header.image_number, pid, header.quiet, err);
            }
            Some(GraphicsAction::Query {
                id: header.id,
                image_number: header.image_number,
                quiet: header.quiet,
            })
        }
        ActionKind::Place => {
            if !encoded_payload.is_empty() {
                return error_reply(
                    header.id,
                    header.image_number,
                    pid,
                    header.quiet,
                    DecodeError::Invalid("place action must not carry payload"),
                );
            }
            if header.id.is_none() && header.image_number.is_none() {
                return error_reply(
                    header.id,
                    header.image_number,
                    pid,
                    header.quiet,
                    DecodeError::Invalid("place action requires image id or number"),
                );
            }
            Some(GraphicsAction::Place {
                id: header.id,
                image_number: header.image_number,
                placement: header.placement,
                quiet: header.quiet,
            })
        }
        ActionKind::Delete => match parse_delete_action(&header, encoded_payload) {
            Ok((selector, free_data)) => Some(GraphicsAction::Delete {
                selector,
                free_data,
                quiet: header.quiet,
            }),
            Err(err) => error_reply(header.id, header.image_number, pid, header.quiet, err),
        },
        ActionKind::Transmit | ActionKind::TransmitAndDisplay => {
            match decode_image(&header, encoded_payload) {
                Ok(image) => Some(GraphicsAction::Transmit {
                    image,
                    id: header.id,
                    image_number: header.image_number,
                    quiet: header.quiet,
                    display: (header.action == ActionKind::TransmitAndDisplay)
                        .then_some(header.placement),
                }),
                Err(err) => error_reply(header.id, header.image_number, pid, header.quiet, err),
            }
        }
    }
}

fn validate_query_params(header: &ParsedHeader, encoded_payload: &[u8]) -> Result<(), DecodeError> {
    if let (Some(w), Some(h)) = (header.width, header.height) {
        validate_dimensions(w, h)?;
    } else if header.width.is_some_and(|w| w > MAX_IMAGE_DIMENSION)
        || header.height.is_some_and(|h| h > MAX_IMAGE_DIMENSION)
    {
        return Err(DecodeError::TooLarge("image dimensions exceed 4096x4096"));
    }

    if !encoded_payload.is_empty() {
        let _ = decode_base64(encoded_payload)?;
    }
    Ok(())
}

fn parse_delete_action(
    header: &ParsedHeader,
    encoded_payload: &[u8],
) -> Result<(DeleteSelector, bool), DecodeError> {
    if !encoded_payload.is_empty() {
        return Err(DecodeError::Invalid("delete action must not carry payload"));
    }
    let target = header.delete_target.unwrap_or(b'a');
    let free_data = target.is_ascii_uppercase();
    let selector = match target.to_ascii_lowercase() {
        b'a' => DeleteSelector::All,
        b'i' => {
            let id = header
                .id
                .ok_or(DecodeError::Invalid("delete by id requires i=<id>"))?;
            DeleteSelector::ById {
                id,
                placement_id: header.placement.placement_id,
            }
        }
        b'n' => {
            let image_number = header
                .image_number
                .ok_or(DecodeError::Invalid("delete by number requires I=<num>"))?;
            DeleteSelector::ByNumber {
                image_number,
                placement_id: header.placement.placement_id,
            }
        }
        b'p' => DeleteSelector::AtPosition {
            x: header.placement.src_x,
            y: header.placement.src_y,
        },
        b'c' => DeleteSelector::AtCursor,
        b'x' => DeleteSelector::AtColumn {
            x: header.placement.src_x,
        },
        b'y' => DeleteSelector::AtRow {
            y: header.placement.src_y,
        },
        b'z' => DeleteSelector::AtZIndex {
            z: header.placement.z_index,
        },
        b'r' => {
            let min_id = header.placement.src_x;
            let max_id = header.placement.src_y;
            if min_id == 0 || min_id > max_id {
                return Err(DecodeError::Invalid("delete range requires 1 <= x <= y"));
            }
            DeleteSelector::ByIdRange { min_id, max_id }
        }
        _ => return Err(DecodeError::Invalid("unsupported delete selector")),
    };
    Ok((selector, free_data))
}

fn decode_image(
    header: &ParsedHeader,
    encoded_payload: &[u8],
) -> Result<DecodedImage, DecodeError> {
    let base64_decoded = decode_base64(encoded_payload)?;
    let raw = match header.compression {
        Compression::None => base64_decoded,
        Compression::Zlib => decompress_zlib(&base64_decoded)?,
    };

    match header.format {
        ImageFormat::Png => {
            if header.width.is_some_and(|w| w > MAX_IMAGE_DIMENSION)
                || header.height.is_some_and(|h| h > MAX_IMAGE_DIMENSION)
            {
                return Err(DecodeError::TooLarge("image dimensions exceed 4096x4096"));
            }
            decode_png(&raw)
        }
        ImageFormat::Rgba | ImageFormat::Rgb => {
            let width = header.width.ok_or(DecodeError::Invalid(
                "raw pixel transfer requires s=<width>",
            ))?;
            let height = header.height.ok_or(DecodeError::Invalid(
                "raw pixel transfer requires v=<height>",
            ))?;
            validate_dimensions(width, height)?;
            let pixel_count = (width as usize)
                .checked_mul(height as usize)
                .ok_or(DecodeError::TooLarge("image dimensions overflow"))?;
            let bpp = if header.format == ImageFormat::Rgba {
                4
            } else {
                3
            };
            let expected = pixel_count
                .checked_mul(bpp)
                .ok_or(DecodeError::TooLarge("image payload overflow"))?;
            if raw.len() != expected {
                return Err(DecodeError::Invalid(
                    "raw pixel payload length does not match dimensions",
                ));
            }
            let rgba = if header.format == ImageFormat::Rgba {
                raw
            } else {
                let mut out = Vec::with_capacity(pixel_count * 4);
                for rgb in raw.as_chunks::<3>().0 {
                    out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
                out
            };
            Ok(DecodedImage {
                width,
                height,
                rgba,
            })
        }
    }
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), DecodeError> {
    if width == 0 || height == 0 {
        return Err(DecodeError::Invalid("image dimensions must be non-zero"));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(DecodeError::TooLarge("image dimensions exceed 4096x4096"));
    }
    let rgba_bytes = u64::from(width) * u64::from(height) * 4;
    if rgba_bytes > MAX_DECODED_RGBA_BYTES as u64 {
        return Err(DecodeError::TooLarge("decoded RGBA exceeds 16 MiB"));
    }
    Ok(())
}

fn decompress_zlib(input: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let decoder = flate2::read::ZlibDecoder::new(input);
    let mut limited = decoder.take((MAX_DECODED_RGBA_BYTES + 1) as u64);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|_| DecodeError::Invalid("corrupt zlib payload"))?;
    if out.len() > MAX_DECODED_RGBA_BYTES {
        return Err(DecodeError::TooLarge("decompressed payload exceeds 16 MiB"));
    }
    Ok(out)
}

fn decode_png(raw: &[u8]) -> Result<DecodedImage, DecodeError> {
    let limits = png::Limits {
        bytes: MAX_DECODED_RGBA_BYTES,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(raw), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|_| DecodeError::Invalid("corrupt PNG header"))?;

    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    validate_dimensions(width, height)?;

    let buf_size = reader
        .output_buffer_size()
        .ok_or(DecodeError::TooLarge("PNG output size overflow"))?;
    if buf_size > MAX_DECODED_RGBA_BYTES {
        return Err(DecodeError::TooLarge("PNG output exceeds 16 MiB"));
    }

    let mut buf = vec![0u8; buf_size];
    let output_info = reader
        .next_frame(&mut buf)
        .map_err(|_| DecodeError::Invalid("corrupt PNG image data"))?;
    if output_info.bit_depth != png::BitDepth::Eight {
        return Err(DecodeError::Unsupported("unsupported PNG bit depth"));
    }
    let frame = &buf[..output_info.buffer_size()];
    let pixel_count = (width as usize) * (height as usize);
    let rgba = match output_info.color_type {
        png::ColorType::Rgba => {
            if frame.len() != pixel_count * 4 {
                return Err(DecodeError::Invalid("corrupt PNG RGBA frame"));
            }
            frame.to_vec()
        }
        png::ColorType::Rgb => {
            if frame.len() != pixel_count * 3 {
                return Err(DecodeError::Invalid("corrupt PNG RGB frame"));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for rgb in frame.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            out
        }
        png::ColorType::Grayscale => {
            if frame.len() != pixel_count {
                return Err(DecodeError::Invalid("corrupt PNG grayscale frame"));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &g in frame {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            if frame.len() != pixel_count * 2 {
                return Err(DecodeError::Invalid("corrupt PNG gray-alpha frame"));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for ga in frame.as_chunks::<2>().0 {
                out.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
            }
            out
        }
        png::ColorType::Indexed => {
            return Err(DecodeError::Invalid("unexpected unexpanded PNG palette"));
        }
    };

    Ok(DecodedImage {
        width,
        height,
        rgba,
    })
}

fn decode_base64(input: &[u8]) -> Result<Vec<u8>, DecodeError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    if !input.len().is_multiple_of(4) {
        return Err(DecodeError::Invalid("invalid base64 length"));
    }

    let mut pad = 0usize;
    if input.ends_with(b"==") {
        pad = 2;
    } else if input.ends_with(b"=") {
        pad = 1;
    }

    let out_len = (input.len() / 4) * 3 - pad;
    let mut out = Vec::with_capacity(out_len);
    let last_quad = input.len() - 4;

    for (offset, chunk) in input.as_chunks::<4>().0.iter().enumerate() {
        let is_last = offset * 4 == last_quad;
        let a = decode_b64_digit(chunk[0]).ok_or(DecodeError::Invalid("invalid base64 byte"))?;
        let b = decode_b64_digit(chunk[1]).ok_or(DecodeError::Invalid("invalid base64 byte"))?;

        if is_last && pad == 2 {
            if chunk[2] != b'=' || chunk[3] != b'=' {
                return Err(DecodeError::Invalid("invalid base64 padding"));
            }
            out.push((a << 2) | (b >> 4));
            continue;
        }

        let c = decode_b64_digit(chunk[2]).ok_or(DecodeError::Invalid("invalid base64 byte"))?;
        if is_last && pad == 1 {
            if chunk[3] != b'=' {
                return Err(DecodeError::Invalid("invalid base64 padding"));
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            continue;
        }

        let d = decode_b64_digit(chunk[3]).ok_or(DecodeError::Invalid("invalid base64 byte"))?;
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }

    Ok(out)
}

fn decode_b64_digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}
