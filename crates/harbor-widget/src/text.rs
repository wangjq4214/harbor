//! Shared text types consumed by Widget text primitives.

use crate::layout::Point;
use crate::scene::primitive::TextRunId;
use hashbrown::{HashMap, HashSet};

pub use harbor_text::{AtlasGlyph, AtlasUv, FontBook, FontSpec, TextMetrics};

/// Function type for looking up an AtlasGlyph for a character.
pub type GlyphFn<'a> = dyn Fn(char) -> Option<AtlasGlyph> + 'a;

// ── GlyphLayout ────────────────────────────────────────────────────────────

/// Per-glyph layout data produced by the TextRunCache.
/// Does not include color — color is applied by the renderer.
#[derive(Clone, Debug)]
pub struct GlyphLayout {
    /// Offset from the text run origin (dp).
    pub origin: Point,
    /// Glyph width in logical pixels.
    pub width: f32,
    /// Glyph height in logical pixels.
    pub height: f32,
    /// Atlas UV rectangle.
    pub uv_left: f32,
    pub uv_top: f32,
    pub uv_right: f32,
    pub uv_bottom: f32,
}

// ── TextRunData ─────────────────────────────────────────────────────────────

/// Cached glyph layout data for a single scene text item.
#[derive(Clone, Debug)]
pub struct TextRunData {
    pub glyphs: Vec<GlyphLayout>,
    /// Total logical horizontal advance of the run, including metric-only glyphs.
    pub advance_width: f32,
}

#[derive(Clone)]
struct CachedTextRun {
    text: String,
    metrics: TextMetrics,
    raster_scale: f32,
    data: TextRunData,
}

// ── TextRunCache ────────────────────────────────────────────────────────────

/// Caches positioned glyph data by stable scene item ID.
///
/// The Runtime prepares this cache from its retained scene immediately before
/// encoding. A run is rebuilt only when its text or metrics change, and stale
/// scene IDs are removed as part of the same preparation pass.
pub struct TextRunCache {
    runs: HashMap<TextRunId, CachedTextRun>,
}

impl Default for TextRunCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRunCache {
    pub fn new() -> Self {
        TextRunCache {
            runs: HashMap::new(),
        }
    }

    /// Inserts or updates the run for a stable scene item ID.
    ///
    /// Returns `true` when glyph layout was rebuilt and `false` when the
    /// existing text and metrics already matched.
    pub fn upsert(
        &mut self,
        id: impl Into<TextRunId>,
        text: &str,
        metrics: &TextMetrics,
        glyph_fn: &GlyphFn<'_>,
    ) -> bool {
        self.upsert_at_scale(id, text, metrics, 1.0, glyph_fn)
    }

    /// Inserts or updates a run using glyph bitmaps rasterized at `raster_scale`.
    pub fn upsert_at_scale(
        &mut self,
        id: impl Into<TextRunId>,
        text: &str,
        metrics: &TextMetrics,
        raster_scale: f32,
        glyph_fn: &GlyphFn<'_>,
    ) -> bool {
        let id = id.into();
        let raster_scale = normalize_raster_scale(raster_scale);
        if self.runs.get(&id).is_some_and(|run| {
            run.text == text
                && text_metrics_equal(&run.metrics, metrics)
                && run.raster_scale.to_bits() == raster_scale.to_bits()
        }) {
            return false;
        }

        self.runs.insert(
            id,
            CachedTextRun {
                text: text.to_owned(),
                metrics: *metrics,
                raster_scale,
                data: Self::layout_run(text, metrics, raster_scale, glyph_fn),
            },
        );
        true
    }

    /// Removes every run whose stable scene item ID is no longer live.
    pub fn retain_live_ids<I>(&mut self, live_ids: impl IntoIterator<Item = I>)
    where
        I: Into<TextRunId>,
    {
        let live_ids: HashSet<TextRunId> = live_ids.into_iter().map(Into::into).collect();
        self.runs.retain(|id, _| live_ids.contains(id));
    }

    /// Removes one run by its stable scene item ID.
    pub fn remove(&mut self, id: impl Into<TextRunId>) -> Option<TextRunData> {
        self.runs.remove(&id.into()).map(|run| run.data)
    }

    /// Returns the cached glyph data for a stable scene item ID.
    pub fn get(&self, id: impl Into<TextRunId>) -> Option<&TextRunData> {
        self.runs.get(&id.into()).map(|run| &run.data)
    }

    /// Clears all cached runs.
    pub fn clear(&mut self) {
        self.runs.clear();
    }

