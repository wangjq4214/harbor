//! System font loading and the backend-neutral [`FontBook`] façade.
//!
//! On Windows, primary selection uses an optional configured DirectWrite family
//! and otherwise falls back to a system monospace face. Missing glyphs resolve
//! through DirectWrite system fallback.

use std::rc::Rc;

use anyhow::{Context as _, Result};
use harbor_config::{FontSettings, UiFontSettings};

use crate::atlas::GlyphBitmapBounds;
use crate::backend::dwrite::DwriteState;
use crate::contracts::{FontStyle, GlyphKey, GlyphResolution};
use crate::lifecycle::{
    FontLifecycleEvent, FontLifecycleSink, FontSource, TracingFontLifecycleSink,
};
use crate::metrics::FontMetrics;
/// System terminal font set with a DirectWrite primary face and glyph fallbacks.
pub struct FontBook {
    native: Box<DwriteState>,
    settings: FontSettings,
}

impl FontBook {
    /// Wrap a DirectWrite primary-face session.
    pub(crate) fn from_native(state: DwriteState, settings: FontSettings) -> Self {
        Self {
            native: Box::new(state),
            settings,
        }
    }

    /// Rasterize a character to a bitmap with backend-neutral bounds.
    pub fn rasterize(&self, ch: char, px: f32) -> (GlyphBitmapBounds, Vec<u8>) {
        match self.resolve(ch, px, FontStyle::REGULAR) {
            GlyphResolution::Available(key) => self.rasterize_from_key(key),
            GlyphResolution::Unavailable => (
                GlyphBitmapBounds {
                    width: 0,
                    height: 0,
                    bearing_x: 0,
                    bearing_y: 0,
                    advance_width: 0.0,
                },
                Vec::new(),
            ),
        }
    }

    pub fn rasterize_from_key(&self, key: GlyphKey) -> (GlyphBitmapBounds, Vec<u8>) {
        self.native.rasterize(key)
    }

    pub(crate) fn rasterize_cjk(&self, keys: &[GlyphKey]) -> Vec<(GlyphBitmapBounds, Vec<u8>)> {
        self.native.rasterize_cjk(keys)
    }

    pub fn resolve<S: Into<FontStyle>>(&self, ch: char, size: f32, style: S) -> GlyphResolution {
        self.native.resolve(ch, size, style.into())
    }

    /// Present a complete retained emoji unit. Ordinary scalar consumers are unchanged.
    pub fn present_sequence(
        &self,
        request: &crate::SequenceRequest,
    ) -> std::sync::Arc<crate::SequencePresentation> {
        self.native.present_sequence(request)
    }

    pub fn presentation_generation(&self) -> crate::PresentationGeneration {
        self.native.presentation_generation()
    }

    /// Drop session-local sequence resolutions/failures and tiles after a resource
    /// change. Old results remain readable, but consumers must compare generation.
    pub fn invalidate_presentations(&self) {
        self.native.invalidate_presentations();
    }

    pub fn sequence_cache_stats(&self) -> crate::SequenceCacheStats {
        self.native.sequence_cache_stats()
    }

    /// Lazily opens native offscreen resources, also shared by terminal CJK batches.
    pub fn sequence_capabilities(&self) -> crate::SequenceCapabilities {
        self.native.sequence_capabilities()
    }

    /// Drops the idle D3D11 WARP offscreen renderer while keeping `shapes`/`rasters` caches warm.
    pub fn trim_idle_resources(
        &self,
        now: std::time::Instant,
        max_idle: std::time::Duration,
    ) -> bool {
        self.native.trim_idle_offscreen(now, max_idle)
    }

    /// Returns when an active offscreen renderer becomes eligible for idle release.
    pub fn idle_resource_deadline(
        &self,
        max_idle: std::time::Duration,
    ) -> Option<std::time::Instant> {
        self.native.offscreen_idle_deadline(max_idle)
    }

    pub fn font_metrics(&self) -> FontMetrics {
        self.native.font_metrics(self.size())
    }

    /// Warning from primary selection, independent of later missing-glyph fallback.
    pub fn selection_warning(&self) -> Option<&str> {
        self.native.primary_warning()
    }

