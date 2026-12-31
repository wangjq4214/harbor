//! Retained projections with distinct cell-content and IME lifecycles.
use std::collections::{BTreeSet, HashSet};

use super::gpu::PackedColoredVertex;
use super::*;
use crate::layout::{PreeditSpan, preedit_spans_cover_cell};
use crate::render::cursor::BlockCursorCover;
use crate::render::selection::VisibleSelection;

#[derive(Clone, Copy, PartialEq)]
struct ProjectionKey {
    rows: usize,
    cols: usize,
    viewport: RenderViewport,
    metrics: [f32; 3],
    palette: Palette,
}

impl ProjectionKey {
    fn new(snap: &TerminalSnapshot, view: &OverlayView<'_>) -> Self {
        Self {
            rows: snap.rows,
            cols: snap.cols,
            viewport: *view.viewport,
            metrics: [
                view.metrics.cell_width,
                view.metrics.line_height,
                view.metrics.ascent,
            ],
            palette: *view.palette,
        }
    }
}

pub(super) struct OverlayView<'a> {
    pub atlas: &'a GlyphAtlas,
    pub metrics: &'a TextMetrics,
    pub palette: &'a Palette,
    pub viewport: &'a RenderViewport,
}

/// Paint dependencies include absent glyphs, so later admission can restore them.
/// Do not use the atlas's overall generation: unrelated stable additions need
/// neither geometry rebuilding nor uploads.
struct GlyphDependency {
    ch: char,
    placement: Option<[u32; 8]>,
}

impl GlyphDependency {
    fn placement(atlas: &GlyphAtlas, ch: char) -> Option<[u32; 8]> {
        atlas.glyph_by_char(ch).map(|g| {
            [
                g.uv.left.to_bits(),
                g.uv.top.to_bits(),
                g.uv.right.to_bits(),
                g.uv.bottom.to_bits(),
                g.width,
                g.height,
                g.bearing_x as u32,
                g.bearing_y as u32,
            ]
        })
    }

    fn new(atlas: &GlyphAtlas, ch: char) -> Self {
        Self {
            ch,
            placement: Self::placement(atlas, ch),
        }
    }

    fn changed(&self, atlas: &GlyphAtlas) -> bool {
        self.placement != Self::placement(atlas, self.ch)
    }
}

#[derive(Default)]
struct Batch<T: bytemuck::Pod + Default = TexturedVertex> {
    vertices: Vec<T>,
    buffer: Option<VertexBuffer<T>>,
}

impl<T: bytemuck::Pod + Default> Batch<T> {
    /// Keep CPU and GPU storage when unchanged. Scratch is reused between builds;
    /// no concatenation moves or uploads unrelated rows.
    fn update(&mut self, gpu: TerminalGpuAccess<'_>, scratch: &mut Vec<T>) -> usize {
        super::gpu::update_row_buffer(gpu, &mut self.buffer, &mut self.vertices, scratch)
    }

    fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        group: Option<&wgpu::BindGroup>,
    ) {
        if let Some(buffer) = &self.buffer {
            buffer.draw(pass, pipeline, group);
        }
    }
}

#[derive(Default)]
struct OverlayRow {
    batch: Batch,
    glyphs: Vec<GlyphDependency>,
}

#[derive(Default)]
pub(super) struct CellOverlays {
    key: Option<ProjectionKey>,
    rows: Vec<OverlayRow>,
    // Empty rows need no dependency checks on an unchanged preparation.
    dependent_rows: BTreeSet<usize>,
    // Retain ownership, not naked addresses: synthetic mutations detach shared
    // rows, and old allocations cannot be recycled into false identity matches.
    cells: Option<crate::snapshot::SnapshotCells>,
    suppressed: HashSet<usize>,
    preedit_spans: Vec<PreeditSpan>,
    selection: Option<VisibleSelection>,
    applied_selection: Option<VisibleSelection>,
    block_cursor: Option<BlockCursorCover>,
    applied_block_cursor: Option<BlockCursorCover>,
    scratch: Vec<TexturedVertex>,
}

