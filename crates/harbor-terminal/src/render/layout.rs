use crate::model::TerminalSize;

use crate::types::{Preedit, RenderTarget};
use harbor_text::TextMetrics;
use unicode_width::UnicodeWidthChar;

/// Centralizes grid geometry, layout margins, and cell-to-pixel coordinate projection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderViewport {
    pub cell_width: f32,
    pub line_height: f32,
    pub padding: f32,
    /// Display DPI scale factor used to scale padding and scrollbar metrics.
    pub scale_factor: f32,
    /// Physical origin of the allocation within the full surface (pixels).
    pub allocation_origin: (f32, f32),
    /// Physical size of the render allocation (pixels).
    pub allocation_size: (u32, u32),
    /// Full surface dimensions used for NDC normalization.
    pub surface_size: (u32, u32),
    /// Optional rounded clip `(rect_px [x0,y0,x1,y1], radii_px [tl,tr,br,bl])`.
    pub rounded_clip: Option<([f32; 4], [f32; 4])>,
    /// When `true`, `rounded_clip` uses binary hard-edge coverage instead of anti-aliasing.
    pub rounded_clip_hard_edge: bool,
}

impl RenderViewport {
    pub fn new(cell_width: f32, line_height: f32) -> Self {
        Self::with_surface(cell_width, line_height, (0, 0), (0, 0))
    }

    pub fn with_surface(
        cell_width: f32,
        line_height: f32,
        allocation_size: (u32, u32),
        surface_size: (u32, u32),
    ) -> Self {
        Self {
            cell_width,
            line_height,
            padding: harbor_config::TEXT_PADDING,
            scale_factor: 1.0,
            allocation_origin: (0.0, 0.0),
            allocation_size,
            surface_size,
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        }
    }

    pub fn with_padding(cell_width: f32, line_height: f32, padding: f32) -> Self {
        Self {
            cell_width,
            line_height,
            padding,
            scale_factor: 1.0,
            allocation_origin: (0.0, 0.0),
            allocation_size: (0, 0),
            surface_size: (0, 0),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        }
    }

    /// Builds a viewport from a terminal-owned render target and text metrics.
    pub fn from_target(target: RenderTarget, metrics: &TextMetrics) -> Self {
        let scale = if target.scale_factor.is_finite() && target.scale_factor > 0.0 {
            target.scale_factor
        } else {
            1.0
        };
        Self {
            cell_width: metrics.cell_width,
            line_height: metrics.line_height,
            padding: harbor_config::TEXT_PADDING * scale,
            scale_factor: scale,
            allocation_origin: target.allocation_origin,
            allocation_size: target.allocation_size,
            surface_size: target.surface_size,
            rounded_clip: target.rounded_clip,
            rounded_clip_hard_edge: target.rounded_clip_hard_edge,
        }
    }