    /// All warnings collected while resolving primary and configured fallback families.
    pub fn selection_warnings(&self) -> &[String] {
        self.native.selection_warnings()
    }

    /// Original startup family/size policy, for atomic host resource replacement.
    pub fn settings(&self) -> &FontSettings {
        &self.settings
    }

    pub const fn size(&self) -> f32 {
        self.settings.size
    }
}

/// Loads terminal fonts for Harbor startup using validated settings.
pub fn load_system_fonts(settings: &FontSettings) -> Result<FontBook> {
    load_system_fonts_with_sink(settings, Rc::new(TracingFontLifecycleSink))
}

/// Loads configured UI / chrome fonts using validated `[font.ui]` settings.
///
/// When `settings.family` is `None`, delegates primary selection to the OS
/// default UI font family (e.g. Segoe UI on Windows).
pub fn load_ui_fonts(settings: &UiFontSettings) -> Result<FontBook> {
    load_ui_fonts_with_sink(settings, Rc::new(TracingFontLifecycleSink))
}

/// Loads the system default UI fonts for widget and chrome rendering.
///
/// Uses the operating system's default UI font family (e.g. Segoe UI on Windows)
/// and default UI font size, completely independent of terminal font settings.
pub fn load_system_ui_fonts() -> Result<FontBook> {
    load_ui_fonts(&UiFontSettings::default())
}

fn load_ui_fonts_with_sink(
    settings: &UiFontSettings,
    lifecycle: Rc<dyn FontLifecycleSink>,
) -> Result<FontBook> {
    let started = std::time::Instant::now();
    let state = DwriteState::open_ui_primary_with_sink(
        settings.family.as_deref(),
        &settings.fallback,
        settings.size,
        Rc::clone(&lifecycle),
    )
    .context("load DirectWrite UI primary face")?;
    let source = if settings.family.is_some() {
        FontSource::Configured
    } else {
        FontSource::System
    };
    let fonts = FontBook::from_native(
        state,
        FontSettings {
            family: settings.family.clone(),
            size: settings.size,
            fallback: settings.fallback.clone(),
            ui: settings.clone(),
        },
    );
    emit_font_init(lifecycle.as_ref(), source, started);
    Ok(fonts)
}

fn load_system_fonts_with_sink(
    settings: &FontSettings,
    lifecycle: Rc<dyn FontLifecycleSink>,
) -> Result<FontBook> {
    let started = std::time::Instant::now();
    let state = DwriteState::open_primary_with_sink(
        settings.family.as_deref(),
        &settings.fallback,
        settings.size,
        Rc::clone(&lifecycle),
    )
    .context("load DirectWrite primary face")?;
    let source = if settings.family.is_some() {
        FontSource::Configured
    } else {
        FontSource::System
    };
    let fonts = FontBook::from_native(state, settings.clone());
    emit_font_init(lifecycle.as_ref(), source, started);
    Ok(fonts)
}