pub(super) struct OverlayDamage<'a> {
    pub(super) suppressed: &'a HashSet<usize>,
    pub(super) preedit_spans: &'a [PreeditSpan],
    pub(super) dirty: &'a [DirtyRange],
    pub(super) force_full: bool,
}

impl CellOverlays {
    pub(super) fn set_selection(&mut self, selection: Option<VisibleSelection>) {
        self.selection = selection;
    }

    pub(super) fn set_block_cursor(&mut self, block_cursor: Option<BlockCursorCover>) {
        self.block_cursor = block_cursor;
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        view: OverlayView<'_>,
        damage: OverlayDamage<'_>,
    ) {
        let OverlayDamage {
            suppressed,
            preedit_spans,
            dirty,
            force_full,
        } = damage;
        #[cfg(test)]
        super::super::observations::reset_cell_overlay();
        let key = ProjectionKey::new(snap, &view);
        let full = force_full || self.key != Some(key);
        if self.rows.len() != snap.rows || self.key.is_some_and(|old| old.cols != snap.cols) {
            self.rows = (0..snap.rows).map(|_| OverlayRow::default()).collect();
            self.dependent_rows.clear();
        }
        let mut touched = BTreeSet::new();
        if full {
            touched.extend(0..snap.rows);
        } else {
            touched.extend(
                dirty
                    .iter()
                    .filter(|r| r.start_col < r.end_col && r.row < snap.rows)
                    .filter(|r| {
                        self.cells.as_ref().is_none_or(|old| {
                            !std::ptr::eq(&old[r.row * snap.cols], snap.cell(r.row, 0))
                        })
                    })
                    .map(|r| r.row),
            );
            // Suppression is independent of source-row identity: atlas admission
            // can change paint on a row whose cell payload is still shared.
            touched.extend(
                self.suppressed
                    .symmetric_difference(suppressed)
                    .map(|&index| index / snap.cols)
                    .filter(|&row| row < snap.rows),
            );
            touched.extend(
                self.dependent_rows
                    .iter()
                    .copied()
                    .filter(|&row| self.rows[row].glyphs.iter().any(|g| g.changed(view.atlas))),
            );
            if self.applied_selection != self.selection {
                let mut sel_delta = Vec::new();
                VisibleSelection::push_delta_dirty_ranges(
                    self.applied_selection,
                    self.selection,
                    snap.rows,
                    snap.cols,
                    &mut sel_delta,
                );
                touched.extend(sel_delta.into_iter().map(|r| r.row));
            }
            if self.applied_block_cursor != self.block_cursor {
                let mut cursor_delta = Vec::new();
                BlockCursorCover::push_delta_dirty_ranges(
                    self.applied_block_cursor,
                    self.block_cursor,
                    snap.rows,
                    snap.cols,
                    &mut cursor_delta,
                );
                touched.extend(cursor_delta.into_iter().map(|r| r.row));
            }
            if self.preedit_spans.as_slice() != preedit_spans {
                for span in self.preedit_spans.iter().chain(preedit_spans.iter()) {
                    if span.row >= snap.rows {
                        continue;
                    }
                    let start = span.start_col.saturating_sub(1).min(snap.cols);
                    let end = span.end_col.min(snap.cols);
                    if self.dependent_rows.contains(&span.row)
                        || (start..end).any(|col| {
                            let cell = snap.cell(span.row, col);
                            cell.isolated_mark || !cell.suffix().is_empty()
                        })
                    {
                        touched.insert(span.row);
                    }
                }
            }
        }
        for row in touched {
            #[cfg(test)]
            super::super::observations::record_cell_overlay(|work| work.built_rows.push(row));
            let retained = &mut self.rows[row];
            retained.glyphs.clear();
            self.scratch.clear();
            for col in 0..snap.cols {
                #[cfg(test)]
                super::super::observations::record_cell_overlay(|work| work.inspected_cells += 1);
                let cell = snap.cell(row, col);
                if cell.wide_continuation
                    || cell.attrs.contains(CellAttrs::CONCEAL)
                    || suppressed.contains(&(row * snap.cols + col))
                    || preedit_spans_cover_cell(preedit_spans, row, col, cell.grid_width())
                {
                    continue;
                }
                // Ordinary cells do not need geometry/color calculation.
                let suffix = cell.suffix();
                if !cell.isolated_mark && suffix.is_empty() {
                    continue;
                }
                let (x, y) = view.viewport.cell_pos(row, col);
                let selected = self
                    .selection
                    .is_some_and(|selection| selection.contains(row, col));
                let cursor_ink = self
                    .block_cursor
                    .filter(|cover| cover.contains(row, col))
                    .map(|cover| cover.fg_ink);
                let cell_view = OverlayCell {
                    x,
                    baseline: y + view.metrics.ascent.ceil(),
                    color: cursor_ink.unwrap_or_else(|| {
                        effective_glyph_color(view.palette, cell.fg, cell.bg, cell.attrs, selected)
                    }),
                    surface: view.viewport.surface_dimensions(),
                    width: cell.grid_width(),
                };
                let glyphs = cell
                    .isolated_mark
                    .then_some(('\u{25cc}', false))
                    .into_iter()
                    .chain(
                        suffix_paint_chars(suffix)
                            .chain(cell.isolated_mark.then_some(cell.ch))
                            .map(|ch| (ch, true)),
                    );
                for (ch, center) in glyphs {
                    retained.glyphs.push(GlyphDependency::new(view.atlas, ch));
                    append_overlay_glyph(
                        view.atlas,
                        view.metrics,
                        &mut self.scratch,
                        ch,
                        &cell_view,
                        center,
                    );
                }
            }
            if retained.glyphs.is_empty() {
                self.dependent_rows.remove(&row);
            } else {
                self.dependent_rows.insert(row);
            }
            let bytes = retained.batch.update(gpu, &mut self.scratch);
            #[cfg(test)]
            if bytes > 0 {
                super::super::observations::record_cell_overlay(|work| {
                    work.writes.push((row, bytes))
                });
            }
            #[cfg(not(test))]
            let _ = bytes;
        }
        self.key = Some(key);
        self.cells = Some(snap.cells.clone());
        self.applied_selection = self.selection;
        self.applied_block_cursor = self.block_cursor;
        if &self.suppressed != suppressed {
            self.suppressed.clone_from(suppressed);
        }
        if self.preedit_spans.as_slice() != preedit_spans {
            self.preedit_spans.clear();
            self.preedit_spans.extend_from_slice(preedit_spans);
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.dependent_rows.is_empty()
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
    ) {
        for &row in &self.dependent_rows {
            self.rows[row].batch.draw(pass, pipeline, Some(group));
        }
    }

    #[cfg(test)]
    pub fn count(&self) -> u32 {
        self.rows
            .iter()
            .map(|r| r.batch.vertices.len() as u32)
            .sum()
    }
}

#[derive(Default)]
pub(super) struct ImeOverlay {
    key: Option<ProjectionKey>,
    cursor: (usize, usize),
    text: String,
    spans: Vec<PreeditSpan>,
    glyphs: Vec<GlyphDependency>,
    underline: Batch<PackedColoredVertex>,
    underline_scratch: Vec<PackedColoredVertex>,
    batch: Batch,
    scratch: Vec<TexturedVertex>,
}

impl ImeOverlay {
    pub fn spans(&self) -> &[PreeditSpan] {
        &self.spans
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        preedit: Option<&Preedit>,
        view: OverlayView<'_>,
    ) {
        self.prepare_with_layout(gpu, snap, preedit, None, view);
    }