    /// Returns the number of cached runs.
    pub fn len(&self) -> usize {
        self.runs.len()
    }

    /// Returns true if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    fn layout_run(
        text: &str,
        metrics: &TextMetrics,
        raster_scale: f32,
        glyph_fn: &GlyphFn<'_>,
    ) -> TextRunData {
        let mut glyphs = Vec::with_capacity(text.len());
        let mut pen_x = 0.0;

        for ch in text.chars() {
            match glyph_fn(ch) {
                Some(g) => {
                    if g.width > 0 && g.height > 0 {
                        let width = g.width as f32 / raster_scale;
                        let height = g.height as f32 / raster_scale;
                        glyphs.push(GlyphLayout {
                            origin: Point::new(
                                pen_x + g.bearing_x as f32 / raster_scale,
                                metrics.ascent - g.bearing_y as f32 / raster_scale - height,
                            ),
                            width,
                            height,
                            uv_left: g.uv.left,
                            uv_top: g.uv.top,
                            uv_right: g.uv.right,
                            uv_bottom: g.uv.bottom,
                        });
                    }
                    pen_x += g.advance_width / raster_scale;
                }
                None => pen_x += metrics.cell_width,
            }
        }

        TextRunData {
            glyphs,
            advance_width: pen_x,
        }
    }
}

pub(crate) fn normalize_raster_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

pub(crate) fn text_metrics_equal(left: &TextMetrics, right: &TextMetrics) -> bool {
    left.cell_width.to_bits() == right.cell_width.to_bits()
        && left.line_height.to_bits() == right.line_height.to_bits()
        && left.ascent.to_bits() == right.ascent.to_bits()
        && left.underline_position.to_bits() == right.underline_position.to_bits()
        && left.underline_thickness.to_bits() == right.underline_thickness.to_bits()
        && left.strikethrough_position.to_bits() == right.strikethrough_position.to_bits()
        && left.strikethrough_thickness.to_bits() == right.strikethrough_thickness.to_bits()
}

// ── Shared Glyph Advance & Line Wrapping Helpers ────────────────────────────

/// One visual row produced by width-constrained line wrapping.
///
/// Wrapped continuation rows keep `line_number == None` so a gutter stays
/// blank without incrementing the 1-based logical line counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedLineRow {
    pub line_number: Option<usize>,
    pub text: String,
}

/// Cached per-character horizontal glyph advances measured from the UI font.
#[derive(Clone, Debug)]
pub struct GlyphAdvanceTable {
    ascii: [Option<f32>; 128],
    non_ascii: std::collections::HashMap<char, f32>,
    fallback: f32,
    max_digit_width: f32,
}

impl GlyphAdvanceTable {
    /// Measures unique characters across `lines`, sanitizing non-finite or
    /// negative advances to `fallback`.
    pub fn measure(lines: &[String], fallback: f32, advance: &mut dyn FnMut(char) -> f32) -> Self {
        let fallback = if fallback.is_finite() && fallback > 0.0 {
            fallback
        } else {
            1.0
        };
        let sanitize = |value: f32| {
            if value.is_finite() && value >= 0.0 {
                value
            } else {
                fallback
            }
        };
        let mut ascii = [None; 128];
        let mut max_digit_width = 0.0f32;
        for digit in '0'..='9' {
            let width = sanitize(advance(digit));
            ascii[digit as usize] = Some(width);
            max_digit_width = max_digit_width.max(width);
        }
        if max_digit_width <= 0.0 {
            max_digit_width = fallback;
        }
        let mut non_ascii = std::collections::HashMap::new();
        for line in lines {
            for ch in line.chars() {
                if ch.is_ascii() {
                    let slot = &mut ascii[ch as usize];
                    if slot.is_none() {
                        *slot = Some(sanitize(advance(ch)));
                    }
                } else {
                    non_ascii.entry(ch).or_insert_with(|| sanitize(advance(ch)));
                }
            }
        }
        Self {
            ascii,
            non_ascii,
            fallback,
            max_digit_width,
        }
    }

    pub fn max_digit_width(&self) -> f32 {
        self.max_digit_width
    }

    pub fn width_of(&self, ch: char) -> f32 {
        if ch.is_ascii() {
            self.ascii[ch as usize].unwrap_or(self.fallback)
        } else {
            self.non_ascii.get(&ch).copied().unwrap_or(self.fallback)
        }
    }

    pub fn text_width(&self, text: &str) -> f32 {
        text.chars().map(|ch| self.width_of(ch)).sum()
    }
}