fn emit_font_init(
    lifecycle: &dyn FontLifecycleSink,
    source: FontSource,
    started: std::time::Instant,
) {
    lifecycle.emit(FontLifecycleEvent::FontInit {
        source,
        elapsed_ms: started.elapsed().as_millis() as u64,
    });
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::{
        FontLifecycleEvent, FontLifecycleSink, FontSource, RecordingFontLifecycleSink,
    };

    fn expect_key(resolution: GlyphResolution) -> GlyphKey {
        match resolution {
            GlyphResolution::Available(key) => key,
            GlyphResolution::Unavailable => panic!("expected Available"),
        }
    }

    fn load_test_fonts() -> Result<FontBook> {
        let sink: Rc<dyn FontLifecycleSink> = Rc::new(RecordingFontLifecycleSink::default());
        load_system_fonts_with_sink(&FontSettings::default(), sink)
    }

    fn test_font_book() -> FontBook {
        load_test_fonts().expect("load test font")
    }

    #[test]
    fn should_emit_font_init_system_for_default_settings() {
        let sink = Rc::new(RecordingFontLifecycleSink::default());
        let lifecycle: Rc<dyn FontLifecycleSink> = sink.clone();
        let fonts = load_system_fonts_with_sink(&FontSettings::default(), lifecycle)
            .expect("default load path");

        assert!(matches!(
            sink.events().as_slice(),
            [FontLifecycleEvent::FontInit {
                source: FontSource::System,
                elapsed_ms: _
            }]
        ));
        assert!(fonts.font_metrics().cell_width > 0.0);
    }

    #[test]
    fn should_load_system_ui_fonts_with_standard_size() {
        let fonts = load_system_ui_fonts().expect("load system ui font");
        assert_eq!(fonts.size(), harbor_config::DEFAULT_UI_FONT_SIZE);
        assert_eq!(fonts.settings().family, None);
        assert_eq!(fonts.settings().size, fonts.size());
        let metrics = fonts.font_metrics();
        assert!(metrics.cell_width > 0.0);
        assert!(metrics.line_height > 0.0);
        assert!(metrics.ascent > 0.0);
    }

    #[test]
    fn system_ui_fonts_are_isolated_from_terminal_font_settings() {
        let terminal_settings = FontSettings {
            family: Some("Consolas".to_string()),
            size: 32.0,
            ..FontSettings::default()
        };
        let terminal_fonts = load_system_fonts(&terminal_settings).expect("terminal font");
        let ui_fonts = load_system_ui_fonts().expect("ui font");

        assert_eq!(terminal_fonts.size(), 32.0);
        assert_eq!(ui_fonts.size(), harbor_config::DEFAULT_UI_FONT_SIZE);
        assert_ne!(
            terminal_fonts.font_metrics().line_height,
            ui_fonts.font_metrics().line_height
        );
    }

    #[test]
    fn should_apply_configured_size_to_metrics_and_glyph_keys() {
        let small = load_system_fonts(&FontSettings {
            family: None,
            size: 12.0,
            ..FontSettings::default()
        })
        .expect("small font");
        let large = load_system_fonts(&FontSettings {
            family: None,
            size: 24.0,
            ..FontSettings::default()
        })
        .expect("large font");

        assert!(large.font_metrics().line_height > small.font_metrics().line_height);
        let key = expect_key(small.resolve('A', small.size(), 0));
        assert_eq!(key.size.bits(), 12.0f32.to_bits());
    }

    #[test]
    fn unknown_configured_family_falls_back_to_usable_system_primary() {
        let fonts = load_system_fonts(&FontSettings {
            family: Some("Harbor Definitely Missing Font".to_owned()),
            size: 18.0,
            ..FontSettings::default()
        })
        .expect("family fallback");
        assert!(fonts.font_metrics().cell_width > 0.0);
        assert_eq!(fonts.size(), 18.0);
        assert_eq!(
            fonts.settings().family.as_deref(),
            Some("Harbor Definitely Missing Font")
        );
        assert_eq!(fonts.settings().size, fonts.size());
        assert!(!fonts.selection_warnings().is_empty());
    }

    #[test]
    fn configured_fallback_chain_precedes_system_fallback_and_deduplicates() {
        // Consolas lacks CJK glyphs ('中'); Microsoft YaHei provides them.
        // Putting an invalid family first verifies warning + fallthrough.
        // Repeating Microsoft YaHei and Consolas verifies no duplicate faces.
        let settings = FontSettings {
            family: Some("Consolas".to_owned()),
            size: 18.0,
            fallback: vec![
                "__HarborMissingFallback__".to_owned(),
                "Consolas".to_owned(),
                "Microsoft YaHei".to_owned(),
                "Microsoft YaHei".to_owned(),
            ],
            ..FontSettings::default()
        };
        let fonts = load_system_fonts(&settings).expect("load with fallback chain");
        assert_eq!(fonts.selection_warnings().len(), 1);
        assert!(
            fonts.selection_warnings()[0].contains("__HarborMissingFallback__"),
            "unexpected warning: {:?}",
            fonts.selection_warnings()
        );
        let cjk = expect_key(fonts.resolve('中', 18.0, 0));
        assert_ne!(cjk.face_id, crate::FaceId::PRIMARY);
        // Resolved via configured fallback, never invoking DirectWrite MapCharacters.
        assert_eq!(fonts.native.map_call_count(), 0);
        // Primary + 1 deduplicated fallback = 2 faces total.
        assert_eq!(fonts.native.face_count(), 2);
    }

    #[test]
    fn ui_font_book_keeps_system_primary_with_fallback_and_stays_isolated() {
        let ui_settings = UiFontSettings {
            family: None,
            size: 16.0,
            fallback: vec![
                "__HarborMissingUiFallback__".to_owned(),
                "Microsoft YaHei".to_owned(),
            ],
        };
        let ui_fonts = load_ui_fonts(&ui_settings).expect("load ui fonts");
        assert_eq!(ui_fonts.size(), 16.0);
        assert_eq!(ui_fonts.settings().family, None);
        assert_eq!(ui_fonts.selection_warnings().len(), 1);
        assert!(ui_fonts.selection_warnings()[0].contains("__HarborMissingUiFallback__"));
        let ascii = expect_key(ui_fonts.resolve('A', 16.0, 0));
        assert_eq!(ascii.face_id, crate::FaceId::PRIMARY);
        let cjk = expect_key(ui_fonts.resolve('中', 16.0, 0));
        assert_ne!(cjk.face_id, crate::FaceId::PRIMARY);
        assert_eq!(ui_fonts.native.map_call_count(), 0);

        let term_fonts = load_system_fonts(&FontSettings {
            family: Some("Consolas".to_owned()),
            size: 24.0,
            ..FontSettings::default()
        })
        .expect("load terminal fonts");
        assert!(term_fonts.selection_warnings().is_empty());
        assert_ne!(
            term_fonts.font_metrics().line_height,
            ui_fonts.font_metrics().line_height
        );
    }
    #[test]
    fn should_return_positive_advance_when_rasterizing_space_on_default_path() {
        // Arrange
        let fonts = test_font_book();

        // Act
        let (bounds, bitmap) = fonts.rasterize(' ', harbor_config::FONT_SIZE);

        // Assert
        assert_eq!(bounds.width, 0);
        assert_eq!(bounds.height, 0);
        assert!(bitmap.is_empty());
        assert!(
            bounds.advance_width > 0.0,
            "space advance_width={}",
            bounds.advance_width
        );
    }

    #[test]
    fn should_return_bitmap_when_rasterizing_latin() {
        let fonts = test_font_book();
        let (bounds, bitmap) = fonts.rasterize('A', harbor_config::FONT_SIZE);
        assert!(bounds.width > 0, "glyph width should be > 0");
        assert!(bounds.height > 0, "glyph height should be > 0");
        assert!(!bitmap.is_empty(), "bitmap should not be empty");
    }

    #[test]
    fn should_return_zero_dimensions_when_rasterizing_space() {
        let fonts = test_font_book();
        let (bounds, _bitmap) = fonts.rasterize(' ', harbor_config::FONT_SIZE);
        assert_eq!(bounds.width, 0);
        assert_eq!(bounds.height, 0);
    }

    #[test]
    fn should_return_positive_metrics_when_default_font_loads() {
        let fonts = test_font_book();
        let fm = fonts.font_metrics();
        assert!(fm.cell_width > 0.0, "cell_width should be positive");
        assert!(fm.line_height > 0.0, "line_height should be positive");
        assert!(fm.ascent > 0.0, "ascent should be positive");
    }

    #[test]
    fn should_return_stable_key_when_resolving_same_char() {
        let fonts = test_font_book();
        let k1 = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        let k2 = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        assert_eq!(
            k1, k2,
            "resolve should return the same key for the same char"
        );
    }

    #[test]
    fn should_pass_size_and_style_through_resolve() {
        // Arrange
        let fonts = test_font_book();
        let size = harbor_config::FONT_SIZE + 2.0;
        let style = 1u8;

        // Act
        let key = expect_key(fonts.resolve('A', size, style));

        // Assert
        assert_eq!(key.size.bits(), size.to_bits());
        assert_eq!(key.style.get(), style);
    }

    #[test]
    fn should_return_empty_ink_when_rasterizing_unavailable() {
        // Arrange
        let fonts = test_font_book();
        let ch = '\u{E000}';

        // Act
        let resolution = fonts.resolve(ch, harbor_config::FONT_SIZE, 0);
        let (bounds, bitmap) = fonts.rasterize(ch, harbor_config::FONT_SIZE);

        // Assert
        if matches!(resolution, GlyphResolution::Unavailable) {
            assert_eq!(bounds.width, 0);
            assert_eq!(bounds.height, 0);
            assert!(bitmap.is_empty());
            assert_eq!(bounds.advance_width, 0.0);
        }
    }

    #[test]
    fn should_rasterize_cjk_via_fallback_or_primary() {
        let fonts = test_font_book();
        let resolution = fonts.resolve('中', harbor_config::FONT_SIZE, 0);
        let (_bounds, _bitmap) = fonts.rasterize('中', harbor_config::FONT_SIZE);
        if let GlyphResolution::Available(key) = resolution {
            let (_bounds2, _bitmap2) = fonts.rasterize_from_key(key);
        }
    }

    #[test]
    fn should_not_panic_when_resolving_and_rasterizing_missing_glyph() {
        // Arrange
        let fonts = test_font_book();
        let ch = '\u{E000}';

        // Act
        let resolution = fonts.resolve(ch, harbor_config::FONT_SIZE, 0);
        let (_bounds, _bitmap) = fonts.rasterize(ch, harbor_config::FONT_SIZE);
        if let GlyphResolution::Available(key) = resolution {
            let (_bounds2, _bitmap2) = fonts.rasterize_from_key(key);
            let _ = key.face_id;
        }
    }

    // ── resolve tests ────────────────────────────────────────────────

    #[test]
    fn should_return_different_keys_for_different_chars() {
        let fonts = test_font_book();
        let key_a = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        let key_b = expect_key(fonts.resolve('B', harbor_config::FONT_SIZE, 0));
        assert_ne!(
            key_a, key_b,
            "different chars should produce different keys"
        );
    }

    #[test]
    fn should_return_key_with_valid_glyph_index() {
        let fonts = test_font_book();
        let key = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        let _ = key.glyph_id.get();
        let _ = key.face_id;
    }

    #[test]
    fn should_resolve_cjk_char() {
        let fonts = test_font_book();
        match fonts.resolve('中', harbor_config::FONT_SIZE, 0) {
            GlyphResolution::Available(key) => assert_eq!(key.style.get(), 0),
            GlyphResolution::Unavailable => {}
        }
    }

    // ── rasterize_from_key tests ─────────────────────────────────────

    #[test]
    fn should_rasterize_from_key_producing_valid_bitmap() {
        let fonts = test_font_book();
        let key = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        let (bounds, bitmap) = fonts.rasterize_from_key(key);
        assert!(bounds.width > 0, "rasterize_from_key width should be > 0");
        assert!(bounds.height > 0, "rasterize_from_key height should be > 0");
        assert!(!bitmap.is_empty(), "bitmap should not be empty");
    }

    #[test]
    fn should_rasterize_from_key_match_rasterize_directly() {
        let fonts = test_font_book();
        let key = expect_key(fonts.resolve('A', harbor_config::FONT_SIZE, 0));
        let (bounds_key, bitmap_key) = fonts.rasterize_from_key(key);
        let (bounds_direct, bitmap_direct) = fonts.rasterize('A', harbor_config::FONT_SIZE);
        assert_eq!(
            bounds_key.width, bounds_direct.width,
            "width from key and direct should match"
        );
        assert_eq!(
            bounds_key.height, bounds_direct.height,
            "height from key and direct should match"
        );
        assert_eq!(
            bounds_key.bearing_x, bounds_direct.bearing_x,
            "bearing_x from key and direct should match"
        );
        assert_eq!(
            bounds_key.bearing_y, bounds_direct.bearing_y,
            "bearing_y from key and direct should match"
        );
        assert_eq!(
            bitmap_key.len(),
            bitmap_direct.len(),
            "bitmap lengths should match"
        );
    }

    #[test]
    fn should_rasterize_from_key_with_cjk_char_without_panic() {
        let fonts = test_font_book();
        if let GlyphResolution::Available(key) = fonts.resolve('中', harbor_config::FONT_SIZE, 0) {
            let (_bounds, _bitmap) = fonts.rasterize_from_key(key);
        }
    }
}
