use crate::model::TerminalSnapshot;
use harbor_config::Palette;
use harbor_text::TextMetrics;
use std::sync::Arc;

use super::gpu::{self, ColoredVertex, TerminalGpuAccess};
use super::selection::VisibleSelection;
use super::text::effective_glyph_color;
use crate::model::UnderlineStyle;
use crate::render::RenderViewport;
use crate::snapshot::{CellAttrs, Color, DirtyRange};

// ── Vertex builders (free fn, testable without GPU handles) ───────────────────

// Bounded per-cell builder scratch; retained GPU/CPU geometry is compacted by row.
// Curves use 16 strips; other styles use at most that many.
const UNDERLINE_VERTICES_PER_CELL: usize = 16 * 6;

/// Reject malformed public metric records before projecting or publishing resources.
/// Finite offsets may lie outside the row; placement clamps them back into it.
pub(super) fn valid_metrics(metrics: &TextMetrics) -> bool {
    [
        metrics.cell_width,
        metrics.line_height,
        metrics.ascent,
        metrics.underline_thickness,
        metrics.strikethrough_thickness,
    ]
    .into_iter()
    .all(|v| v.is_finite() && v > 0.0)
        && metrics.underline_position.is_finite()
        && metrics.strikethrough_position.is_finite()
}

/// Row-local geometry in f64: finite f32 metrics can overflow during ratios,
/// multiplication or offset addition, even when the final visible rect is small.
struct DecorationCell<'a> {
    view: &'a RenderViewport,
    bounds: [f64; 4],
    scale: f64,
}

impl<'a> DecorationCell<'a> {
    fn new(
        metrics: &TextMetrics,
        view: &'a RenderViewport,
        row: usize,
        col: usize,
    ) -> Option<Self> {
        if !valid_metrics(metrics) || !view.is_drawable() {
            return None;
        }
        let left = f64::from(view.allocation_origin.0)
            + f64::from(view.padding)
            + col as f64 * f64::from(view.cell_width);
        let top = f64::from(view.allocation_origin.1)
            + f64::from(view.padding)
            + row as f64 * f64::from(view.line_height);
        let right = left + f64::from(view.cell_width);
        let bottom = top + f64::from(view.line_height);
        (right > left && bottom > top).then_some(Self {
            view,
            bounds: [left, top, right, bottom],
            scale: f64::from(view.line_height) / f64::from(metrics.line_height),
        })
    }

    fn thickness(&self, thickness: f32) -> f64 {
        (f64::from(thickness) * self.scale)
            .max(1.0)
            .min(f64::from(self.view.line_height) / 4.0)
    }

    fn top(&self, offset: f64, height: f64) -> f64 {
        let [_, top, _, bottom] = self.bounds;
        (top + offset).clamp(top, (bottom - height).max(top))
    }

    fn rect(&self, rect: [f64; 4], color: [f32; 4]) -> [ColoredVertex; 6] {
        let [left, top, right, bottom] = self.bounds;
        let (ox, oy) = self.view.allocation_origin;
        let [x0, y0, x1, y1] = rect;
        let x0 = x0.max(left).max(f64::from(ox)).max(0.0);
        let y0 = y0.max(top).max(f64::from(oy)).max(0.0);
        let x1 = x1
            .min(right)
            .min(f64::from(ox) + f64::from(self.view.allocation_size.0))
            .min(f64::from(self.view.surface_size.0));
        let y1 = y1
            .min(bottom)
            .min(f64::from(oy) + f64::from(self.view.allocation_size.1))
            .min(f64::from(self.view.surface_size.1));
        if x1 <= x0 || y1 <= y0 {
            return [ColoredVertex::default(); 6];
        }
        let (w, h) = self.view.surface_dimensions();
        ColoredVertex::from_pixel_rect(x0 as f32, y0 as f32, x1 as f32, y1 as f32, color, w, h)
    }
}

#[cfg(test)]
fn effective_underline(cell: &crate::snapshot::Cell) -> UnderlineStyle {
    effective_underline_with_hover(cell, false)
}

