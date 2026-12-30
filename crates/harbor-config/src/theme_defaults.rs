//! Visual defaults, timing constants, and shared domain bounds.

/// Default terminal font size in logical dp (scaled by window DPI `scale_factor`).
pub const FONT_SIZE: f32 = 16.0;
pub const FONT_SIZE_MIN: f32 = 6.0;
pub const FONT_SIZE_MAX: f32 = 144.0;
pub const SPLIT_RATIO_MIN: f32 = 0.05;
pub const SPLIT_RATIO_MAX: f32 = 0.95;
pub const DEFAULT_UI_FONT_SIZE: f32 = 14.0;
pub const UI_FONT_SIZE_MIN: f32 = 8.0;
pub const UI_FONT_SIZE_MAX: f32 = 32.0;
pub const TEXT_PADDING: f32 = 16.0;
/// Built-in terminal background (Catppuccin Mocha Base), not the window backdrop tint.
pub const BACKGROUND: [f32; 4] = [30.0 / 255.0, 30.0 / 255.0, 46.0 / 255.0, 0.85];
/// Built-in terminal selection highlight (Catppuccin Mocha Blue, ~22% alpha).
pub const SELECTION_COLOR: [f32; 4] = [137.0 / 255.0, 180.0 / 255.0, 250.0 / 255.0, 56.0 / 255.0];
pub const BLINK_INTERVAL_MS: u64 = 530;
pub const SCROLLBAR_WIDTH: f32 = 6.0;
pub const SCROLLBAR_MARGIN: f32 = 2.0;
pub const SCROLLBAR_COLOR: [f32; 4] = [0.8, 0.8, 0.8, 0.4];
pub const SCROLLBAR_HIDE_DELAY_MS: u64 = 1500;
pub const SCROLLBAR_MIN_THUMB_HEIGHT: f32 = 20.0;
pub const SCROLLBAR_BORDER_RADIUS: f32 = 3.0;

/// Unified compositor-level backdrop tint applied to the whole main window.
pub struct WindowBackdropStyle {
    pub tint_rgb: [f32; 3],
    pub tint_opacity: f32,
    pub luminosity_opacity: f32,
    pub fallback: [f32; 3],
}

impl Default for WindowBackdropStyle {
    fn default() -> Self {
        Self {
            tint_rgb: [1.0, 1.0, 1.0],
            tint_opacity: 0.06,
            luminosity_opacity: 1.0,
            fallback: [0.1176, 0.1176, 0.1176],
        }
    }
}
