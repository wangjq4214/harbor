#[cfg(feature = "render-pipeline")]
pub(crate) mod background;
#[cfg(feature = "render-pipeline")]
mod box_drawing;
#[cfg(feature = "render-pipeline")]
mod color_atlas;
#[cfg(feature = "render-pipeline")]
mod color_math;
#[cfg(feature = "render-pipeline")]
pub(crate) mod cursor;
#[cfg(feature = "render-pipeline")]
pub(crate) mod decoration;
#[cfg(feature = "render-pipeline")]
mod glyph_atlas;
#[cfg(feature = "render-pipeline")]
pub(crate) mod gpu;
#[cfg(feature = "render-pipeline")]
pub(crate) mod highlight;
#[cfg(feature = "render-pipeline")]
pub(crate) mod image;
#[cfg(feature = "render-pipeline")]
mod nerd_icons;
#[cfg(all(test, feature = "render-pipeline"))]
mod observations;
#[cfg(feature = "render-pipeline")]
pub(crate) mod pipeline;
#[cfg(feature = "render-pipeline")]
pub(crate) mod scrollbar;
#[cfg(feature = "render-pipeline")]
pub(crate) mod selection;
#[cfg(feature = "render-pipeline")]
mod sequence;
#[cfg(feature = "render-pipeline")]
pub(crate) mod shared;
#[cfg(feature = "render-pipeline")]
pub(crate) mod sticky_header;
#[cfg(feature = "render-pipeline")]
pub(crate) mod text;

// Always-available GPU-independent geometry, blink, and text-metric types.
pub use crate::cursor_blink::CursorBlinkState;
pub use crate::layout::{
    PreeditGlyph, PreeditLayout, PreeditSpan, RenderViewport, ime_anchor_position, layout_preedit,
};
pub use crate::types::RenderTarget;
pub use harbor_text::{FontBook, FontSpec, TextMetrics};

/// Loads terminal fonts using validated `harbor-config` `[font]` settings.
pub fn load_system_fonts(settings: &harbor_config::FontSettings) -> anyhow::Result<FontBook> {
    harbor_text::load_system_fonts(&FontSpec {
        family: settings.family.clone(),
        size: settings.size,
        fallback: settings.fallback.clone(),
    })
}

#[cfg(feature = "render-pipeline")]
pub use gpu::{TerminalGpuAccess, alpha_mode_supports_transparency};
#[cfg(feature = "render-pipeline")]
pub use pipeline::TerminalRenderPipeline;
#[cfg(feature = "render-pipeline")]
pub use selection::VisibleSelection;
#[cfg(feature = "render-pipeline")]
pub use shared::{PreparedFontSwap, SharedTerminalRenderResources};

/// Standalone concrete render layer types for custom compositors.
#[cfg(feature = "render-pipeline")]
pub mod layers {
    pub use super::background::Background;
    pub use super::cursor::Cursor;
    pub use super::decoration::Decoration;
    pub use super::gpu::{UploadMode, UploadPlan, UploadPolicy};
    pub use super::image::{ImageLayer, MAX_GPU_IMAGE_VRAM_BYTES};
    pub use super::scrollbar::Scrollbar;
    pub use super::selection::Selection;
    pub use super::text::Text;
}