fn effective_underline_with_hover(cell: &crate::snapshot::Cell, hovered: bool) -> UnderlineStyle {
    if cell.attrs.contains(CellAttrs::CONCEAL) {
        return UnderlineStyle::Off;
    }
    let explicit = cell.attrs.underline_style();
    if explicit != UnderlineStyle::Off {
        return explicit;
    }
    if hovered || cell.hyperlink().is_some() {
        UnderlineStyle::Single
    } else {
        UnderlineStyle::Off
    }
}

/// One non-overlapping slot per occupied cell, including wide continuations.
/// Pattern phase is grid-relative, so incremental updates cannot introduce seams.
#[cfg(test)]
fn underline_cell_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    row: usize,
    col: usize,
) -> [ColoredVertex; UNDERLINE_VERTICES_PER_CELL] {
    underline_cell_vertices_with_selection(metrics, snap, viewport, palette, row, col, false)
}

#[cfg(test)]
fn underline_cell_vertices_with_selection(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    row: usize,
    col: usize,
    selected: bool,
) -> [ColoredVertex; UNDERLINE_VERTICES_PER_CELL] {
    underline_cell_vertices_with_selection_and_hover(
        metrics,
        snap,
        viewport,
        palette,
        (row, col),
        DecorationCellPaint {
            selected,
            hovered: false,
            cursor_ink: None,
        },
    )
}

#[derive(Clone, Copy)]
struct DecorationCellPaint {
    selected: bool,
    hovered: bool,
    cursor_ink: Option<[f32; 4]>,
}

fn underline_cell_vertices_with_selection_and_hover(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    (row, col): (usize, usize),
    paint: DecorationCellPaint,
) -> [ColoredVertex; UNDERLINE_VERTICES_PER_CELL] {
    let mut out = [ColoredVertex::default(); UNDERLINE_VERTICES_PER_CELL];
    let cell = snap.cell(row, col);
    let style = effective_underline_with_hover(cell, paint.hovered);
    if style == UnderlineStyle::Off {
        return out;
    }
    let underline_color = cell.underline_color();
    let color = if let Some(ink) = paint.cursor_ink {
        ink
    } else if paint.selected
        && let Some(sel_fg) = palette.selection_foreground
    {
        sel_fg.components()
    } else if underline_color == Color::Default {
        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, paint.selected)
    } else {
        palette.resolve(underline_color)
    };
    let Some(projection) = DecorationCell::new(metrics, viewport, row, col) else {
        return out;
    };
    let [left, cell_y, right, cell_bottom] = projection.bounds;
    let thickness = projection.thickness(metrics.underline_thickness);
    // Reserve room inside this row for two lines or the wave's excursion.
    let band_height = (3.0 * thickness).min(cell_bottom - cell_y);
    let top = projection.top(
        f64::from(metrics.underline_position) * projection.scale,
        band_height,
    );
    let mut used = 0;
    let mut rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        if x1 > x0 && y1 > y0 {
            out[used..used + 6].copy_from_slice(&projection.rect([x0, y0, x1, y1], color));
            used += 6;
        }
    };
    match style {
        UnderlineStyle::Single => rect(left, top, right, top + thickness),
        UnderlineStyle::Double => {
            rect(left, top, right, top + thickness);
            rect(left, top + 2.0 * thickness, right, top + 3.0 * thickness);
        }
        UnderlineStyle::Curly => {
            let step = f64::from(viewport.cell_width) / 16.0;
            for segment in 0..16 {
                // One full wave per cell, continuous across adjacent cells.
                let x0 = left + segment as f64 * step;
                let x1 = if segment == 15 {
                    right
                } else {
                    left + (segment + 1) as f64 * step
                };
                let phase = (segment as f64 + 0.5) / 16.0 * std::f64::consts::TAU;
                let y = top + thickness * (1.0 + phase.sin());
                rect(x0, y, x1, y + thickness);
            }
        }
        UnderlineStyle::Dotted | UnderlineStyle::Dashed => {
            let on = if style == UnderlineStyle::Dotted {
                thickness
            } else {
                3.0 * thickness
            };
            // At most nine clipped intervals, including the partial leading one.
            // Relative phase and fixed iteration count remain safe when col is
            // large enough that adding a period to an absolute f32 stops advancing.
            let width = f64::from(viewport.cell_width);
            let period = (2.0 * on).max(width / 8.0);
            let phase = (col as f64 * width).rem_euclid(period);
            for segment in 0..9 {
                let start = -phase + segment as f64 * period;
                if start >= width {
                    break;
                }
                rect(
                    left + start.max(0.0),
                    top,
                    left + (start + on).min(width),
                    top + thickness,
                );
            }
        }
        UnderlineStyle::Off => {}
    }
    out
}