    pub fn prepare_with_layout(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        preedit: Option<&Preedit>,
        preedit_layout: Option<&crate::layout::PreeditLayout>,
        view: OverlayView<'_>,
    ) {
        #[cfg(test)]
        super::super::observations::reset_ime_overlay();
        let Some(preedit) = preedit.filter(|p| !p.is_empty()) else {
            if self.key.take().is_some() {
                self.text.clear();
                self.spans.clear();
                self.glyphs.clear();
                self.underline_scratch.clear();
                self.underline.update(gpu, &mut self.underline_scratch);
                self.scratch.clear();
                self.batch.update(gpu, &mut self.scratch);
                #[cfg(test)]
                super::super::observations::record_ime_overlay(|work| work.clears += 1);
            }
            return;
        };
        let key = ProjectionKey::new(snap, &view);
        let cursor = (snap.cursor_x, snap.cursor_y);
        // cursor_range affects caret layout, not the painted glyph projection.
        if self.key == Some(key)
            && self.cursor == cursor
            && self.text == preedit.text
            && !self.glyphs.iter().any(|g| g.changed(view.atlas))
        {
            return;
        }
        #[cfg(test)]
        super::super::observations::record_ime_overlay(|work| work.builds += 1);
        self.underline_scratch.clear();
        self.scratch.clear();
        self.glyphs.clear();
        let (surf_w, surf_h) = view.viewport.surface_dimensions();
        let color = glyph_color_with_palette(
            view.palette,
            Color::Default,
            Color::Default,
            CellAttrs::default(),
        );
        let owned_layout;
        let layout = match preedit_layout {
            Some(layout) => layout,
            None => {
                owned_layout = layout_preedit(preedit, cursor, snap.rows, snap.cols);
                &owned_layout
            }
        };
        for &span in &layout.spans {
            let (left, top, _, bottom) = view.viewport.cell_bounds(span.row, span.start_col);
            let (_, _, right, _) = view.viewport.cell_bounds(span.row, span.end_col - 1);
            let thickness = (view.metrics.line_height * 0.08)
                .clamp(1.0, 2.0)
                .min((bottom - top).max(0.0));
            self.underline_scratch
                .extend_from_slice(&PackedColoredVertex::from_pixel_rect(
                    left,
                    bottom - thickness,
                    right,
                    bottom,
                    color,
                    surf_w,
                    surf_h,
                ));
        }
        for positioned in &layout.glyphs {
            self.glyphs
                .push(GlyphDependency::new(view.atlas, positioned.ch));
            let Some(glyph) = view.atlas.glyph_by_char(positioned.ch) else {
                continue;
            };
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            let (cell_x, cell_y) = view.viewport.cell_pos(positioned.row, positioned.col);
            let baseline = cell_y + view.metrics.ascent.ceil();
            let left = cell_x + glyph.bearing_x as f32;
            let bottom = baseline - glyph.bearing_y as f32;
            self.scratch
                .extend_from_slice(&TexturedVertex::from_pixel_rect(
                    [
                        left,
                        bottom - glyph.height as f32,
                        left + glyph.width as f32,
                        bottom,
                    ],
                    [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
                    color,
                    (surf_w, surf_h),
                ));
        }
        let bytes = self.underline.update(gpu, &mut self.underline_scratch)
            + self.batch.update(gpu, &mut self.scratch);
        #[cfg(test)]
        if bytes > 0 {
            super::super::observations::record_ime_overlay(|work| work.writes.push(bytes));
        }
        #[cfg(not(test))]
        let _ = bytes;
        self.key = Some(key);
        self.cursor = cursor;
        self.text.clone_from(&preedit.text);
        self.spans.clone_from(&layout.spans);
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        colored_pipeline: &wgpu::RenderPipeline,
        clip_group: &wgpu::BindGroup,
        text_pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
    ) {
        pass.set_bind_group(0, clip_group, &[]);
        self.underline.draw(pass, colored_pipeline, None);
        pass.set_bind_group(1, clip_group, &[]);
        self.batch.draw(pass, text_pipeline, Some(group));
    }

    #[cfg(test)]
    pub fn count(&self) -> u32 {
        self.batch.vertices.len() as u32
    }

    #[cfg(test)]
    pub fn underline_count(&self) -> u32 {
        self.underline.vertices.len() as u32
    }
}

/// Render-time terminal cell replacement for Quick Select hint labels.
#[derive(Default)]
pub(super) struct QuickSelectCellOverlay {
    bg_quads: Batch<PackedColoredVertex>,
    bg_scratch: Vec<PackedColoredVertex>,
    glyphs: Batch<TexturedVertex>,
    glyph_scratch: Vec<TexturedVertex>,
    cells: Vec<crate::quick_select::QuickSelectHintCell>,
    viewport: Option<RenderViewport>,
    palette: Option<Palette>,
    glyph_deps: Vec<GlyphDependency>,
}

impl QuickSelectCellOverlay {
    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        cells: &[crate::quick_select::QuickSelectHintCell],
        view: OverlayView<'_>,
    ) {
        if cells.is_empty() {
            if !self.cells.is_empty() {
                self.cells.clear();
                self.viewport = None;
                self.palette = None;
                self.glyph_deps.clear();
                self.bg_scratch.clear();
                self.bg_quads.update(gpu, &mut self.bg_scratch);
                self.glyph_scratch.clear();
                self.glyphs.update(gpu, &mut self.glyph_scratch);
            }
            return;
        }
        if self.cells == cells
            && self.viewport == Some(*view.viewport)
            && self.palette == Some(*view.palette)
            && !self.glyph_deps.iter().any(|g| g.changed(view.atlas))
        {
            return;
        }

        self.cells.clear();
        self.cells.extend_from_slice(cells);
        self.viewport = Some(*view.viewport);
        self.palette = Some(*view.palette);
        self.glyph_deps.clear();
        self.bg_scratch.clear();
        self.glyph_scratch.clear();

        let (unmatched_bg, unmatched_fg, matched_bg, matched_fg) =
            quick_select_cell_colors(view.palette);
        let (surf_w, surf_h) = view.viewport.surface_dimensions();

        for &cell in cells {
            let (left, top, right, bottom) = view.viewport.cell_bounds(cell.row, cell.col);
            let (cell_bg, cell_fg) = if cell.matched {
                (matched_bg, matched_fg)
            } else {
                (unmatched_bg, unmatched_fg)
            };
            self.bg_scratch
                .extend_from_slice(&PackedColoredVertex::from_pixel_rect(
                    left, top, right, bottom, cell_bg, surf_w, surf_h,
                ));
            self.glyph_deps
                .push(GlyphDependency::new(view.atlas, cell.ch));
            let Some(glyph) = view.atlas.glyph_by_char(cell.ch) else {
                continue;
            };
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            let baseline = top + view.metrics.ascent.ceil();
            let gx = left + glyph.bearing_x as f32;
            let gy_bottom = baseline - glyph.bearing_y as f32;
            self.glyph_scratch
                .extend_from_slice(&TexturedVertex::from_pixel_rect(
                    [
                        gx,
                        gy_bottom - glyph.height as f32,
                        gx + glyph.width as f32,
                        gy_bottom,
                    ],
                    [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
                    cell_fg,
                    (surf_w, surf_h),
                ));
        }

        self.bg_quads.update(gpu, &mut self.bg_scratch);
        self.glyphs.update(gpu, &mut self.glyph_scratch);
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        colored_pipeline: &wgpu::RenderPipeline,
        clip_group: &wgpu::BindGroup,
        text_pipeline: &wgpu::RenderPipeline,
        atlas_group: &wgpu::BindGroup,
    ) {
        if self.cells.is_empty() {
            return;
        }
        pass.set_bind_group(0, clip_group, &[]);
        self.bg_quads.draw(pass, colored_pipeline, None);
        pass.set_bind_group(1, clip_group, &[]);
        self.glyphs.draw(pass, text_pipeline, Some(atlas_group));
    }
}

fn quick_select_cell_colors(palette: &Palette) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
    let accent = palette.normal[3].components();
    let bg = palette.background.components();
    let fg = palette.foreground.components();

