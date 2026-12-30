use crate::model::TerminalSnapshot;
use harbor_config::Palette;
use std::sync::Arc;

use super::gpu::{self, ColoredInstance, ColoredVertex, TerminalGpuAccess};
use crate::render::RenderViewport;
use crate::snapshot::{CellAttrs, Color, DirtyRange};

// ── BackgroundLayer ───────────────────────────────────────────────────────────

/// Draws the full-allocation default tint (slot 0) plus RLE-compacted
/// solid-color rectangles for non-default background spans.
/// Rendered before the text layer so glyphs appear on top.
pub struct Background {
    pipeline: Arc<wgpu::RenderPipeline>,
    viewport_uniform: gpu::ViewportUniformBuffer,
    /// Slot 0 is always the full-allocation default tint quad; slots `1..` hold
    /// compacted row-wise RLE non-default background spans.
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    drawn_instances: u32,
    row_spans: Vec<Vec<ColoredInstance>>,
    row_offsets: Vec<usize>,
    non_default_span_count: usize,
    last_allocation_size: (u32, u32),
    last_cell_metrics: (u32, u32, u32),
    dirty: bool,
    rows: usize,
    cols: usize,
    tint: [f32; 4],
    palette: Palette,
    staging: Vec<ColoredInstance>,
}

fn cell_metrics_key(viewport: &RenderViewport) -> (u32, u32, u32) {
    (
        viewport.cell_width.to_bits(),
        viewport.line_height.to_bits(),
        viewport.padding.to_bits(),
    )
}

impl Background {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Number of non-default RLE spans currently resident (excluding slot 0 full rect).
    #[cfg(test)]
    pub(crate) fn span_count(&self) -> usize {
        self.non_default_span_count
    }

    /// Total GPU instances issued in `draw` (`1 + span_count`).
    #[cfg(test)]
    pub(crate) fn drawn_instance_count(&self) -> u32 {
        self.drawn_instances
    }