#[inline]
fn is_strikethrough_active(cell: &crate::model::Cell) -> bool {
    cell.attrs.contains(CellAttrs::STRIKETHROUGH)
        && !cell.attrs.contains(CellAttrs::CONCEAL)
        && cell.ch != ' '
}

#[cfg(test)]
fn strikethrough_cell_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    row: usize,
    col: usize,
) -> [ColoredVertex; 6] {
    strikethrough_cell_vertices_with_selection(
        metrics,
        snap,
        viewport,
        palette,
        (row, col),
        DecorationCellPaint {
            selected: false,
            hovered: false,
            cursor_ink: None,
        },
    )
}

fn strikethrough_cell_vertices_with_selection(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    (row, col): (usize, usize),
    paint: DecorationCellPaint,
) -> [ColoredVertex; 6] {
    let cell = snap.cell(row, col);
    if is_strikethrough_active(cell)
        && let Some(projection) = DecorationCell::new(metrics, viewport, row, col)
    {
        let [left, _, right, _] = projection.bounds;
        let thickness = projection.thickness(metrics.strikethrough_thickness);
        let top = projection.top(
            f64::from(metrics.strikethrough_position) * projection.scale - thickness / 2.0,
            thickness,
        );
        let color = paint.cursor_ink.unwrap_or_else(|| {
            effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, paint.selected)
        });
        return projection.rect([left, top, right, top + thickness], color);
    }
    [ColoredVertex::default(); 6]
}

#[cfg(test)]
fn append_strikethrough_range(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    range: &DirtyRange,
    vertices: &mut Vec<ColoredVertex>,
) {
    for col in range.start_col..range.end_col {
        vertices.extend_from_slice(&strikethrough_cell_vertices(
            metrics, snap, viewport, palette, range.row, col,
        ));
    }
}

/// Builds fixed-size underline slots for every occupied grid cell.
#[cfg(test)]
pub fn build_underline_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
) -> Vec<ColoredVertex> {
    let Some(cells) = slot_count(snap, u64::MAX) else {
        return Vec::new();
    };
    let mut vertices = Vec::with_capacity(cells * UNDERLINE_VERTICES_PER_CELL);
    for row in 0..snap.rows {
        for col in 0..snap.cols {
            vertices.extend_from_slice(&underline_cell_vertices(
                metrics, snap, viewport, palette, row, col,
            ));
        }
    }
    vertices
}

/// Top-of-row overline, one non-overlapping slot per occupied cell.
#[cfg(test)]
fn overline_cell_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    row: usize,
    col: usize,
) -> [ColoredVertex; 6] {
    overline_cell_vertices_with_selection(
        metrics,
        snap,
        viewport,
        palette,
        (row, col),
        DecorationCellPaint {
            selected: false,
            hovered: false,
            cursor_ink: None,
        },
    )
}

fn overline_cell_vertices_with_selection(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
    (row, col): (usize, usize),
    paint: DecorationCellPaint,
) -> [ColoredVertex; 6] {
    let cell = snap.cell(row, col);
    if !cell.attrs.contains(CellAttrs::OVERLINE) || cell.attrs.contains(CellAttrs::CONCEAL) {
        return [ColoredVertex::default(); 6];
    }
    let Some(projection) = DecorationCell::new(metrics, viewport, row, col) else {
        return [ColoredVertex::default(); 6];
    };
    let [left, top, right, _] = projection.bounds;
    let thickness = projection.thickness(metrics.underline_thickness);
    let color = paint.cursor_ink.unwrap_or_else(|| {
        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, paint.selected)
    });
    projection.rect([left, top, right, top + thickness], color)
}