/// Soft-wraps logical `lines` into visual [`WrappedLineRow`] entries bounded by
/// `max_width` using measured character advances. Zero-width combining marks
/// remain attached to their base glyph, and oversized single glyphs do not
/// produce empty continuation rows.
pub fn wrap_lines_to_width(
    lines: &[String],
    max_width: f32,
    mut char_width: impl FnMut(char) -> f32,
) -> Vec<WrappedLineRow> {
    let max_width = if max_width.is_finite() {
        max_width.max(0.0)
    } else {
        f32::INFINITY
    };
    let mut rows = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let logical_line = index + 1;
        let mut is_first = true;
        let mut current_line = String::new();
        let mut current_width = 0.0f32;
        for ch in line.chars() {
            let measured = char_width(ch);
            let ch_width = if measured.is_finite() && measured > 0.0 {
                measured
            } else {
                0.0
            };
            if ch_width > 0.0 && current_width + ch_width > max_width && !current_line.is_empty() {
                rows.push(WrappedLineRow {
                    line_number: is_first.then_some(logical_line),
                    text: std::mem::take(&mut current_line),
                });
                is_first = false;
                current_width = 0.0;
            }
            current_line.push(ch);
            current_width += ch_width;
        }
        rows.push(WrappedLineRow {
            line_number: is_first.then_some(logical_line),
            text: current_line,
        });
    }
    rows
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn test_metrics() -> TextMetrics {
        TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 0.0,
            underline_thickness: 1.5,
            strikethrough_position: 0.0,
            strikethrough_thickness: 1.5,
        }
    }

    fn test_glyph_fn(_ch: char) -> Option<AtlasGlyph> {
        Some(AtlasGlyph {
            key: harbor_text::GlyphKey::new(
                harbor_text::FaceId::PRIMARY,
                harbor_text::GlyphId::new(0),
                harbor_text::FontSize::new(1.0).expect("valid test font size"),
                harbor_text::FontStyle::REGULAR,
            ),
            uv: AtlasUv {
                left: 0.0,
                top: 0.0,
                right: 0.5,
                bottom: 0.5,
            },
            width: 8,
            height: 16,
            bearing_x: 0,
            bearing_y: 0,
            advance_width: 10.0,
            atlas_x: 0,
            atlas_y: 0,
            has_ink: true,
        })
    }

    #[test]
    fn empty_string_returns_zero_glyphs() {
        let mut cache = TextRunCache::new();
        cache.upsert(1, "", &test_metrics(), &test_glyph_fn);
        let run = cache.get(1).unwrap();
        assert_eq!(run.advance_width, 0.0);
        assert!(run.glyphs.is_empty());
    }

    #[test]
    fn single_char_returns_one_glyph() {
        let mut cache = TextRunCache::new();
        cache.upsert(1, "A", &test_metrics(), &test_glyph_fn);
        let run = cache.get(1).unwrap();
        assert_eq!(run.glyphs.len(), 1);
    }

    #[test]
    fn multi_char_uses_each_resolved_glyph_advance() {
        let glyphs = |ch| {
            test_glyph_fn(ch).map(|mut glyph| {
                glyph.advance_width = match ch {
                    'A' => 4.0,
                    'B' => 9.0,
                    'C' => 6.0,
                    _ => unreachable!(),
                };
                glyph
            })
        };
        let mut cache = TextRunCache::new();
        cache.upsert(1, "ABC", &test_metrics(), &glyphs);
        let run = cache.get(1).unwrap();
        assert_eq!(run.glyphs.len(), 3);
        assert!((run.glyphs[1].origin.x - 4.0).abs() < 0.01);
        assert!((run.glyphs[2].origin.x - 13.0).abs() < 0.01);
        assert!((run.advance_width - 19.0).abs() < 0.01);
    }

    #[test]
    fn missing_glyph_uses_cell_width_fallback_advance() {
        let glyphs = |ch| (ch == 'B').then(|| test_glyph_fn(ch).unwrap());
        let mut cache = TextRunCache::new();
        cache.upsert(1, "AB", &test_metrics(), &glyphs);
        let run = cache.get(1).unwrap();
        assert_eq!(run.glyphs.len(), 1);
        assert!((run.glyphs[0].origin.x - 10.0).abs() < 0.01);
        assert!((run.advance_width - 20.0).abs() < 0.01);
    }

    #[test]
    fn separate_scene_ids_cache_separate_runs() {
        let mut cache = TextRunCache::new();
        cache.upsert(1, "A", &test_metrics(), &test_glyph_fn);
        cache.upsert(2, "B", &test_metrics(), &test_glyph_fn);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(1).is_some());
        assert!(cache.get(2).is_some());
    }

    #[test]
    fn upsert_only_rebuilds_changed_scene_runs() {
        let mut cache = TextRunCache::new();
        let metrics = test_metrics();

        assert!(cache.upsert(42, "A", &metrics, &test_glyph_fn));
        assert!(!cache.upsert(42, "A", &metrics, &test_glyph_fn));
        assert_eq!(cache.len(), 1);

        assert!(cache.upsert(42, "AB", &metrics, &test_glyph_fn));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(42).unwrap().glyphs.len(), 2);
    }

    #[test]
    fn retain_live_ids_releases_removed_scene_runs() {
        let mut cache = TextRunCache::new();
        let metrics = test_metrics();
        cache.upsert(1, "A", &metrics, &test_glyph_fn);
        cache.upsert(2, "B", &metrics, &test_glyph_fn);

        cache.retain_live_ids([2]);

        assert!(cache.get(1).is_none());
        assert!(cache.get(2).is_some());
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn get_stale_id_returns_none() {
        let cache = TextRunCache::new();
        assert!(cache.get(999).is_none());
    }

    #[test]
    fn clear_removes_all_runs() {
        let mut cache = TextRunCache::new();
        cache.upsert(1, "A", &test_metrics(), &test_glyph_fn);
        assert!(!cache.is_empty());
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn text_run_cache_new_is_empty() {
        let cache = TextRunCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn metric_only_glyph_advances_without_emitting_a_quad() {
        let metric_only = |_ch: char| -> Option<AtlasGlyph> {
            Some(AtlasGlyph {
                key: harbor_text::GlyphKey::new(
                    harbor_text::FaceId::PRIMARY,
                    harbor_text::GlyphId::new(0),
                    harbor_text::FontSize::new(1.0).expect("valid test font size"),
                    harbor_text::FontStyle::REGULAR,
                ),
                uv: AtlasUv {
                    left: 0.0,
                    top: 0.0,
                    right: 1.0,
                    bottom: 1.0,
                },
                width: 0,
                height: 0,
                advance_width: 5.0,
                bearing_x: 1,
                bearing_y: 2,
                atlas_x: 0,
                atlas_y: 0,
                has_ink: false,
            })
        };
        let mut cache = TextRunCache::new();
        cache.upsert(1, "  ", &test_metrics(), &metric_only);
        let run = cache.get(1).unwrap();
        assert!(run.glyphs.is_empty());
        assert!((run.advance_width - 10.0).abs() < f32::EPSILON);
    }

    #[test]
    fn physical_bitmap_geometry_is_normalized_to_logical_units() {
        let mut cache = TextRunCache::new();
        let metrics = test_metrics();
        assert!(cache.upsert_at_scale(1, "AB", &metrics, 1.0, &test_glyph_fn));
        let at_one = cache.get(1).expect("1x run").clone();

        let double_glyph = |ch| {
            test_glyph_fn(ch).map(|mut glyph| {
                glyph.width *= 2;
                glyph.height *= 2;
                glyph.bearing_x *= 2;
                glyph.bearing_y *= 2;
                glyph.advance_width *= 2.0;
                glyph
            })
        };
        assert!(cache.upsert_at_scale(1, "AB", &metrics, 2.0, &double_glyph));
        let at_two = cache.get(1).expect("2x run");

        assert_eq!(at_one.glyphs.len(), at_two.glyphs.len());
        assert!((at_one.advance_width - at_two.advance_width).abs() < f32::EPSILON);
        for (one, two) in at_one.glyphs.iter().zip(&at_two.glyphs) {
            assert!((one.origin.x - two.origin.x).abs() < f32::EPSILON);
            assert!((one.origin.y - two.origin.y).abs() < f32::EPSILON);
            assert!((one.width - two.width).abs() < f32::EPSILON);
            assert!((one.height - two.height).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn raster_scale_change_rebuilds_an_otherwise_identical_run() {
        let mut cache = TextRunCache::new();
        let metrics = test_metrics();

        assert!(cache.upsert_at_scale(7, "A", &metrics, 1.0, &test_glyph_fn));
        assert!(!cache.upsert_at_scale(7, "A", &metrics, 1.0, &test_glyph_fn));
        assert!(cache.upsert_at_scale(7, "A", &metrics, 1.5, &test_glyph_fn));
    }
}