    /// Returns a positive finite scale factor, defaulting invalid values to `1.0`.
    pub fn effective_scale_factor(&self) -> f32 {
        if self.scale_factor.is_finite() && self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        }
    }

    pub fn surface_dimensions(&self) -> (f32, f32) {
        (self.surface_size.0 as f32, self.surface_size.1 as f32)
    }
    /// Whether the public record has usable numeric cell projection inputs.
    #[cfg(feature = "render-pipeline")]
    pub(super) fn has_valid_geometry(&self) -> bool {
        self.cell_width.is_finite()
            && self.cell_width > 0.0
            && self.line_height.is_finite()
            && self.line_height > 0.0
            && self.padding.is_finite()
            && self.allocation_origin.0.is_finite()
            && self.allocation_origin.1.is_finite()
    }

    #[cfg(feature = "render-pipeline")]
    pub(super) fn is_drawable(&self) -> bool {
        self.has_valid_geometry()
            && self.allocation_size.0 > 0
            && self.allocation_size.1 > 0
            && self.surface_size.0 > 0
            && self.surface_size.1 > 0
    }

    /// Maps grid (row, col) to top-left pixel position (x, y).
    pub fn cell_pos(&self, row: usize, col: usize) -> (f32, f32) {
        (
            self.allocation_origin.0 + self.padding + col as f32 * self.cell_width,
            self.allocation_origin.1 + self.padding + row as f32 * self.line_height,
        )
    }

    /// Returns bounding box (x_min, y_min, x_max, y_max) for a cell.
    pub fn cell_bounds(&self, row: usize, col: usize) -> (f32, f32, f32, f32) {
        let (x, y) = self.cell_pos(row, col);
        (x, y, x + self.cell_width, y + self.line_height)
    }

    /// Maps a physical pixel position to content-local coordinates relative to
    /// the allocation origin and padding.
    pub fn content_local_pixel(&self, physical_position: (f32, f32)) -> (f32, f32) {
        (
            physical_position.0 - self.allocation_origin.0 - self.padding,
            physical_position.1 - self.allocation_origin.1 - self.padding,
        )
    }

    /// Maps a physical pixel position to a clamped `(row, col)` cell within `rows × cols`.
    pub fn pixel_to_cell_clamped(
        &self,
        physical_position: (f32, f32),
        rows: usize,
        cols: usize,
    ) -> (usize, usize) {
        let (x, y) = self.content_local_pixel(physical_position);
        let row = ((y.max(0.0) / self.line_height).floor() as usize).min(rows.saturating_sub(1));
        let col = ((x.max(0.0) / self.cell_width).floor() as usize).min(cols.saturating_sub(1));
        (row, col)
    }

    /// Non-clamping inverse projection: returns `None` when the physical pixel
    /// lies outside the drawable grid area or geometry is invalid.
    pub fn pixel_to_cell_checked(
        &self,
        physical_position: (f32, f32),
        rows: usize,
        cols: usize,
    ) -> Option<(usize, usize)> {
        if rows == 0
            || cols == 0
            || !self.cell_width.is_finite()
            || self.cell_width <= 0.0
            || !self.line_height.is_finite()
            || self.line_height <= 0.0
        {
            return None;
        }
        let (x, y) = self.content_local_pixel(physical_position);
        let grid_w = cols as f32 * self.cell_width;
        let grid_h = rows as f32 * self.line_height;
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x >= grid_w || y >= grid_h {
            return None;
        }
        let col = (x / self.cell_width).floor() as usize;
        let row = (y / self.line_height).floor() as usize;
        (row < rows && col < cols).then_some((row, col))
    }

    /// Calculates the supported grid dimensions for the current allocation.
    /// Columns have a two-cell minimum to match terminal/PTY resize normalization.
    pub fn compute_grid_size(&self) -> TerminalSize {
        let (alloc_w, alloc_h) = self.allocation_size;
        let available_width = (alloc_w as f32 - 2.0 * self.padding).max(0.0);
        let available_height = (alloc_h as f32 - 2.0 * self.padding).max(0.0);
        TerminalSize {
            rows: ((available_height / self.line_height).floor() as usize).max(1),
            cols: ((available_width / self.cell_width).floor() as usize).max(2),
        }
    }
}
/// One visible glyph position in the transient preedit overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreeditGlyph {
    pub ch: char,
    pub row: usize,
    pub col: usize,
}

/// One contiguous horizontal span of terminal cells covered by preedit text on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreeditSpan {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
}

#[cfg(any(test, feature = "render-pipeline"))]
pub(crate) fn preedit_spans_cover_cell(
    spans: &[PreeditSpan],
    row: usize,
    col: usize,
    width: u8,
) -> bool {
    let end = col.saturating_add(usize::from(width.max(1)));
    spans
        .iter()
        .any(|span| span.row == row && span.start_col < end && col < span.end_col)
}

#[cfg(any(test, feature = "render-pipeline"))]
pub(crate) fn push_preedit_delta_dirty_ranges(
    old: &[PreeditSpan],
    new: &[PreeditSpan],
    rows: usize,
    cols: usize,
    out: &mut Vec<crate::model::DirtyRange>,
) {
    if old == new {
        return;
    }
    for span in old.iter().chain(new.iter()) {
        if span.row >= rows {
            continue;
        }
        // Include one cell to the left so a wide glyph whose continuation cell
        // enters or leaves the preedit span is refreshed cleanly.
        let start_col = span.start_col.saturating_sub(1).min(cols);
        let end_col = span.end_col.min(cols);
        if start_col >= end_col {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|r| r.row == span.row) {
            existing.start_col = existing.start_col.min(start_col);
            existing.end_col = existing.end_col.max(end_col);
        } else {
            out.push(crate::model::DirtyRange {
                row: span.row,
                start_col,
                end_col,
            });
        }
    }
}

