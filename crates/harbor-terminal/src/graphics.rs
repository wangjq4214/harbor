//! GPU-independent Kitty graphics protocol decoder and resource types.

pub mod decoder;
pub mod placement;
pub mod store;

#[cfg(test)]
mod decoder_tests;
#[cfg(test)]
mod store_tests;

pub use decoder::{
    Compression, CursorMovement, DecodedImage, DeleteSelector, GraphicsAction, ImageFormat,
    KittyGraphicsDecoder, MAX_CONTROL_HEADER_BYTES, MAX_DECODED_RGBA_BYTES,
    MAX_ENCODED_PAYLOAD_BYTES, MAX_IMAGE_DIMENSION, PlacementSpec, QuietMode, TransferMedium,
    format_kitty_reply,
};
pub use placement::{ImagePlacementDescriptor, MAX_ACTIVE_PLACEMENTS, PlacementZBand};
pub use store::{
    ImageStore, InsertOutcome, MAX_SESSION_IMAGE_BYTES, MAX_SESSION_IMAGES, StoredImage,
};
