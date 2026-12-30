//! GPU-independent Kitty graphics protocol decoder and resource types.

pub(crate) mod decoder;
pub(crate) mod placement;
pub(crate) mod store;

#[cfg(test)]
mod decoder_tests;
#[cfg(test)]
mod store_tests;

pub(crate) use decoder::{
    CursorMovement, DeleteSelector, GraphicsAction, KittyGraphicsDecoder, PlacementSpec, QuietMode,
    format_kitty_reply,
};
pub use decoder::{
    DecodedImage, MAX_CONTROL_HEADER_BYTES, MAX_DECODED_RGBA_BYTES, MAX_ENCODED_PAYLOAD_BYTES,
    MAX_IMAGE_DIMENSION,
};
pub use placement::{ImagePlacementDescriptor, MAX_ACTIVE_PLACEMENTS, PlacementZBand};
pub(crate) use store::ImageStore;
pub use store::{MAX_SESSION_IMAGE_BYTES, MAX_SESSION_IMAGES};
