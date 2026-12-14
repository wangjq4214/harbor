//! GPU-independent Kitty graphics protocol decoder and resource types.

pub mod decoder;

#[cfg(test)]
mod decoder_tests;

pub use decoder::{
    Compression, CursorMovement, DecodedImage, DeleteSelector, GraphicsAction, ImageFormat,
    KittyGraphicsDecoder, MAX_CONTROL_HEADER_BYTES, MAX_DECODED_RGBA_BYTES,
    MAX_ENCODED_PAYLOAD_BYTES, MAX_IMAGE_DIMENSION, PlacementSpec, QuietMode, TransferMedium,
    format_kitty_reply,
};