/// Visible preedit glyphs, covered cell spans, and the clamped candidate-window caret cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreeditLayout {
    pub glyphs: Vec<PreeditGlyph>,
    pub spans: Vec<PreeditSpan>,
    pub caret: (usize, usize),
}

/// Lays out transient IME text from the live cursor without touching terminal cells.
pub fn layout_preedit(
    preedit: &Preedit,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
) -> PreeditLayout {
    let rows = rows.max(1);
    let cols = cols.max(1);
    let caret_offset = preedit
        .cursor_range
        .filter(|(start, end)| {
            start <= end
                && *end <= preedit.text.len()
                && preedit.text.is_char_boundary(*start)
                && preedit.text.is_char_boundary(*end)
        })
        .map_or(preedit.text.len(), |(_, end)| end);

    let mut row = cursor.1.min(rows - 1);
    let mut col = cursor.0.min(cols);
    let mut glyphs = Vec::new();
    let mut spans: Vec<PreeditSpan> = Vec::new();
    let mut previous_glyph_cell = None;
    let mut rejected_base = false;
    let mut caret = None;

    for (byte_index, ch) in preedit.text.char_indices() {
        if byte_index == caret_offset {
            caret = Some((row.min(rows - 1), col.min(cols)));
        }
        if row >= rows {
            row = rows - 1;
            col = cols;
            break;
        }
        if ch == '\n' {
            row = row.saturating_add(1);
            col = 0;
            previous_glyph_cell = None;
            rejected_base = false;
            continue;
        }

        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width > cols {
            col = cols;
            previous_glyph_cell = None;
            rejected_base = true;
            continue;
        }
        if width > 0 && col > 0 && col.saturating_add(width) > cols {
            row = row.saturating_add(1);
            col = 0;
        }
        if row >= rows {
            row = rows - 1;
            col = cols;
            break;
        }

        if width == 0 && rejected_base {
            continue;
        }
        let glyph_cell = if width == 0 {
            previous_glyph_cell.unwrap_or((row, col.saturating_sub(1)))
        } else {
            (row, col)
        };
        glyphs.push(PreeditGlyph {
            ch,
            row: glyph_cell.0,
            col: glyph_cell.1.min(cols - 1),
        });

        if width > 0 {
            let span_start = col;
            let span_end = col.saturating_add(width).min(cols);
            if span_start < span_end {
                if let Some(last) = spans
                    .last_mut()
                    .filter(|last| last.row == row && last.end_col >= span_start)
                {
                    last.end_col = last.end_col.max(span_end);
                } else {
                    spans.push(PreeditSpan {
                        row,
                        start_col: span_start,
                        end_col: span_end,
                    });
                }
            }
            previous_glyph_cell = Some(glyph_cell);
            rejected_base = false;
        }
        if width > 0 {
            col = col.saturating_add(width);
            if col >= cols {
                if row + 1 < rows {
                    row += 1;
                    col = 0;
                } else {
                    col = cols;
                }
            }
        }
    }

    if caret.is_none() && caret_offset == preedit.text.len() {
        caret = Some((row.min(rows - 1), col.min(cols)));
    }

    PreeditLayout {
        glyphs,
        spans,
        caret: caret.unwrap_or((rows - 1, cols)),
    }
}

