//! Platform-gated font backend types and DirectWrite session.
//!
//! Backend-neutral resolution contracts live in [`crate::contracts`]. This
//! module only owns platform selection and the Windows DirectWrite backend.

pub use crate::contracts::{GlyphKey, GlyphResolution, ResolutionKey};

#[cfg(not(windows))]
compile_error!("harbor-text currently requires Windows");

#[cfg(windows)]
pub(crate) mod dwrite;