/// Builds fixed-size overline slots for the occupied grid, including spaces.
#[cfg(test)]
pub fn build_overline_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
) -> Vec<ColoredVertex> {
    let Some(cells) = slot_count(snap, u64::MAX) else {
        return Vec::new();
    };
    let mut vertices = Vec::with_capacity(cells * 6);
    for row in 0..snap.rows {
        for col in 0..snap.cols {
            vertices.extend_from_slice(&overline_cell_vertices(
                metrics, snap, viewport, palette, row, col,
            ));
        }
    }
    vertices
}

/// Builds strikethrough vertices for every row.
/// Returns six `ColoredVertex` values per grid cell (degenerate for cells without decoration).
#[cfg(test)]
pub fn build_strikethrough_vertices(
    metrics: &TextMetrics,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    palette: &Palette,
) -> Vec<ColoredVertex> {
    let Some(cells) = slot_count(snap, u64::MAX) else {
        return Vec::new();
    };
    let mut vertices = Vec::with_capacity(cells * 6);
    for row in 0..snap.rows {
        append_strikethrough_range(
            metrics,
            snap,
            viewport,
            palette,
            &DirtyRange {
                row,
                start_col: 0,
                end_col: snap.cols,
            },
            &mut vertices,
        );
    }
    vertices
}

/// The largest decoration slot also bounds strike/overline counts and offsets.
pub(super) fn slot_count(snap: &TerminalSnapshot, max_buffer_size: u64) -> Option<usize> {
    let cells = snap.rows.checked_mul(snap.cols)?;
    if cells == 0 || snap.cells.len() < cells {
        return None;
    }
    let vertices = cells.checked_mul(UNDERLINE_VERTICES_PER_CELL)?;
    let bytes = vertices.checked_mul(std::mem::size_of::<gpu::PackedColoredVertex>())?;
    (vertices <= u32::MAX as usize && bytes as u64 <= max_buffer_size).then_some(cells)
}

// ── Decoration ────────────────────────────────────────────────────────────────

/// Underline / strikethrough / overline decoration overlay.
/// Rendered after text so lines draw over glyphs.
pub struct Decoration {
    pipeline: Arc<wgpu::RenderPipeline>,
    underline: gpu::ColoredRows,
    strikethrough: gpu::ColoredRows,
    overline: gpu::ColoredRows,
    rows: usize,
    cols: usize,
    metrics: TextMetrics,
    palette: Palette,
    selection: Option<VisibleSelection>,
    block_cursor: Option<super::cursor::BlockCursorCover>,
    preedit_spans: Vec<crate::layout::PreeditSpan>,
    hover_underline: Vec<DirtyRange>,
    dirty: bool,
    // Retain a valid projection through invalidation, but not a rejected preparation.
    viewport: Option<RenderViewport>,
}