/// Computes the clamped IME candidate anchor position in target coordinates,
/// falling back to the live cursor cell when no non-empty preedit is active.
pub fn ime_anchor_position(
    preedit: Option<&Preedit>,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
    viewport: &RenderViewport,
) -> (f32, f32) {
    let (row, col) = match preedit.filter(|preedit| !preedit.is_empty()) {
        Some(preedit) => layout_preedit(preedit, cursor, rows, cols).caret,
        None => (cursor.1.min(rows.max(1) - 1), cursor.0.min(cols.max(1))),
    };
    let (mut x, mut y) = viewport.cell_pos(row, col.min(cols));
    let max_x = viewport.allocation_origin.0 + viewport.allocation_size.0 as f32;
    let max_y = viewport.allocation_origin.1 + viewport.allocation_size.1 as f32;
    x = x.clamp(viewport.allocation_origin.0, max_x);
    y = y.clamp(viewport.allocation_origin.1, max_y);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::RenderTarget;

    fn sample_metrics() -> TextMetrics {
        TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 16.0,
            underline_thickness: 2.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 2.0,
        }
    }

    #[test]
    fn compute_grid_size_from_allocation_not_full_surface() {
        let metrics = sample_metrics();
        let target = RenderTarget::new((10.0, 5.0), (200, 100), (800, 600));
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();
        // Allocation is 200×100; TEXT_PADDING is applied on each edge.
        let pad = harbor_config::TEXT_PADDING;
        let expected_cols = (((200.0 - 2.0 * pad) / metrics.cell_width).floor() as usize).max(2);
        let expected_rows = (((100.0 - 2.0 * pad) / metrics.line_height).floor() as usize).max(1);
        assert_eq!(grid.cols, expected_cols);
        assert_eq!(grid.rows, expected_rows);
        assert_eq!(viewport.allocation_origin, (10.0, 5.0));
        assert_eq!(viewport.allocation_size, (200, 100));
        assert_eq!(viewport.surface_size, (800, 600));
    }

    #[test]
    fn cell_bounds_include_allocation_origin() {
        let viewport = RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 0.0,
            scale_factor: 1.0,
            allocation_origin: (50.0, 30.0),
            allocation_size: (200, 100),
            surface_size: (800, 600),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        };
        let (x, y, right, bottom) = viewport.cell_bounds(1, 2);
        assert_eq!((x, y), (70.0, 50.0));
        assert_eq!((right, bottom), (80.0, 70.0));
    }

    #[test]
    fn should_return_supported_one_by_two_grid_for_tiny_allocation() {
        let viewport = RenderViewport::with_surface(10.0, 20.0, (1, 1), (800, 600));
        let grid = viewport.compute_grid_size();
        assert_eq!(grid.rows, 1);
        assert_eq!(grid.cols, 2);
    }

    #[test]
    fn should_expose_surface_dimensions_as_floats_for_ndc_projection() {
        // Arrange
        let viewport = RenderViewport::with_surface(10.0, 20.0, (200, 100), (800, 600));

        // Act
        let dims = viewport.surface_dimensions();

        // Assert
        assert_eq!(dims, (800.0, 600.0));
    }

    #[test]
    fn should_map_cell_pos_relative_to_allocation_origin() {
        // Arrange
        let viewport = RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 4.0,
            scale_factor: 1.0,
            allocation_origin: (100.0, 50.0),
            allocation_size: (200, 100),
            surface_size: (800, 600),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        };

        // Act
        let (x, y) = viewport.cell_pos(2, 3);

        // Assert
        assert_eq!((x, y), (134.0, 94.0));
    }

    #[test]
    fn should_derive_grid_from_physical_target_at_2x_scale_allocation() {
        // Arrange: already-physical values as produced by a 2× scale adaptation.
        let metrics = sample_metrics();
        let target = RenderTarget::new((20.0, 10.0), (400, 200), (1600, 1200));

        // Act
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();

        // Assert
        assert_eq!(viewport.allocation_origin, (20.0, 10.0));
        assert_eq!(viewport.allocation_size, (400, 200));
        assert_eq!(viewport.surface_size, (1600, 1200));
        let pad = harbor_config::TEXT_PADDING;
        assert_eq!(
            grid.cols,
            (((400.0 - 2.0 * pad) / metrics.cell_width).floor() as usize).max(2)
        );
        assert_eq!(
            grid.rows,
            (((200.0 - 2.0 * pad) / metrics.line_height).floor() as usize).max(1)
        );
    }

    #[test]
    fn should_preserve_supplied_physical_allocation_exactly() {
        // Arrange: physical values already rounded by the bridge adaptation.
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (101, 51), (800, 600));

        // Act
        let viewport = RenderViewport::from_target(target, &metrics);

        // Assert
        assert_eq!(viewport.allocation_origin, (0.0, 0.0));
        assert_eq!(viewport.allocation_size, (101, 51));
    }

    #[test]
    fn should_copy_metrics_and_surface_when_building_from_target() {
        // Arrange
        let metrics = sample_metrics();
        let target = RenderTarget::new((12.0, 8.0), (320, 160), (1280, 720));

        // Act
        let viewport = RenderViewport::from_target(target, &metrics);

        // Assert
        assert_eq!(viewport.cell_width, metrics.cell_width);
        assert_eq!(viewport.line_height, metrics.line_height);
        assert_eq!(viewport.padding, harbor_config::TEXT_PADDING);
        assert_eq!(viewport.allocation_origin, (12.0, 8.0));
        assert_eq!(viewport.allocation_size, (320, 160));
        assert_eq!(viewport.surface_size, (1280, 720));
    }

    #[test]
    fn should_return_minimum_grid_when_from_target_has_zero_allocation() {
        // Arrange
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (0, 0), (800, 600));

        // Act
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();

        // Assert
        assert_eq!(grid.rows, 1);
        assert_eq!(grid.cols, 2);
    }

    #[test]
    fn from_target_scales_padding_and_preserves_scale_factor() {
        let metrics = sample_metrics();
        let vp_1_5 = RenderViewport::from_target(
            RenderTarget::new_with_scale((0.0, 0.0), (1200, 900), (1200, 900), 1.5),
            &metrics,
        );
        assert_eq!(vp_1_5.scale_factor, 1.5);
        assert_eq!(vp_1_5.effective_scale_factor(), 1.5);
        assert_eq!(vp_1_5.padding, harbor_config::TEXT_PADDING * 1.5);

        let vp_2 = RenderViewport::from_target(
            RenderTarget::new_with_scale((0.0, 0.0), (1600, 1200), (1600, 1200), 2.0),
            &metrics,
        );
        assert_eq!(vp_2.scale_factor, 2.0);
        assert_eq!(vp_2.padding, harbor_config::TEXT_PADDING * 2.0);

        for invalid in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            let fallback = RenderViewport::from_target(
                RenderTarget {
                    scale_factor: invalid,
                    ..RenderTarget::new((0.0, 0.0), (800, 600), (800, 600))
                },
                &metrics,
            );
            assert_eq!(fallback.scale_factor, 1.0);
            assert_eq!(fallback.effective_scale_factor(), 1.0);
            assert_eq!(fallback.padding, harbor_config::TEXT_PADDING);
        }
    }

    #[test]
    fn preedit_wraps_from_live_cursor_and_places_fallback_caret_after_text() {
        let layout = layout_preedit(&Preedit::new("ab", None), (3, 0), 3, 4);

        assert_eq!(
            layout.glyphs,
            vec![
                PreeditGlyph {
                    ch: 'a',
                    row: 0,
                    col: 3
                },
                PreeditGlyph {
                    ch: 'b',
                    row: 1,
                    col: 0
                },
            ]
        );
        assert_eq!(layout.caret, (1, 1));
    }

    #[test]
    fn preedit_wraps_wide_glyphs_and_keeps_combining_marks_with_previous_cell() {
        let layout = layout_preedit(&Preedit::new("你a\u{301}", None), (3, 0), 3, 4);

        assert_eq!(
            layout.glyphs[0],
            PreeditGlyph {
                ch: '你',
                row: 1,
                col: 0
            }
        );
        assert_eq!(
            layout.glyphs[1],
            PreeditGlyph {
                ch: 'a',
                row: 1,
                col: 2
            }
        );
        assert_eq!(
            layout.glyphs[2],
            PreeditGlyph {
                ch: '\u{301}',
                row: 1,
                col: 2
            }
        );
        assert_eq!(layout.caret, (1, 3));

        let wide_combining = layout_preedit(&Preedit::new("你\u{301}", None), (0, 0), 2, 4);
        assert_eq!(wide_combining.glyphs[0].row, 0);
        assert_eq!(wide_combining.glyphs[0].col, 0);
        assert_eq!(wide_combining.glyphs[1].row, 0);
        assert_eq!(wide_combining.glyphs[1].col, 0);

        let edge_combining = layout_preedit(&Preedit::new("a\u{301}", None), (3, 0), 2, 4);
        assert_eq!(edge_combining.glyphs[0].row, 0);
        assert_eq!(edge_combining.glyphs[0].col, 3);
        assert_eq!(edge_combining.glyphs[1].row, 0);
        assert_eq!(edge_combining.glyphs[1].col, 3);
    }

    #[test]
    fn preedit_does_not_split_a_wide_glyph_in_a_one_column_grid() {
        let layout = layout_preedit(&Preedit::new("你\u{301}", None), (0, 0), 2, 1);

        assert!(layout.glyphs.is_empty());
        assert_eq!(layout.caret, (0, 1));
    }
    #[test]
    fn preedit_uses_valid_utf8_caret_and_falls_back_for_invalid_ranges() {
        let valid = layout_preedit(&Preedit::new("a你", Some((1, 1))), (0, 0), 2, 4);
        let reversed = layout_preedit(&Preedit::new("a你", Some((4, 1))), (0, 0), 2, 4);
        let split_codepoint = layout_preedit(&Preedit::new("a你", Some((2, 2))), (0, 0), 2, 4);

        assert_eq!(valid.caret, (0, 1));
        assert_eq!(reversed.caret, (0, 3));
        assert_eq!(split_codepoint.caret, (0, 3));
    }

    #[test]
    fn preedit_clips_beyond_visible_bottom_and_clamps_caret_to_right_edge() {
        let layout = layout_preedit(&Preedit::new("ab", None), (3, 0), 1, 4);

        assert_eq!(
            layout.glyphs,
            vec![PreeditGlyph {
                ch: 'a',
                row: 0,
                col: 3
            }]
        );
        assert_eq!(layout.caret, (0, 4));
    }

    #[test]
    fn preedit_spans_cover_wide_chars_spaces_and_ignore_combining_marks() {
        let mixed = layout_preedit(&Preedit::new("中a", None), (2, 1), 3, 8);
        assert_eq!(
            mixed.spans,
            vec![PreeditSpan {
                row: 1,
                start_col: 2,
                end_col: 5,
            }]
        );

        let spaced = layout_preedit(&Preedit::new("ni hao", None), (1, 0), 2, 10);
        assert_eq!(
            spaced.spans,
            vec![PreeditSpan {
                row: 0,
                start_col: 1,
                end_col: 7,
            }]
        );

        let combining = layout_preedit(&Preedit::new("e\u{301}你\u{301}", None), (0, 0), 2, 8);
        assert_eq!(
            combining.spans,
            vec![PreeditSpan {
                row: 0,
                start_col: 0,
                end_col: 3,
            }]
        );
    }

    #[test]
    fn preedit_spans_split_across_wraps_and_newlines() {
        let wrapped_wide = layout_preedit(&Preedit::new("你a", None), (3, 0), 3, 4);
        assert_eq!(
            wrapped_wide.spans,
            vec![PreeditSpan {
                row: 1,
                start_col: 0,
                end_col: 3,
            }]
        );

        let wrapped = layout_preedit(&Preedit::new("ab", None), (3, 0), 3, 4);
        assert_eq!(
            wrapped.spans,
            vec![
                PreeditSpan {
                    row: 0,
                    start_col: 3,
                    end_col: 4,
                },
                PreeditSpan {
                    row: 1,
                    start_col: 0,
                    end_col: 1,
                },
            ]
        );

        let newline = layout_preedit(&Preedit::new("ab\ncd", None), (2, 0), 3, 6);
        assert_eq!(
            newline.spans,
            vec![
                PreeditSpan {
                    row: 0,
                    start_col: 2,
                    end_col: 4,
                },
                PreeditSpan {
                    row: 1,
                    start_col: 0,
                    end_col: 2,
                },
            ]
        );

        let rejected = layout_preedit(&Preedit::new("你", None), (0, 0), 2, 1);
        assert!(rejected.spans.is_empty());
    }

    #[test]
    fn preedit_span_overlap_and_delta_dirty_ranges() {
        let spans = [PreeditSpan {
            row: 1,
            start_col: 3,
            end_col: 6,
        }];
        assert!(!preedit_spans_cover_cell(&spans, 0, 3, 1));
        assert!(!preedit_spans_cover_cell(&spans, 1, 2, 1));
        assert!(preedit_spans_cover_cell(&spans, 1, 2, 2));
        assert!(preedit_spans_cover_cell(&spans, 1, 3, 1));
        assert!(preedit_spans_cover_cell(&spans, 1, 5, 1));
        assert!(!preedit_spans_cover_cell(&spans, 1, 6, 1));

        let mut unchanged = Vec::new();
        push_preedit_delta_dirty_ranges(&spans, &spans, 4, 10, &mut unchanged);
        assert!(unchanged.is_empty());

        let next = [PreeditSpan {
            row: 1,
            start_col: 4,
            end_col: 8,
        }];
        let mut delta = Vec::new();
        push_preedit_delta_dirty_ranges(&spans, &next, 4, 10, &mut delta);
        assert_eq!(
            delta,
            vec![crate::model::DirtyRange {
                row: 1,
                start_col: 2,
                end_col: 8,
            }]
        );
    }
}
