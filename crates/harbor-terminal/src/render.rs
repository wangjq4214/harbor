pub mod background;
mod box_drawing;
mod color_atlas;
pub mod cursor;
mod nerd_icons;
#[cfg(test)]
mod observations;
mod sequence;
pub use crate::cursor_blink;
pub mod decoration;
pub mod gpu;
pub use crate::layout;
pub mod highlight;
pub mod image;
pub mod pipeline;
pub mod scrollbar;
pub mod selection;
pub mod shared;
pub mod text;

pub use background::Background;
pub use cursor::Cursor;
pub use cursor_blink::CursorBlinkState;
pub use decoration::Decoration;
pub use gpu::{
    TerminalGpuAccess, UploadMode, UploadPlan, UploadPolicy, alpha_mode_supports_transparency,
};
pub use image::{ImageLayer, MAX_GPU_IMAGE_VRAM_BYTES};
pub use layout::{
    PreeditGlyph, PreeditLayout, RenderViewport, ime_anchor_position, layout_preedit,
};
pub use pipeline::TerminalRenderPipeline;
pub use scrollbar::{Scrollbar, ScrollbarHit, hit_test, offset_for_thumb};
pub use selection::Selection;
pub use shared::{PreparedFontSwap, SharedTerminalRenderResources};
pub use text::Text;