impl Decoration {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        initial_surface_size: (u32, u32),
        snap: &TerminalSnapshot,
        metrics: TextMetrics,
        palette: Palette,
    ) -> Self {
        let viewport = RenderViewport::with_surface(
            metrics.cell_width,
            metrics.line_height,
            initial_surface_size,
            initial_surface_size,
        );
        Self::new_with_viewport(gpu, pipeline, &viewport, snap, metrics, palette)
    }

    pub(super) fn new_with_viewport(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        viewport: &RenderViewport,
        snap: &TerminalSnapshot,
        metrics: TextMetrics,
        palette: Palette,
    ) -> Self {
        let mut layer = Self {
            pipeline,
            underline: gpu::ColoredRows::default(),
            strikethrough: gpu::ColoredRows::default(),
            overline: gpu::ColoredRows::default(),
            rows: 0,
            cols: 0,
            metrics,
            palette,
            selection: None,
            block_cursor: None,
            preedit_spans: Vec::new(),
            hover_underline: Vec::new(),
            dirty: true,
            viewport: None,
        };
        layer.prepare_with_dirty(gpu, snap, &[], viewport);
        layer
    }

    pub fn invalidate_projection(&mut self) {
        self.dirty = true;
    }

    pub(super) fn set_metrics(&mut self, metrics: TextMetrics) {
        self.metrics = metrics;
        self.invalidate_projection();
    }

    pub(crate) fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.dirty = true;
    }

    pub(super) fn set_selection(&mut self, selection: Option<VisibleSelection>) {
        self.selection = selection;
    }

    pub(super) fn set_block_cursor(
        &mut self,
        block_cursor: Option<super::cursor::BlockCursorCover>,
    ) {
        self.block_cursor = block_cursor;
    }

    pub(super) fn set_preedit_spans(&mut self, spans: &[crate::layout::PreeditSpan]) {
        if self.preedit_spans.as_slice() != spans {
            self.preedit_spans.clear();
            self.preedit_spans.extend_from_slice(spans);
        }
    }

    pub(super) fn set_hover_underline(&mut self, ranges: &[DirtyRange]) {
        if self.hover_underline != ranges {
            self.hover_underline.clear();
            self.hover_underline.extend_from_slice(ranges);
            self.dirty = true;
        }
    }

    pub fn prepare_with_dirty(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        viewport: &RenderViewport,
    ) {
        if !valid_metrics(&self.metrics)
            || !viewport.is_drawable()
            || slot_count(snap, gpu.device().limits().max_buffer_size).is_none()
        {
            self.viewport = None;
            self.dirty = true;
            return;
        }
        let full = self.dirty
            || (snap.rows, snap.cols) != (self.rows, self.cols)
            || self.viewport != Some(*viewport)
            || dirty_ranges
                .iter()
                .any(|r| r.row >= snap.rows || r.start_col > r.end_col || r.end_col > snap.cols);
        let hover_underline = &self.hover_underline;
        let selection = self.selection;
        let block_cursor = self.block_cursor;
        let preedit_spans = &self.preedit_spans;
        let metrics = &self.metrics;
        let palette = &self.palette;
        self.underline
            .prepare(gpu, snap.rows, dirty_ranges, full, |row, vertices| {
                for col in 0..snap.cols {
                    if crate::layout::preedit_spans_cover_cell(preedit_spans, row, col, 1) {
                        continue;
                    }
                    let hovered = hover_underline
                        .iter()
                        .any(|r| r.row == row && col >= r.start_col && col < r.end_col);
                    if effective_underline_with_hover(snap.cell(row, col), hovered)
                        != UnderlineStyle::Off
                    {
                        let selected =
                            selection.is_some_and(|selection| selection.contains(row, col));
                        let cursor_ink = block_cursor
                            .filter(|cover| cover.contains(row, col))
                            .map(|cover| cover.fg_ink);
                        gpu::ColoredRows::append(
                            vertices,
                            &underline_cell_vertices_with_selection_and_hover(
                                metrics,
                                snap,
                                viewport,
                                palette,
                                (row, col),
                                DecorationCellPaint {
                                    selected,
                                    hovered,
                                    cursor_ink,
                                },
                            ),
                        );
                    }
                }
            });
        self.strikethrough
            .prepare(gpu, snap.rows, dirty_ranges, full, |row, vertices| {
                for col in 0..snap.cols {
                    if crate::layout::preedit_spans_cover_cell(preedit_spans, row, col, 1) {
                        continue;
                    }
                    if is_strikethrough_active(snap.cell(row, col)) {
                        let selected = self
                            .selection
                            .is_some_and(|selection| selection.contains(row, col));
                        let cursor_ink = block_cursor
                            .filter(|cover| cover.contains(row, col))
                            .map(|cover| cover.fg_ink);
                        gpu::ColoredRows::append(
                            vertices,
                            &strikethrough_cell_vertices_with_selection(
                                &self.metrics,
                                snap,
                                viewport,
                                &self.palette,
                                (row, col),
                                DecorationCellPaint {
                                    selected,
                                    hovered: false,
                                    cursor_ink,
                                },
                            ),
                        );
                    }
                }
            });
        self.overline
            .prepare(gpu, snap.rows, dirty_ranges, full, |row, vertices| {
                for col in 0..snap.cols {
                    if crate::layout::preedit_spans_cover_cell(preedit_spans, row, col, 1) {
                        continue;
                    }
                    let cell = snap.cell(row, col);
                    if cell.attrs.contains(CellAttrs::OVERLINE)
                        && !cell.attrs.contains(CellAttrs::CONCEAL)
                    {
                        let selected = self
                            .selection
                            .is_some_and(|selection| selection.contains(row, col));
                        let cursor_ink = block_cursor
                            .filter(|cover| cover.contains(row, col))
                            .map(|cover| cover.fg_ink);
                        gpu::ColoredRows::append(
                            vertices,
                            &overline_cell_vertices_with_selection(
                                &self.metrics,
                                snap,
                                viewport,
                                &self.palette,
                                (row, col),
                                DecorationCellPaint {
                                    selected,
                                    hovered: false,
                                    cursor_ink,
                                },
                            ),
                        );
                    }
                }
            });
        self.rows = snap.rows;
        self.cols = snap.cols;
        self.dirty = false;
        self.viewport = Some(*viewport);
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
    ) {
        if let Some(snap) = snap {
            self.prepare_with_dirty(gpu, snap, &snap.dirty_ranges, viewport);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.underline.is_empty() && self.strikethrough.is_empty() && self.overline.is_empty()
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.viewport.is_some() {
            self.underline.draw(pass, &self.pipeline);
            self.strikethrough.draw(pass, &self.pipeline);
            self.overline.draw(pass, &self.pipeline);
        }
    }
}