    /// Creates the background layer with its own viewport uniform layout.
    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        initial_surface_size: (u32, u32),
        snap: &TerminalSnapshot,
        cell_size: (f32, f32),
        tint: [f32; 4],
        palette: Palette,
    ) -> Self {
        let viewport = RenderViewport::with_surface(
            cell_size.0,
            cell_size.1,
            initial_surface_size,
            initial_surface_size,
        );
        Self::new_with_viewport(gpu, pipeline, &viewport, snap, tint, palette)
    }

    pub(super) fn new_with_viewport(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        viewport: &RenderViewport,
        snap: &TerminalSnapshot,
        tint: [f32; 4],
        palette: Palette,
    ) -> Self {
        let viewport_layout = gpu::create_viewport_bind_group_layout(gpu.device());
        let mut scratch = Vec::new();
        let mut layer = Self::new_with_viewport_and_staging(
            gpu,
            pipeline,
            (&viewport_layout, viewport),
            snap,
            tint,
            palette,
            &mut scratch,
        );
        layer.staging = scratch;
        layer
    }

    pub(super) fn new_with_viewport_and_staging(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        (viewport_layout, viewport): (&wgpu::BindGroupLayout, &RenderViewport),
        snap: &TerminalSnapshot,
        tint: [f32; 4],
        palette: Palette,
        staging: &mut Vec<ColoredInstance>,
    ) -> Self {
        let is_srgb_premul_bg = gpu.format().is_srgb() && viewport.rounded_clip.is_some();
        let viewport_uniform = gpu::ViewportUniformBuffer::new(
            gpu.device(),
            viewport_layout,
            gpu::ViewportUniform::from_viewport_ext(
                viewport,
                0,
                0,
                0,
                is_srgb_premul_bg,
                gpu.format().is_srgb(),
            ),
        );
        let initial_cap = 16usize;
        let instance_buffer =
            gpu::create_sized_instance_buffer::<ColoredInstance>(gpu.device(), initial_cap);

        let mut layer = Self {
            pipeline,
            viewport_uniform,
            instance_buffer,
            instance_capacity: initial_cap,
            drawn_instances: 1,
            row_spans: Vec::new(),
            row_offsets: Vec::new(),
            non_default_span_count: 0,
            last_allocation_size: viewport.allocation_size,
            last_cell_metrics: cell_metrics_key(viewport),
            dirty: true,
            rows: snap.rows,
            cols: snap.cols,
            tint,
            palette,
            staging: Vec::new(),
        };

        layer.rebuild_all_spans(gpu, snap, viewport, staging);
        layer.dirty = false;
        layer
    }

    /// Builds one quad covering the whole allocation with the default tint,
    /// including the text padding and leftover grid margin the per-cell quads
    /// cannot reach.
    pub fn build_full_rect_vertices(
        viewport: &RenderViewport,
        tint: [f32; 4],
    ) -> [ColoredVertex; 6] {
        let (origin_x, origin_y) = viewport.allocation_origin;
        let (surf_w, surf_h) = viewport.surface_dimensions();
        ColoredVertex::from_pixel_rect(
            origin_x,
            origin_y,
            origin_x + viewport.allocation_size.0 as f32,
            origin_y + viewport.allocation_size.1 as f32,
            tint,
            surf_w,
            surf_h,
        )
    }

    fn full_rect_instance(&self, viewport: &RenderViewport) -> ColoredInstance {
        ColoredInstance::from_local_rect(
            0.0,
            0.0,
            viewport.allocation_size.0 as f32,
            viewport.allocation_size.1 as f32,
            self.tint,
        )
    }

    fn ensure_instance_capacity(&mut self, device: &wgpu::Device, required: usize) {
        if required > self.instance_capacity {
            let new_cap = required.max(16).next_power_of_two();
            self.instance_buffer =
                gpu::create_sized_instance_buffer::<ColoredInstance>(device, new_cap);
            self.instance_capacity = new_cap;
        }
    }

    fn build_row_rle_spans(
        row: usize,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
        out: &mut Vec<ColoredInstance>,
    ) {
        out.clear();
        let (ox, oy) = viewport.allocation_origin;
        let row_cells = snap.row(row);
        for (col, cell) in row_cells.iter().enumerate() {
            let inverse = cell.attrs.contains(CellAttrs::INVERSE);
            if cell.bg == Color::Default && !inverse {
                continue;
            }
            let (left, top, right, bottom) = viewport.cell_bounds(row, col);
            let local_left = left - ox;
            let local_top = top - oy;
            let local_right = right - ox;
            let local_bottom = bottom - oy;
            let color = if inverse {
                palette.resolve(cell.fg)
            } else {
                palette.resolve(cell.bg)
            };
            let packed = gpu::pack_unorm8x4(color);
            if let Some(prev) = out.last_mut()
                && prev.color == packed
                && prev.rect[1] == local_top
                && prev.rect[3] == local_bottom
                && prev.rect[2] == local_left
            {
                prev.rect[2] = local_right;
            } else {
                out.push(ColoredInstance {
                    rect: [local_left, local_top, local_right, local_bottom],
                    color: packed,
                });
            }
        }
    }

    fn rebuild_all_spans(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        staging: &mut Vec<ColoredInstance>,
    ) {
        self.row_spans.resize_with(snap.rows, Vec::new);
        self.row_spans.truncate(snap.rows);
        self.row_offsets.clear();
        self.row_offsets.reserve(snap.rows);
        let mut total_spans = 0usize;
        for row in 0..snap.rows {
            self.row_offsets.push(total_spans);
            Self::build_row_rle_spans(row, snap, viewport, &self.palette, &mut self.row_spans[row]);
            total_spans += self.row_spans[row].len();
        }
        self.non_default_span_count = total_spans;
        self.pack_and_upload_all(gpu, viewport, staging);
        self.last_allocation_size = viewport.allocation_size;
        self.last_cell_metrics = cell_metrics_key(viewport);
        self.rows = snap.rows;
        self.cols = snap.cols;
    }

    fn pack_and_upload_all(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        viewport: &RenderViewport,
        staging: &mut Vec<ColoredInstance>,
    ) {
        let total = 1 + self.non_default_span_count;
        self.ensure_instance_capacity(gpu.device(), total);
        staging.clear();
        staging.reserve(total);
        staging.push(self.full_rect_instance(viewport));
        for spans in &self.row_spans {
            staging.extend_from_slice(spans);
        }
        gpu.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(staging));
        self.drawn_instances = total as u32;
    }

    /// Builds background vertices using the built-in palette.
    pub fn build_background_row_vertices(
        row: usize,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Vec<ColoredVertex> {
        Self::build_background_row_vertices_with_palette(row, snap, viewport, &Palette::default())
    }

    /// Builds background vertices using an injected startup palette.
    pub fn build_background_row_vertices_with_palette(
        row: usize,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
    ) -> Vec<ColoredVertex> {
        Self::build_background_range_vertices(row, 0, snap.cols, snap, viewport, palette)
    }

    /// Builds background vertices for a slice of columns in a single row `[start_col, end_col)`.
    ///
    /// Default-background cells stay degenerate: the full-allocation tint quad
    /// drawn by [`Background::draw`] already covers them, and painting them a
    /// second time would double-apply the translucent tint over acrylic.
    pub fn build_background_range_vertices(
        row: usize,
        start_col: usize,
        end_col: usize,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
    ) -> Vec<ColoredVertex> {
        let mut verts = Vec::with_capacity((end_col - start_col) * 6);
        Self::append_background_range_vertices(
            row, start_col, end_col, snap, viewport, palette, &mut verts,
        );
        verts
    }

    fn append_background_range_vertices(
        row: usize,
        start_col: usize,
        end_col: usize,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
        verts: &mut Vec<ColoredVertex>,
    ) {
        verts.reserve((end_col - start_col) * 6);
        let (surf_w, surf_h) = viewport.surface_dimensions();
        let row_cells = snap.row(row);
        for (col, cell) in (start_col..end_col).zip(&row_cells[start_col..end_col]) {
            let inverse = cell.attrs.contains(CellAttrs::INVERSE);
            if cell.bg != Color::Default || inverse {
                let (left, top, right, bottom) = viewport.cell_bounds(row, col);

                let color = if inverse {
                    palette.resolve(cell.fg)
                } else {
                    palette.resolve(cell.bg)
                };

                verts.extend_from_slice(&ColoredVertex::from_pixel_rect(
                    left, top, right, bottom, color, surf_w, surf_h,
                ));
            } else {
                // Default background → degenerate quad; the full-rect tint
                // quad supplies the tint exactly once.
                verts.extend(std::iter::repeat_n(ColoredVertex::default(), 6));
            }
        }
    }

    pub fn invalidate_projection(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.dirty = true;
    }

    pub fn prepare_with_dirty(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        viewport: &RenderViewport,
        tint: [f32; 4],
    ) {
        let mut verts = std::mem::take(&mut self.staging);
        self.prepare_with_dirty_and_staging(gpu, snap, dirty_ranges, viewport, tint, &mut verts);
        self.staging = verts;
    }

    pub(super) fn prepare_with_dirty_and_staging(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        viewport: &RenderViewport,
        tint: [f32; 4],
        staging: &mut Vec<ColoredInstance>,
    ) {
        let is_srgb_premul_bg = gpu.format().is_srgb() && viewport.rounded_clip.is_some();
        self.viewport_uniform.sync_uniform(
            gpu,
            gpu::ViewportUniform::from_viewport_ext(
                viewport,
                0,
                0,
                0,
                is_srgb_premul_bg,
                gpu.format().is_srgb(),
            ),
        );
        let resized = snap.rows != self.rows || snap.cols != self.cols;
        let metrics_key = cell_metrics_key(viewport);
        let metrics_changed = metrics_key != self.last_cell_metrics;
        let alloc_size_changed = viewport.allocation_size != self.last_allocation_size;
        let tint_changed = tint != self.tint;
        if tint_changed {
            self.tint = tint;
        }
        let full_rebuild = resized || self.dirty || metrics_changed;
        let full_rect_dirty = full_rebuild || alloc_size_changed || tint_changed;

        if full_rebuild {
            tracing::trace!("rebuilding background RLE spans (full)");
            self.rebuild_all_spans(gpu, snap, viewport, staging);
            self.dirty = false;
            return;
        }

        if dirty_ranges.is_empty() {
            if full_rect_dirty {
                let full_rect = self.full_rect_instance(viewport);
                gpu.write_buffer(&self.instance_buffer, 0, bytemuck::bytes_of(&full_rect));
                self.last_allocation_size = viewport.allocation_size;
            }
            return;
        }

        let dirty_rows: Vec<usize> = dirty_ranges
            .iter()
            .filter(|r| r.row < snap.rows && r.start_col < r.end_col)
            .map(|r| r.row)
            .collect();
        self.prepare_dirty_rows(gpu, snap, dirty_rows, viewport, full_rect_dirty, staging);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_scrolled_with_staging(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        delta: i64,
        dirty_rows: &[usize],
        viewport: &RenderViewport,
        tint: [f32; 4],
        staging: &mut Vec<ColoredInstance>,
    ) {
        if snap.rows != self.rows
            || snap.cols != self.cols
            || cell_metrics_key(viewport) != self.last_cell_metrics
            || self.dirty
        {
            self.prepare_with_dirty_and_staging(gpu, snap, &[], viewport, tint, staging);
            return;
        }
        let is_srgb_premul_bg = gpu.format().is_srgb() && viewport.rounded_clip.is_some();
        self.viewport_uniform.sync_uniform(
            gpu,
            gpu::ViewportUniform::from_viewport_ext(
                viewport,
                0,
                0,
                0,
                is_srgb_premul_bg,
                gpu.format().is_srgb(),
            ),
        );
        let alloc_size_changed = viewport.allocation_size != self.last_allocation_size;
        let tint_changed = tint != self.tint;
        if tint_changed {
            self.tint = tint;
        }
        let full_rect_dirty = alloc_size_changed || tint_changed;
        let dy = -(delta as f32) * viewport.line_height;
        let k = delta.unsigned_abs() as usize;
        let rows = self.row_spans.len();
        let had_spans = self.non_default_span_count > 0;
        if k > 0 && k < rows {
            if delta > 0 {
                self.row_spans.rotate_left(k);
                for spans in &mut self.row_spans[rows - k..rows] {
                    spans.clear();
                }
            } else {
                self.row_spans.rotate_right(k);
                for spans in &mut self.row_spans[..k] {
                    spans.clear();
                }
            }
            for spans in &mut self.row_spans {
                for inst in spans.iter_mut() {
                    inst.rect[1] += dy;
                    inst.rect[3] += dy;
                }
            }
            let any_surviving_spans = self.row_spans.iter().any(|s| !s.is_empty());
            if any_surviving_spans || had_spans {
                // Any surviving non-default span shifted Y; rebuild offsets & upload once.
                for &row in dirty_rows {
                    if row < snap.rows {
                        staging.clear();
                        Self::build_row_rle_spans(row, snap, viewport, &self.palette, staging);
                        self.row_spans[row].clear();
                        self.row_spans[row].extend_from_slice(staging);
                    }
                }
                let mut offset = 0usize;
                for row in 0..self.row_spans.len() {
                    self.row_offsets[row] = offset;
                    offset += self.row_spans[row].len();
                }
                self.non_default_span_count = offset;
                self.pack_and_upload_all(gpu, viewport, staging);
                self.last_allocation_size = viewport.allocation_size;
                self.dirty = false;
                return;
            }
        }
        // Fast path when all surviving rows have default background (common shell scroll).
        self.prepare_dirty_rows(
            gpu,
            snap,
            dirty_rows.to_vec(),
            viewport,
            full_rect_dirty,
            staging,
        );
    }

    fn prepare_dirty_rows(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        mut dirty_rows: Vec<usize>,
        viewport: &RenderViewport,
        full_rect_dirty: bool,
        staging: &mut Vec<ColoredInstance>,
    ) {
        dirty_rows.sort_unstable();
        dirty_rows.dedup();

        let mut any_changed = false;
        let mut any_len_changed = false;
        let mut changed_rows: Vec<usize> = Vec::new();
        for &row in &dirty_rows {
            staging.clear();
            Self::build_row_rle_spans(row, snap, viewport, &self.palette, staging);
            let old = &mut self.row_spans[row];
            if old.as_slice() != staging.as_slice() {
                any_changed = true;
                if old.len() != staging.len() {
                    any_len_changed = true;
                }
                old.clear();
                old.extend_from_slice(staging);
                changed_rows.push(row);
            }
        }

        if any_len_changed {
            let mut offset = 0usize;
            for row in 0..self.row_spans.len() {
                self.row_offsets[row] = offset;
                offset += self.row_spans[row].len();
            }
            self.non_default_span_count = offset;
            self.pack_and_upload_all(gpu, viewport, staging);
            self.last_allocation_size = viewport.allocation_size;
        } else {
            if full_rect_dirty {
                let full_rect = self.full_rect_instance(viewport);
                gpu.write_buffer(&self.instance_buffer, 0, bytemuck::bytes_of(&full_rect));
                self.last_allocation_size = viewport.allocation_size;
            }
            if any_changed {
                let stride = std::mem::size_of::<ColoredInstance>();
                for row in changed_rows {
                    let spans = &self.row_spans[row];
                    if !spans.is_empty() {
                        let byte_offset = ((1 + self.row_offsets[row]) * stride) as u64;
                        gpu.write_buffer(
                            &self.instance_buffer,
                            byte_offset,
                            bytemuck::cast_slice(spans),
                        );
                    }
                }
            }
        }
        self.dirty = false;
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
        tint: [f32; 4],
    ) {
        if let Some(snap) = snap {
            self.prepare_with_dirty(gpu, snap, &snap.dirty_ranges, viewport, tint);
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.drawn_instances == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, self.viewport_uniform.bind_group(), &[]);
        pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
        pass.draw(0..4, 0..self.drawn_instances);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;

    #[test]
    fn inverse_default_background_fills_with_default_foreground() {
        let mut terminal = Terminal::new_headless(2, 3);
        terminal.put_str("\x1b[7mX\x1b[0m  ");
        let screen = terminal.screen();
        let cell = screen.cell(0, 0);
        assert!(
            cell.attrs.contains(CellAttrs::INVERSE),
            "cell should have INVERSE attr"
        );
        assert_eq!(cell.fg, Color::Default);
        assert_eq!(cell.bg, Color::Default);

        let snap = screen.terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);
        let verts = Background::build_background_row_vertices(0, &snap, &viewport);

        let expected = Color::Default.to_rgba();
        assert_eq!(
            verts[0].color, expected,
            "inverse default-default bg rect uses default foreground"
        );
    }

    #[test]
    fn default_background_cell_skips_fill() {
        let mut terminal = Terminal::new_headless(2, 3);
        terminal.put_str("X  ");
        let snap = terminal.screen().terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);
        let verts = Background::build_background_row_vertices(0, &snap, &viewport);

        // Every cell in this row has a default background; all 3×6 vertices
        // must stay degenerate. Only the full-rect quad paints the tint, and
        // painting default cells here too would double-apply it.
        assert_eq!(verts.len(), 18, "three cells × six vertices");
        for vert in &verts {
            assert_eq!(
                vert.position,
                [0.0, 0.0],
                "default bg cell should stay degenerate; the full-rect quad supplies the tint"
            );
            assert_eq!(
                vert.color,
                [0.0, 0.0, 0.0, 0.0],
                "default bg cell should stay degenerate; the full-rect quad supplies the tint"
            );
        }
    }

    #[test]
    fn should_emit_colored_quad_only_for_non_default_cell_in_mixed_row() {
        // Arrange — cell 0 gets a named red background; cells 1–2 stay default.
        let mut terminal = Terminal::new_headless(1, 3);
        terminal.put_str("\x1b[41mA\x1b[0mB");
        let snap = terminal.screen().terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);

        // Act
        let verts = Background::build_background_range_vertices(
            0,
            0,
            3,
            &snap,
            &viewport,
            &Palette::default(),
        );

        // Assert — the non-default cell emits one positioned, colored quad.
        assert_eq!(verts.len(), 18, "three cells × six vertices");
        let red = Color::Named(1).to_rgba();
        for vert in &verts[..6] {
            assert_eq!(vert.color, red, "non-default cell quad uses its bg color");
            assert_ne!(
                vert.position,
                [0.0, 0.0],
                "non-default cell quad must be positioned"
            );
        }

        // Assert — default neighbors stay degenerate; no per-cell tint is
        // applied, so the translucent full-rect tint is never doubled.
        for vert in &verts[6..] {
            assert_eq!(
                vert.position,
                [0.0, 0.0],
                "default cell must stay degenerate"
            );
            assert_eq!(
                vert.color,
                [0.0, 0.0, 0.0, 0.0],
                "default cell must not be tinted per-cell"
            );
        }
    }

    #[test]
    fn injected_palette_controls_ansi_background_vertices() {
        let mut terminal = Terminal::new_headless(1, 1);
        terminal.put_str("\x1b[41mX");
        let snap = terminal.screen().terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);
        let mut palette = Palette::default();
        palette.normal[1] = harbor_config::Rgba::from_rgb8(1, 2, 3);

        let verts =
            Background::build_background_row_vertices_with_palette(0, &snap, &viewport, &palette);

        assert_eq!(verts[0].color, palette.normal[1].components());
    }

    fn assert_close(actual: [f32; 2], expected: [f32; 2], message: &str) {
        assert!(
            (actual[0] - expected[0]).abs() < 1e-5 && (actual[1] - expected[1]).abs() < 1e-5,
            "{message}: actual {actual:?} != expected {expected:?}"
        );
    }

    #[test]
    fn full_rect_vertices_cover_whole_allocation_with_tint() {
        let viewport = RenderViewport::with_surface(10.0, 20.0, (100, 80), (800, 600));
        let tint = [0.36, 0.20, 0.08, 0.25];

        let verts = Background::build_full_rect_vertices(&viewport, tint);

        for vert in &verts {
            assert_eq!(vert.color, tint, "full-rect quad uses the tint");
        }
        // Allocation 100×80 in a 800×600 surface: spans NDC x [-1.0, -0.75]
        // and NDC y [0.7333, 1.0] (screen y-down → NDC y-up).
        assert_close(verts[0].position, [-1.0, 1.0], "top-left");
        assert_close(verts[1].position, [-1.0, 0.7333334], "bottom-left");
        assert_close(verts[2].position, [-0.75, 0.7333334], "bottom-right");
        assert_close(verts[3].position, [-1.0, 1.0], "top-left duplicate");
        assert_close(
            verts[4].position,
            [-0.75, 0.7333334],
            "bottom-right duplicate",
        );
        assert_close(verts[5].position, [-0.75, 1.0], "top-right");
    }

    #[test]
    fn full_rect_vertices_offset_to_allocation_origin_within_surface() {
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
        let tint = [0.36, 0.20, 0.08, 0.25];

        let verts = Background::build_full_rect_vertices(&viewport, tint);

        for vert in &verts {
            assert_eq!(vert.color, tint, "full-rect quad uses the tint");
        }
        // Origin (50, 30), size 200×100 → spans (50,30)..(250,130) in NDC.
        assert_close(verts[0].position, [-0.875, 0.9], "top-left");
        assert_close(verts[1].position, [-0.875, 0.5666667], "bottom-left");
        assert_close(verts[2].position, [-0.375, 0.5666667], "bottom-right");
        assert_close(verts[5].position, [-0.375, 0.9], "top-right");
    }

    #[test]
    fn full_rect_covers_padding_and_margin_beyond_last_grid_cell() {
        let viewport = RenderViewport::with_surface(10.0, 20.0, (100, 80), (800, 600));
        let tint = [0.36, 0.20, 0.08, 0.25];
        let grid = viewport.compute_grid_size();

        let verts = Background::build_full_rect_vertices(&viewport, tint);

        // Grid is 6×2 (allocation 100×80 minus 16px padding per edge); the
        // full rect must extend past the last cell on both axes.
        let (_, _, last_cell_right, last_cell_bottom) =
            viewport.cell_bounds(grid.rows - 1, grid.cols - 1);
        let (surf_w, surf_h) = viewport.surface_dimensions();
        let cell_right_ndc = last_cell_right / surf_w * 2.0 - 1.0;
        let cell_bottom_ndc = 1.0 - last_cell_bottom / surf_h * 2.0;
        assert!(
            verts[2].position[0] > cell_right_ndc,
            "full rect right edge ({}) must exceed last cell right ({})",
            verts[2].position[0],
            cell_right_ndc
        );
        assert!(
            verts[2].position[1] < cell_bottom_ndc,
            "full rect bottom edge ({}) must exceed last cell bottom ({})",
            verts[2].position[1],
            cell_bottom_ndc
        );
        assert!(
            verts[2].position[0] > verts[0].position[0]
                && verts[1].position[1] < verts[0].position[1],
            "full rect must have positive extent on both axes"
        );
    }

    #[test]
    fn inverse_background_rect_uses_fg_color() {
        let mut terminal = Terminal::new_headless(2, 3);
        terminal.put_str("\x1b[7;31mX\x1b[0m  ");
        let screen = terminal.screen();
        let cell = screen.cell(0, 0);
        assert!(
            cell.attrs.contains(CellAttrs::INVERSE),
            "cell should have INVERSE attr"
        );
        assert_eq!(cell.fg, Color::Named(1), "fg should be red (ANSI 31)");

        let snap = screen.terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);
        let verts = Background::build_background_row_vertices(0, &snap, &viewport);

        let expected = Color::Named(1).to_rgba();
        assert_eq!(verts[0].color, expected, "inverse bg rect uses fg color");
    }

    #[test]
    fn inverse_named_bg_default_fg_rect_uses_default_foreground() {
        let mut terminal = Terminal::new_headless(2, 3);
        terminal.put_str("\x1b[41;7mX\x1b[0m  ");
        let screen = terminal.screen();
        let cell = screen.cell(0, 0);
        assert!(
            cell.attrs.contains(CellAttrs::INVERSE),
            "cell should have INVERSE attr"
        );
        assert_eq!(cell.fg, Color::Default);
        assert_eq!(cell.bg, Color::Named(1), "bg should be red (ANSI 41)");

        let snap = screen.terminal_snapshot();
        let viewport = RenderViewport::new(10.0, 20.0);
        let verts = Background::build_background_row_vertices(0, &snap, &viewport);

        let expected = Color::Default.to_rgba();
        assert_eq!(
            verts[0].color, expected,
            "inverse named-default bg rect uses default foreground"
        );
    }

    #[test]
    fn rle_spans_merge_adjacent_same_color_and_skip_default_cells() {
        let mut terminal = Terminal::new_headless(2, 8);
        // Row 0: 3 red cells, 1 default cell, 2 blue cells, 2 default cells => 2 spans.
        terminal.put_str("\x1b[41mAAA\x1b[0m \x1b[44mBB\x1b[0m  ");
        // Row 1: all default => 0 spans.
        let snap = terminal.screen().terminal_snapshot();
        let viewport = RenderViewport::with_surface(10.0, 20.0, (200, 100), (400, 200));
        let mut out = Vec::new();
        let palette = Palette::default();

        Background::build_row_rle_spans(0, &snap, &viewport, &palette, &mut out);
        assert_eq!(out.len(), 2, "3 red + 2 blue merge into 2 spans");
        assert!((out[0].rect[2] - out[0].rect[0] - 30.0).abs() < 1e-4);
        assert!((out[1].rect[2] - out[1].rect[0] - 20.0).abs() < 1e-4);
        assert_eq!(out[0].color, gpu::pack_unorm8x4(Color::Named(1).to_rgba()));
        assert_eq!(out[1].color, gpu::pack_unorm8x4(Color::Named(4).to_rgba()));

        Background::build_row_rle_spans(1, &snap, &viewport, &palette, &mut out);
        assert!(out.is_empty(), "default row emits 0 spans");
    }
}