    let accent_lum = relative_luminance(accent);
    let bg_lum = relative_luminance(bg);
    let fg_lum = relative_luminance(fg);
    let bg_contrast = contrast_ratio(accent_lum, bg_lum);
    let fg_contrast = contrast_ratio(accent_lum, fg_lum);

    let ink = if bg_contrast >= fg_contrast && bg_contrast >= 4.5 {
        bg
    } else if fg_contrast >= 4.5 {
        fg
    } else if accent_lum > 0.35 {
        [0.067, 0.075, 0.094, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    let unmatched_bg = [accent[0], accent[1], accent[2], 1.0];
    let unmatched_fg = [ink[0], ink[1], ink[2], 1.0];
    let matched_bg = [
        accent[0] * 0.45 + bg[0] * 0.55,
        accent[1] * 0.45 + bg[1] * 0.55,
        accent[2] * 0.45 + bg[2] * 0.55,
        1.0,
    ];
    let matched_fg = [ink[0], ink[1], ink[2], 0.65];
    (unmatched_bg, unmatched_fg, matched_bg, matched_fg)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(rgba: [f32; 4]) -> f32 {
    0.2126 * srgb_to_linear(rgba[0])
        + 0.7152 * srgb_to_linear(rgba[1])
        + 0.0722 * srgb_to_linear(rgba[2])
}

fn contrast_ratio(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod duration_overlay_tests {
    use super::*;
    use crate::input::InputModes;
    use crate::model::CursorShape;
    use crate::snapshot::SnapshotCells;
    use crate::types::{CommandDurationStatus, VisibleCommandDuration};

    fn snapshot_with_rows(rows: &[&str], cols: usize) -> TerminalSnapshot {
        let mut cells = Vec::with_capacity(rows.len() * cols);
        for line in rows {
            let mut row = vec![crate::model::Cell::default(); cols];
            for (i, ch) in line.chars().take(cols).enumerate() {
                row[i].ch = ch;
            }
            cells.extend(row);
        }
        TerminalSnapshot {
            rows: rows.len(),
            cols,
            cells: SnapshotCells::from_grid(cells, cols),
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: false,
            cursor_blink: false,
            cursor_shape: CursorShape::Block,
            scroll_count: 10,
            view_offset: 0,
            history_start: 0,
            wrapped: vec![false; rows.len()],
            is_alt: false,
            input_modes: InputModes::default(),
            dirty_ranges: Vec::new(),
        }
    }

    #[test]
    fn resolve_duration_pills_enforces_scrollbar_clearance_and_non_overlap() {
        let vp = RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 8.0,
            scale_factor: 1.0,
            allocation_origin: (0.0, 0.0),
            allocation_size: (320, 120),
            surface_size: (320, 120),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        };
        // Row 0 short prompt fits; Row 1 long prompt collides and must hide.
        let snap = snapshot_with_rows(&["$ ok", "very-long-command-line-filling-row"], 30);
        let durations = [
            VisibleCommandDuration {
                row: 0,
                duration_ms: 42,
                status: CommandDurationStatus::Pass,
            },
            VisibleCommandDuration {
                row: 1,
                duration_ms: 1_250,
                status: CommandDurationStatus::Fail,
            },
        ];

        let with_sb = resolve_duration_pills(&snap, &durations, &vp, true);
        assert_eq!(with_sb.len(), 1);
        assert_eq!(with_sb[0].row, 0);
        assert_eq!(with_sb[0].label, "42ms");
        let sb_right_edge = crate::scrollbar_geometry::content_right_edge_for_overlays(true, &vp);
        let no_sb_right_edge =
            crate::scrollbar_geometry::content_right_edge_for_overlays(false, &vp);
        assert!(sb_right_edge < no_sb_right_edge);
        assert_eq!(with_sb[0].right, sb_right_edge);

        let without_sb = resolve_duration_pills(&snap, &durations, &vp, false);
        assert_eq!(without_sb.len(), 1);
        assert_eq!(without_sb[0].right, no_sb_right_edge);
    }

    #[test]
    fn duration_pill_colors_follow_palette_with_readable_contrast() {
        let palette = Palette::default();
        for status in [
            CommandDurationStatus::Pass,
            CommandDurationStatus::Fail,
            CommandDurationStatus::Neutral,
        ] {
            let (bg, fg) = command_duration_pill_colors(&palette, status);
            assert_eq!(bg[3], 1.0);
            assert_eq!(fg[3], 1.0);
            assert!(
                contrast_ratio(relative_luminance(bg), relative_luminance(fg)) >= 4.5,
                "low contrast for {status:?}"
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ResolvedDurationPill {
    pub row: usize,
    pub label: String,
    pub status: crate::types::CommandDurationStatus,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub text_left: f32,
    pub row_top: f32,
}

fn cell_has_visible_content(cell: &crate::model::Cell) -> bool {
    cell.ch != ' '
        || !cell.suffix().is_empty()
        || cell.isolated_mark
        || cell.wide_continuation
        || cell.bg != Color::Default
        || cell.attrs.contains(CellAttrs::INVERSE)
        || cell.attrs.contains(CellAttrs::STRIKETHROUGH)
        || cell.attrs.contains(CellAttrs::OVERLINE)
        || cell.attrs.underline_style() != crate::model::UnderlineStyle::Off
        || cell.hyperlink().is_some()
}

pub(super) fn resolve_duration_pills(
    snap: &TerminalSnapshot,
    durations: &[crate::types::VisibleCommandDuration],
    viewport: &RenderViewport,
    scrollbar_visible: bool,
) -> Vec<ResolvedDurationPill> {
    if durations.is_empty()
        || snap.rows == 0
        || snap.cols == 0
        || !viewport.cell_width.is_finite()
        || viewport.cell_width <= 0.0
        || !viewport.line_height.is_finite()
        || viewport.line_height <= 0.0
        || !viewport.padding.is_finite()
    {
        return Vec::new();
    }
    let right_edge =
        crate::scrollbar_geometry::content_right_edge_for_overlays(scrollbar_visible, viewport);
    let left_margin = viewport.allocation_origin.0 + viewport.padding;
    let scale = viewport.effective_scale_factor();
    let pad_x = (viewport.cell_width * 0.5).round().max(3.0 * scale);
    let mut out = Vec::with_capacity(durations.len());
    for &entry in durations {
        if entry.row >= snap.rows {
            continue;
        }
        let label = crate::types::format_command_duration(entry.duration_ms);
        let pill_w = label.len() as f32 * viewport.cell_width + 2.0 * pad_x;
        let pill_right = right_edge;
        let pill_left = pill_right - pill_w;
        if !pill_left.is_finite() || !pill_right.is_finite() || pill_left < left_margin {
            continue;
        }
        let row_cells = snap.row(entry.row);
        let last_used_col = row_cells.iter().rposition(cell_has_visible_content);
        let content_end_x = last_used_col.map_or(left_margin, |c| {
            left_margin + (c + 1) as f32 * viewport.cell_width
        });
        // Leave at least one full cell gap so prompt text and right prompts never collide.
        if content_end_x + viewport.cell_width > pill_left {
            continue;
        }
        let (_, row_top, _, row_bottom) = viewport.cell_bounds(entry.row, 0);
        let inset_y = (1.0 * scale).round().min((row_bottom - row_top) * 0.15);
        out.push(ResolvedDurationPill {
            row: entry.row,
            label,
            status: entry.status,
            left: pill_left,
            top: row_top + inset_y,
            right: pill_right,
            bottom: row_bottom - inset_y,
            text_left: pill_left + pad_x,
            row_top,
        });
    }
    out
}

pub(super) fn command_duration_pill_colors(
    palette: &Palette,
    status: crate::types::CommandDurationStatus,
) -> ([f32; 4], [f32; 4]) {
    let bg = palette.background.components();
    let fg = palette.foreground.components();
    let accent = match status {
        crate::types::CommandDurationStatus::Pass => palette.normal[2],
        crate::types::CommandDurationStatus::Fail => palette.normal[1],
        crate::types::CommandDurationStatus::Neutral => palette.foreground,
    }
    .components();

    let pill_bg = [
        bg[0] * 0.84 + accent[0] * 0.16,
        bg[1] * 0.84 + accent[1] * 0.16,
        bg[2] * 0.84 + accent[2] * 0.16,
        1.0,
    ];
    let candidate_fg = [
        accent[0] * 0.68 + fg[0] * 0.32,
        accent[1] * 0.68 + fg[1] * 0.32,
        accent[2] * 0.68 + fg[2] * 0.32,
        1.0,
    ];
    let bg_lum = relative_luminance(pill_bg);
    let pill_fg = if contrast_ratio(bg_lum, relative_luminance(candidate_fg)) >= 4.5 {
        candidate_fg
    } else if contrast_ratio(bg_lum, relative_luminance(fg)) >= 4.5 {
        [fg[0], fg[1], fg[2], 1.0]
    } else if bg_lum > 0.35 {
        [0.067, 0.075, 0.094, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };
    (pill_bg, pill_fg)
}

/// Non-mutating right-aligned OSC 133 completed command duration pill overlay.
#[derive(Default)]
pub(super) struct CommandDurationOverlay {
    bg_quads: Batch<PackedColoredVertex>,
    bg_scratch: Vec<PackedColoredVertex>,
    glyphs: Batch<TexturedVertex>,
    glyph_scratch: Vec<TexturedVertex>,
    pills: Vec<ResolvedDurationPill>,
    viewport: Option<RenderViewport>,
    palette: Option<Palette>,
    glyph_deps: Vec<GlyphDependency>,
}

impl CommandDurationOverlay {
    #[cfg(test)]
    pub fn active_pill_count(&self) -> usize {
        self.pills.len()
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        pills: Vec<ResolvedDurationPill>,
        view: OverlayView<'_>,
    ) {
        if pills.is_empty() {
            if !self.pills.is_empty() {
                self.pills.clear();
                self.viewport = None;
                self.palette = None;
                self.glyph_deps.clear();
                self.bg_scratch.clear();
                self.bg_quads.update(gpu, &mut self.bg_scratch);
                self.glyph_scratch.clear();
                self.glyphs.update(gpu, &mut self.glyph_scratch);
            }
            return;
        }
        if self.pills == pills
            && self.viewport == Some(*view.viewport)
            && self.palette == Some(*view.palette)
            && !self.glyph_deps.iter().any(|g| g.changed(view.atlas))
        {
            return;
        }

        self.pills = pills;
        self.viewport = Some(*view.viewport);
        self.palette = Some(*view.palette);
        self.glyph_deps.clear();
        self.bg_scratch.clear();
        self.glyph_scratch.clear();

        let (surf_w, surf_h) = view.viewport.surface_dimensions();
        for pill in &self.pills {
            let (pill_bg, pill_fg) = command_duration_pill_colors(view.palette, pill.status);
            self.bg_scratch
                .extend_from_slice(&PackedColoredVertex::from_pixel_rect(
                    pill.left,
                    pill.top,
                    pill.right,
                    pill.bottom,
                    pill_bg,
                    surf_w,
                    surf_h,
                ));
            let baseline = pill.row_top + view.metrics.ascent.ceil();
            for (idx, ch) in pill.label.chars().enumerate() {
                self.glyph_deps.push(GlyphDependency::new(view.atlas, ch));
                let Some(glyph) = view.atlas.glyph_by_char(ch) else {
                    continue;
                };
                if glyph.width == 0 || glyph.height == 0 {
                    continue;
                }
                let cell_left = pill.text_left + idx as f32 * view.viewport.cell_width;
                let gx = cell_left + glyph.bearing_x as f32;
                let gy_bottom = baseline - glyph.bearing_y as f32;
                self.glyph_scratch
                    .extend_from_slice(&TexturedVertex::from_pixel_rect(
                        [
                            gx,
                            gy_bottom - glyph.height as f32,
                            gx + glyph.width as f32,
                            gy_bottom,
                        ],
                        [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
                        pill_fg,
                        (surf_w, surf_h),
                    ));
            }
        }

        self.bg_quads.update(gpu, &mut self.bg_scratch);
        self.glyphs.update(gpu, &mut self.glyph_scratch);
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        colored_pipeline: &wgpu::RenderPipeline,
        clip_group: &wgpu::BindGroup,
        text_pipeline: &wgpu::RenderPipeline,
        atlas_group: &wgpu::BindGroup,
    ) {
        if self.pills.is_empty() {
            return;
        }
        pass.set_bind_group(0, clip_group, &[]);
        self.bg_quads.draw(pass, colored_pipeline, None);
        pass.set_bind_group(1, clip_group, &[]);
        self.glyphs.draw(pass, text_pipeline, Some(atlas_group));
    }
}