#[cfg(test)]
#[path = "decoration_tests.rs"]
mod modern_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;

    fn test_viewport() -> RenderViewport {
        RenderViewport::with_surface(10.0, 20.0, (800, 600), (800, 600))
    }

    fn test_metrics() -> TextMetrics {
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
    fn decoration_layer_generates_underline_vertices() {
        let mut terminal = Terminal::new_headless(2, 4);
        terminal.put_str("\x1b[4mtest\x1b[0m");
        let snap = terminal.screen().terminal_snapshot();
        let viewport = test_viewport();
        let metrics = test_metrics();

        let u_verts = build_underline_vertices(&metrics, &snap, &viewport, &Palette::default());
        assert_eq!(u_verts.len(), 2 * 4 * UNDERLINE_VERTICES_PER_CELL);
        assert_ne!(
            u_verts[0].position,
            [0.0, 0.0],
            "first cell underline should not be degenerate"
        );

        let s_verts = build_strikethrough_vertices(&metrics, &snap, &viewport, &Palette::default());
        assert_eq!(s_verts.len(), 2 * 4 * 6);
        assert_eq!(
            s_verts[0].position,
            [0.0, 0.0],
            "no strikethrough expected, should be degenerate"
        );
    }

    #[test]
    fn osc8_hyperlink_cells_are_underlined_until_close() {
        let mut terminal = Terminal::new_headless(1, 4);
        terminal.put_str("\x1b]8;;https://example.test\x1b\\a b\x1b]8;;\x1b\\x");
        let snap = terminal.screen().terminal_snapshot();

        let vertices = build_underline_vertices(
            &test_metrics(),
            &snap,
            &test_viewport(),
            &Palette::default(),
        );

        assert_eq!(vertices.len(), 4 * UNDERLINE_VERTICES_PER_CELL);
        assert_ne!(
            vertices[0].position,
            [0.0, 0.0],
            "linked character should have an underline"
        );
        assert_ne!(
            vertices[UNDERLINE_VERTICES_PER_CELL].position,
            [0.0, 0.0],
            "linked spaces should be continuously underlined"
        );
        assert_ne!(
            vertices[2 * UNDERLINE_VERTICES_PER_CELL].position,
            [0.0, 0.0],
            "linked character after a space should have an underline"
        );
        assert_eq!(
            vertices[3 * UNDERLINE_VERTICES_PER_CELL].position,
            [0.0, 0.0],
            "character after OSC 8 close should remain undecorated"
        );
    }

    #[test]
    fn decoration_layer_generates_strikethrough_vertices() {
        let mut terminal = Terminal::new_headless(2, 4);
        terminal.put_str("\x1b[9mstrike\x1b[0m");
        let snap = terminal.screen().terminal_snapshot();
        let viewport = test_viewport();
        let metrics = test_metrics();

        let s_verts = build_strikethrough_vertices(&metrics, &snap, &viewport, &Palette::default());
        assert_eq!(s_verts.len(), 2 * 4 * 6);
        assert_ne!(
            s_verts[0].position,
            [0.0, 0.0],
            "strikethrough should not be degenerate"
        );
    }

    #[test]
    fn inverse_decorations_use_effective_glyph_color() {
        let mut terminal = Terminal::new_headless(1, 1);
        terminal.put_str("\x1b[4;9;7mX");
        let snap = terminal.screen().terminal_snapshot();
        let palette = Palette {
            background: harbor_config::Rgba::from_rgba8(10, 20, 30, 64),
            ..Palette::default()
        };
        let expected = [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 1.0];

        let underline =
            build_underline_vertices(&test_metrics(), &snap, &test_viewport(), &palette);
        let strikethrough =
            build_strikethrough_vertices(&test_metrics(), &snap, &test_viewport(), &palette);

        assert_eq!(underline[0].color, expected);
        assert_eq!(strikethrough[0].color, expected);
    }

    #[test]
    fn hover_underline_emits_single_underline_unless_concealed_or_explicitly_styled() {
        let mut terminal = Terminal::new_headless(1, 3);
        terminal.put_str("a\x1b[8mb\x1b[28m\x1b[4:3mc");
        let snap = terminal.screen().terminal_snapshot();
        let metrics = test_metrics();
        let viewport = test_viewport();
        let palette = Palette::default();

        // Plain cell: Off without hover, Single with hover.
        assert_eq!(
            effective_underline_with_hover(snap.cell(0, 0), false),
            UnderlineStyle::Off
        );
        assert_eq!(
            effective_underline_with_hover(snap.cell(0, 0), true),
            UnderlineStyle::Single
        );
        let hovered_verts = underline_cell_vertices_with_selection_and_hover(
            &metrics,
            &snap,
            &viewport,
            &palette,
            (0, 0),
            DecorationCellPaint {
                selected: false,
                hovered: true,
                cursor_ink: None,
            },
        );
        assert_ne!(hovered_verts[0].position, [0.0, 0.0]);
        assert_eq!(hovered_verts[6].position, [0.0, 0.0]);

        // Concealed cell remains suppressed even on hover.
        assert_eq!(
            effective_underline_with_hover(snap.cell(0, 1), true),
            UnderlineStyle::Off
        );
        // Explicit SGR underline style is preserved.
        assert_eq!(
            effective_underline_with_hover(snap.cell(0, 2), true),
            UnderlineStyle::Curly
        );
    }

    #[test]
    fn osc8_multi_word_hyperlink_with_spaces_and_wide_chars_is_continuously_underlined() {
        let mut terminal = Terminal::new_headless(1, 7);
        terminal.put_str("\x1b]8;;https://example.test\x1b\\a 界 b\x1b]8;;\x1b\\x");
        let snap = terminal.screen().terminal_snapshot();
        let vertices = build_underline_vertices(
            &test_metrics(),
            &snap,
            &test_viewport(),
            &Palette::default(),
        );

        // Columns 0..6 ("a 界 b", including space at 1, wide lead at 2, continuation at 3, space at 4)
        // are all inside the OSC 8 span and must emit underline vertices.
        for col in 0..6 {
            assert_ne!(
                vertices[col * UNDERLINE_VERTICES_PER_CELL].position,
                [0.0, 0.0],
                "linked cell at col {col} should have an underline"
            );
        }
        // Column 6 ('x') is outside the OSC 8 span.
        assert_eq!(
            vertices[6 * UNDERLINE_VERTICES_PER_CELL].position,
            [0.0, 0.0],
            "character after OSC 8 close should remain undecorated"
        );
    }

    #[test]
    fn osc8_soft_wrapped_hyperlink_with_spaces_underlines_both_rows_and_matches_incremental() {
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("\x1b]8;;https://example.test\x1b\\ab cd ef\x1b]8;;\x1b\\");
        let snap = terminal.screen().terminal_snapshot();
        let metrics = test_metrics();
        let viewport = test_viewport();
        let palette = Palette::default();

        let full = build_underline_vertices(&metrics, &snap, &viewport, &palette);
        assert_eq!(full.len(), 2 * 5 * UNDERLINE_VERTICES_PER_CELL);

        // Row 0: "ab cd" (cols 0..5), Row 1: " ef" (cols 0..3, with leading space at wrap boundary).
        for (row, cols) in [(0, 0..5), (1, 0..3)] {
            for col in cols {
                let slot = (row * snap.cols + col) * UNDERLINE_VERTICES_PER_CELL;
                assert_ne!(
                    full[slot].position,
                    [0.0, 0.0],
                    "wrapped linked cell ({row}, {col}) should be underlined"
                );
                let incremental =
                    underline_cell_vertices(&metrics, &snap, &viewport, &palette, row, col);
                assert_eq!(
                    bytemuck::cast_slice::<_, u8>(&full[slot..slot + UNDERLINE_VERTICES_PER_CELL]),
                    bytemuck::cast_slice::<_, u8>(&incremental),
                    "full and incremental underline geometry must agree at ({row}, {col})"
                );
            }
        }

        // Trailing untouched cells on row 1 carry no HyperlinkId and remain undecorated.
        for col in 3..5 {
            let slot = (snap.cols + col) * UNDERLINE_VERTICES_PER_CELL;
            assert_eq!(
                full[slot].position,
                [0.0, 0.0],
                "unlinked trailing cell (1, {col}) should remain undecorated"
            );
        }
    }

    #[test]
    fn osc8_hyperlink_respects_explicit_sgr_underline_and_conceal_on_spaces() {
        let mut terminal = Terminal::new_headless(1, 7);
        // Cols: 0='a'(Single), 1=' '(Curly), 2='b'(Curly), 3=' '(Single after SGR 24),
        // 4='c'(Off, concealed), 5=' '(Off, concealed), 6='d'(Single after SGR 28).
        terminal.put_str(
            "\x1b]8;;https://example.test\x1b\\a\x1b[4:3m b\x1b[24m \x1b[8mc \x1b[28md\x1b]8;;\x1b\\",
        );
        let snap = terminal.screen().terminal_snapshot();

        assert_eq!(effective_underline(snap.cell(0, 0)), UnderlineStyle::Single);
        assert_eq!(effective_underline(snap.cell(0, 1)), UnderlineStyle::Curly);
        assert_eq!(effective_underline(snap.cell(0, 2)), UnderlineStyle::Curly);
        assert_eq!(effective_underline(snap.cell(0, 3)), UnderlineStyle::Single);
        assert_eq!(effective_underline(snap.cell(0, 4)), UnderlineStyle::Off);
        assert_eq!(effective_underline(snap.cell(0, 5)), UnderlineStyle::Off);
        assert_eq!(effective_underline(snap.cell(0, 6)), UnderlineStyle::Single);

        let vertices = build_underline_vertices(
            &test_metrics(),
            &snap,
            &test_viewport(),
            &Palette::default(),
        );
        for col in [0, 1, 2, 3, 6] {
            assert_ne!(
                vertices[col * UNDERLINE_VERTICES_PER_CELL].position,
                [0.0, 0.0],
                "non-concealed linked col {col} should emit underline vertices"
            );
        }
        for col in [4, 5] {
            assert_eq!(
                vertices[col * UNDERLINE_VERTICES_PER_CELL].position,
                [0.0, 0.0],
                "concealed linked col {col} should remain undecorated"
            );
        }
    }

    #[test]
    fn adjacent_distinct_osc8_hyperlinks_and_unlinked_spaces() {
        let mut terminal = Terminal::new_headless(1, 8);
        terminal.put_str(
            "\x1b]8;id=1;https://one.test\x1b\\a b\x1b]8;id=2;https://two.test\x1b\\c d\x1b]8;;\x1b\\ ",
        );
        let snap = terminal.screen().terminal_snapshot();

        let first_id = snap.cell(0, 0).hyperlink();
        let second_id = snap.cell(0, 3).hyperlink();
        assert!(first_id.is_some());
        assert!(second_id.is_some());
        assert_ne!(first_id, second_id);
        assert_eq!(snap.cell(0, 1).hyperlink(), first_id);
        assert_eq!(snap.cell(0, 4).hyperlink(), second_id);
        assert_eq!(snap.cell(0, 6).hyperlink(), None);
        assert_eq!(snap.cell(0, 7).hyperlink(), None);

        for col in 0..6 {
            assert_eq!(
                effective_underline(snap.cell(0, col)),
                UnderlineStyle::Single,
                "cell {col} in adjacent distinct links should be underlined"
            );
        }
        assert_eq!(effective_underline(snap.cell(0, 6)), UnderlineStyle::Off);
        assert_eq!(effective_underline(snap.cell(0, 7)), UnderlineStyle::Off);
    }
}
