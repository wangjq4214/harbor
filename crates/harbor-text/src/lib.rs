//! Shared CPU text core for Harbor — font discovery, glyph rasterization,
//! atlas data, metrics, and text-run caching.
//!
//! No wgpu, winit, or `harbor-widget` dependency.

pub mod atlas;
pub mod backend;
pub mod contracts;
pub mod font;
mod lifecycle;
pub mod metrics;
pub mod presentation;

pub use atlas::{AtlasGlyph, AtlasUv, GlyphAtlas, GlyphBitmapBounds, GlyphUpload, RasterizeResult};
pub use contracts::{
    FaceId, FontSize, FontStyle, GlyphId, GlyphKey, GlyphResolution, ResolutionKey,
};
pub use font::{
    DEFAULT_FONT_SIZE, DEFAULT_UI_FONT_SIZE, FontBook, FontSpec, load_system_fonts,
    load_system_ui_fonts, load_ui_fonts,
};
pub use metrics::{FontMetrics, TextMetrics};
pub use presentation::*;
