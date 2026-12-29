use super::shared::SharedTerminalRenderResources;
use crate::model::{Cell, TerminalSnapshot, is_selector};
use harbor_config::Palette;

use anyhow::Result;

use super::gpu::{
    self, TerminalGpuAccess, TexturedInstance, TexturedVertex, UploadMode, VertexBuffer,
};
use crate::input::Preedit;
use crate::render::{RenderViewport, layout_preedit};
use crate::snapshot::{CellAttrs, Color, DirtyRange};
#[cfg(test)]
use harbor_config::BACKGROUND;
use harbor_text::{FontBook, GlyphAtlas, TextMetrics};

#[path = "text_overlay.rs"]
mod overlay;
use super::sequence::{SequenceDamage, SequenceView};
use overlay::{CellOverlays, ImeOverlay, OverlayDamage, OverlayView};

const SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) color: vec4<f32>,
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tex_coords: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
}
@group(0) @binding(0) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(1) var glyph_sampler: sampler;
fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}
@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.tex_coords = in.tex_coords;
    out.color = in.color;
    return out;
}
@vertex
fn vs_main_srgb(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.tex_coords = in.tex_coords;
    out.color = vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a);
    return out;
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    var raw_alpha = textureSample(glyph_atlas, glyph_sampler, in.tex_coords).r;
    if vp.flags.w != 0u && raw_alpha > 0.0 && raw_alpha < 1.0 {
        let fg_luma = dot(in.color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let perceptual_luma = pow(clamp(fg_luma, 0.0, 1.0), 1.0 / 2.2);
        let gamma = mix(0.78, 1.12, perceptual_luma);
        raw_alpha = pow(raw_alpha, gamma);
    }
    let alpha = raw_alpha * clip_alpha;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;

/// Computes glyph color using the built-in palette.
#[cfg(test)]
pub fn glyph_color(fg: Color, bg: Color, attrs: CellAttrs) -> [f32; 4] {
    glyph_color_with_palette(&Palette::default(), fg, bg, attrs)
}

/// Computes glyph color using an injected startup palette.
pub fn glyph_color_with_palette(
    palette: &Palette,
    fg: Color,
    bg: Color,
    attrs: CellAttrs,
) -> [f32; 4] {
    let mut color = if attrs.contains(CellAttrs::INVERSE) {
        if bg == Color::Default {
            let [red, green, blue, _] = palette.background.components();
            [red, green, blue, 1.0]
        } else {
            palette.resolve(bg)
        }
    } else {
        palette.resolve(fg)
    };
    if attrs.contains(CellAttrs::DIM) {
        color[3] *= 0.65;
    }
    color
}

const MIN_SELECTION_CONTRAST: f32 = 2.5;

fn srgb_channel_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_to_linear_rgb(rgba: [f32; 4]) -> [f32; 3] {
    [
        srgb_channel_to_linear(rgba[0]),
        srgb_channel_to_linear(rgba[1]),
        srgb_channel_to_linear(rgba[2]),
    ]
}

fn linear_relative_luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn contrast_ratio(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

fn opaque_rgb(rgba: [f32; 4]) -> [f32; 4] {
    [rgba[0], rgba[1], rgba[2], 1.0]
}

/// Computes the effective monochrome foreground color for a cell, applying
/// `palette.selection_foreground` or automatic contrast protection when `selected`.
pub(super) fn effective_glyph_color(
    palette: &Palette,
    fg: Color,
    bg: Color,
    attrs: CellAttrs,
    selected: bool,
) -> [f32; 4] {
    let orig_fg = glyph_color_with_palette(palette, fg, bg, attrs);
    if !selected {
        return orig_fg;
    }
    if let Some(sel_fg) = palette.selection_foreground {
        return sel_fg.components();
    }
    let cell_bg = if attrs.contains(CellAttrs::INVERSE) {
        palette.resolve(fg)
    } else if bg != Color::Default {
        palette.resolve(bg)
    } else {
        palette.background.components()
    };
    let cell_bg_lin = srgb_to_linear_rgb(cell_bg);
    let sel = palette.selection.components();
    let sel_lin = srgb_to_linear_rgb(sel);
    let sel_alpha = sel[3].clamp(0.0, 1.0);
    let blended_lin = [
        sel_lin[0] * sel_alpha + cell_bg_lin[0] * (1.0 - sel_alpha),
        sel_lin[1] * sel_alpha + cell_bg_lin[1] * (1.0 - sel_alpha),
        sel_lin[2] * sel_alpha + cell_bg_lin[2] * (1.0 - sel_alpha),
    ];
    let bg_lum = linear_relative_luminance(blended_lin);
    let orig_lum = linear_relative_luminance(srgb_to_linear_rgb(orig_fg));
    if contrast_ratio(orig_lum, bg_lum) >= MIN_SELECTION_CONTRAST {
        return orig_fg;
    }
    let fg_candidate = opaque_rgb(palette.foreground.components());
    let bg_candidate = opaque_rgb(palette.background.components());
    let fg_contrast = contrast_ratio(
        linear_relative_luminance(srgb_to_linear_rgb(fg_candidate)),
        bg_lum,
    );
    let bg_contrast = contrast_ratio(
        linear_relative_luminance(srgb_to_linear_rgb(bg_candidate)),
        bg_lum,
    );
    if bg_contrast > fg_contrast {
        bg_candidate
    } else {
        fg_candidate
    }
}

// ── GPU glyph atlas ───────────────────────────────────────────────────────

/// GPU-side glyph atlas: texture, sampler, and bind group.
pub(super) struct GpuGlyphAtlas {
    inner: gpu::AtlasTexture,
}

impl GpuGlyphAtlas {
    pub(super) fn new(
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        atlas: &GlyphAtlas,
    ) -> Self {
        let side = atlas.side();
        let inner = gpu::AtlasTexture::new(
            device,
            bind_group_layout.clone(),
            wgpu::TextureFormat::R8Unorm,
            wgpu::FilterMode::Nearest,
            "glyph atlas",
            side,
        );
        Self { inner }
    }

    pub(super) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.inner.bind_group
    }

    pub(super) fn sync_grow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        side: u32,
        uploads: &[harbor_text::GlyphUpload],
    ) {
        self.inner.grow_side(device, queue, side);
        self.upload_tiles(queue, uploads);
    }

    pub(super) fn sync_repack(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        side: u32,
        uploads: &[harbor_text::GlyphUpload],
    ) {
        // Recreate a zero-initialized texture so evicted glyph regions are cleared.
        self.inner.reset_side(device, side);
        self.upload_tiles(queue, uploads);
    }

    fn upload_tiles(&self, queue: &wgpu::Queue, uploads: &[harbor_text::GlyphUpload]) {
        for glyph in uploads {
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            self.inner.write_rect(
                queue,
                [glyph.atlas_x, glyph.atlas_y],
                [glyph.width, glyph.height],
                glyph.width,
                &glyph.pixels,
            );
        }
    }
}

// ── TextLayer ────────────────────────────────────────────────────────────────

// Whole emoji units use SequenceLayer; ordinary text and bounded leading-glyph
// fallback retain the scalar R8 atlas. Model source/assigned width stay authoritative.

/// Suffix scalars painted as overlays and therefore needed in the scalar atlas.
fn suffix_paint_chars(suffix: &str) -> impl Iterator<Item = char> + '_ {
    suffix.chars().filter(|&ch| {
        ch != '\u{200d}'
            && !is_selector(ch)
            && unicode_width::UnicodeWidthChar::width(ch) == Some(0)
    })
}

/// Scalars needed by both the initial atlas and incremental dirty uploads.
/// Borrow suffixes and yield directly into the collector without per-cell allocation.
fn paint_chars(cell: &Cell) -> impl Iterator<Item = char> + '_ {
    std::iter::once(cell)
        .filter(|cell| !cell.wide_continuation && !cell.attrs.contains(CellAttrs::CONCEAL))
        .flat_map(|cell| {
            [
                cell.isolated_mark.then_some('\u{25cc}'),
                (cell.ch != ' ' && !super::box_drawing::is_procedural(cell.ch)).then_some(cell.ch),
            ]
            .into_iter()
            .flatten()
            .chain(suffix_paint_chars(cell.suffix()))
        })
}

/// Diagnostic resource counters; never part of the retained terminal model.
#[derive(Clone, Copy, Debug)]
pub struct PresentationStats {
    pub native: harbor_text::SequenceCacheStats,
    pub cached_requests: usize,
    pub cached_pixel_bytes: usize,
    pub color_atlas_bytes: usize,
    pub color_atlas_revision: u64,
}

/// Text rendering: shared glyph atlas + per-pane vertex buffer for every grid cell.
pub struct Text {
    shared: SharedTerminalRenderResources,
    metrics: TextMetrics,
    last_scalar_revision: u64,
    last_font_revision: u64,
    instance_buffer: wgpu::Buffer,
    viewport_uniform: gpu::ViewportUniformBuffer,
    cell_non_empty: Vec<bool>,
    row_glyph_counts: Vec<u16>,
    last_cell_metrics: (u32, u32, u32),
    cell_overlays: CellOverlays,
    ime_overlay: ImeOverlay,
    preedit_spans: Vec<crate::layout::PreeditSpan>,
    combined_damage: Vec<DirtyRange>,
    dirty: bool,
    rows: usize,
    cols: usize,
    ring_head: usize,
    prev_cells: Option<crate::snapshot::SnapshotCells>,
    prev_view_start: u64,
    prev_is_alt: bool,
    prev_selection: Option<super::selection::VisibleSelection>,
    palette: Palette,
    selection: Option<super::selection::VisibleSelection>,
    pub(super) sequences: super::sequence::SequenceLayer,
    pub(super) raster_scale: f32,
}

impl Text {
    pub fn presentation_stats(&self) -> PresentationStats {
        let state = self.shared.inner.borrow();
        let shared_color = self.sequences.color.borrow();
        let atlas = &shared_color.atlas;
        PresentationStats {
            native: state.fonts.sequence_cache_stats(),
            cached_requests: atlas.entries.len(),
            cached_pixel_bytes: atlas
                .entries
                .values()
                .filter_map(|e| e.tile.as_ref())
                .map(|t| t.rgba.len())
                .sum(),
            color_atlas_bytes: 0,
            color_atlas_revision: atlas.revision,
        }
    }

    #[cfg(test)]
    pub(crate) fn active_row_bands(&self) -> Vec<(usize, usize)> {
        compute_active_row_bands(&self.row_glyph_counts)
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Apply CPU atlas changes to the GPU atlas / vertex dirty state.
    fn apply_rasterize_result_with(
        dirty: &mut bool,
        gpu: TerminalGpuAccess<'_>,
        atlas: &GlyphAtlas,
        gpu_atlas: &mut GpuGlyphAtlas,
        result: harbor_text::RasterizeResult,
    ) {
        match atlas_gpu_sync(&result) {
            AtlasGpuSync::None => {}
            AtlasGpuSync::Incremental => {
                gpu_atlas.upload_tiles(gpu.queue(), &result.uploads);
            }
            AtlasGpuSync::FullWithVertexRebuild => {
                if result.grew_from.is_some() {
                    gpu_atlas.sync_grow(gpu.device(), gpu.queue(), atlas.side(), &result.uploads);
                } else {
                    gpu_atlas.sync_repack(gpu.device(), gpu.queue(), atlas.side(), &result.uploads);
                }
                *dirty = true;
            }
        }
    }

    /// Font metrics (cell dimensions, ascent, etc.).
    pub fn metrics(&self) -> &TextMetrics {
        &self.metrics
    }

    /// Creates the text pipeline, rasterises all unique characters on the initial
    /// screen snapshot, and uploads vertex data for every cell.
    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
        metrics: TextMetrics,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: Palette,
    ) -> Result<Self> {
        Self::new_at_scale(gpu, fonts, metrics, snap, viewport, palette, 1.0)
    }

    pub(super) fn new_at_scale(
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
        metrics: TextMetrics,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: Palette,
        raster_scale: f32,
    ) -> Result<Self> {
        let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics)?;
        Self::new_with_shared(gpu, shared, snap, viewport, palette, raster_scale)
    }

    pub(super) fn new_with_shared(
        gpu: TerminalGpuAccess<'_>,
        shared: SharedTerminalRenderResources,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: Palette,
        raster_scale: f32,
    ) -> Result<Self> {
        let rows = snap.rows;
        let cols = snap.cols;
        let max_instances = rows
            .checked_mul(cols)
            .expect("text instance count overflow");
        let instance_buffer =
            gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), max_instances);

        let (metrics, last_font_revision, sequences, viewport_uniform) = {
            let state = shared.inner.borrow();
            let sequences = super::sequence::SequenceLayer::new_shared(
                std::rc::Rc::clone(&state.color),
                std::sync::Arc::clone(&state.colored_quad_pipeline),
            );
            let viewport_uniform = gpu::ViewportUniformBuffer::new(
                gpu.device(),
                &state.viewport_bind_group_layout,
                gpu::ViewportUniform::from_viewport_ext(
                    viewport,
                    rows as u32,
                    cols as u32,
                    0,
                    false,
                    gpu.format().is_srgb(),
                ),
            );
            (
                state.metrics,
                state.font_revision,
                sequences,
                viewport_uniform,
            )
        };

        let mut layer = Self {
            shared,
            metrics,
            last_scalar_revision: 0,
            last_font_revision,
            cell_overlays: CellOverlays::default(),
            ime_overlay: ImeOverlay::default(),
            preedit_spans: Vec::new(),
            instance_buffer,
            viewport_uniform,
            cell_non_empty: vec![false; max_instances],
            row_glyph_counts: vec![0; rows],
            last_cell_metrics: (
                viewport.cell_width.to_bits(),
                viewport.line_height.to_bits(),
                viewport.padding.to_bits(),
            ),
            combined_damage: Vec::new(),
            dirty: true,
            rows,
            cols,
            ring_head: 0,
            prev_cells: Some(snap.cells.clone()),
            prev_view_start: snap.view_start_generation(),
            prev_is_alt: snap.is_alt,
            prev_selection: None,
            palette,
            selection: None,
            sequences,
            raster_scale,
        };

        let all_chars = Self::collect_all_chars(snap);
        let mut state_ref = layer.shared.inner.borrow_mut();
        let state = &mut *state_ref;
        let result = state.scalar_atlas.rasterize_new(&state.fonts, &all_chars);
        Self::apply_rasterize_result_with(
            &mut layer.dirty,
            gpu,
            &state.scalar_atlas,
            &mut state.scalar_gpu,
            result,
        );
        layer.last_scalar_revision = state.scalar_atlas.revision();

        layer.sequences.prepare_with_dirty(
            gpu,
            SequenceView {
                fonts: &state.fonts,
                scalar: &state.scalar_atlas,
                snap,
                viewport,
                palette: &layer.palette,
                scale: layer.raster_scale,
            },
            SequenceDamage {
                dirty: &[],
                preedit_spans: &[],
                force_full: true,
                scalar_changed: true,
            },
        );
        let instances = &mut state.textured_instance_staging;
        instances.clear();
        layer.row_glyph_counts.fill(0);
        let text_ctx = TextPassContext {
            metrics: &layer.metrics,
            palette: &layer.palette,
            selection: layer.selection,
            sequences: &layer.sequences,
            preedit_spans: &[],
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        Self::append_all_instances_with_atlas(
            &text_ctx,
            instances,
            &mut layer.cell_non_empty,
            &mut layer.row_glyph_counts,
        );
        gpu.write_buffer(&layer.instance_buffer, 0, bytemuck::cast_slice(instances));
        layer.dirty = false;
        layer.cell_overlays.prepare(
            gpu,
            snap,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &layer.metrics,
                palette: &layer.palette,
                viewport,
            },
            OverlayDamage {
                suppressed: layer.sequences.suppressed_cells(),
                preedit_spans: &[],
                dirty: &[],
                force_full: true,
            },
        );
        drop(state_ref);

        Ok(layer)
    }

    pub(super) fn sync_shared_fonts(&mut self) {
        let state = self.shared.inner.borrow();
        if self.last_font_revision != state.font_revision {
            self.metrics = state.metrics;
            self.last_font_revision = state.font_revision;
            self.dirty = true;
        }
    }

    pub(crate) fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.dirty = true;
    }

    pub(super) fn set_selection(&mut self, selection: Option<super::selection::VisibleSelection>) {
        self.selection = selection;
        self.cell_overlays.set_selection(selection);
        self.sequences.set_selection(selection);
    }

    /// DPI affects sequence request identity, not the scalar physical font size.
    /// Keep scalar/native resources alive and invalidate only sequence caches;
    /// prepare_with_dirty observes the generation even with no engine damage.
    pub(super) fn sync_raster_scale(&mut self, scale: f32) {
        self.raster_scale = scale;
        self.shared.invalidate_presentations();
    }

    pub fn invalidate_projection(&mut self) {
        self.dirty = true;
    }

    fn collect_all_chars(snap: &TerminalSnapshot) -> Vec<char> {
        let mut chars: Vec<char> = snap.cells.iter().flat_map(paint_chars).collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }

    fn collect_uncached_dirty_chars_into(
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        atlas: &GlyphAtlas,
        out: &mut Vec<char>,
    ) {
        out.clear();
        for range in dirty_ranges {
            let row_cells = snap.row(range.row);
            for cell in &row_cells[range.start_col..range.end_col] {
                if cell.wide_continuation || cell.attrs.contains(CellAttrs::CONCEAL) {
                    continue;
                }
                if (0x21..=0x7e).contains(&(cell.ch as u32))
                    && cell.suffix().is_empty()
                    && !cell.isolated_mark
                {
                    if atlas.glyph_by_char(cell.ch).is_none() {
                        out.push(cell.ch);
                    }
                    continue;
                }
                out.extend(paint_chars(cell));
            }
        }
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }

    #[cfg(test)]
    fn build_range_vertices(
        &self,
        range: &DirtyRange,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Vec<TexturedVertex> {
        let state = self.shared.inner.borrow();
        let ctx = TextPassContext {
            metrics: &self.metrics,
            palette: &self.palette,
            selection: self.selection,
            sequences: &self.sequences,
            preedit_spans: &self.preedit_spans,
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        let mut instances = Vec::with_capacity(range.end_col - range.start_col);
        let mut cell_non_empty = vec![false; snap.rows * snap.cols];
        let mut row_glyph_counts = vec![0u16; snap.rows];
        Self::append_range_instances_with_atlas(
            &ctx,
            range,
            range.row,
            &mut instances,
            &mut cell_non_empty,
            &mut row_glyph_counts,
        );
        let y_shift = range.row as f32 * viewport.line_height;
        instances_to_vertices_with_y(&instances, viewport, y_shift)
    }

    fn append_range_instances_with_atlas(
        ctx: &TextPassContext<'_>,
        range: &DirtyRange,
        phys_row: usize,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        let TextPassContext {
            metrics,
            palette,
            selection,
            sequences,
            preedit_spans,
            atlas,
            snap,
            viewport,
        } = *ctx;
        let (ox, _oy) = viewport.allocation_origin;
        instances.reserve(range.end_col - range.start_col);
        let row_cells = snap.row(range.row);
        let has_tiles = sequences.has_tiles();
        let has_emojis = sequences.has_emojis();
        let display_row_base = range.row * snap.cols;
        let phys_row_base = phys_row * snap.cols;
        let mut update_occupancy = |col: usize, non_empty: bool| {
            let idx = phys_row_base + col;
            let prev = cell_non_empty[idx];
            if prev != non_empty {
                cell_non_empty[idx] = non_empty;
                if non_empty {
                    row_glyph_counts[phys_row] = row_glyph_counts[phys_row].saturating_add(1);
                } else {
                    row_glyph_counts[phys_row] = row_glyph_counts[phys_row].saturating_sub(1);
                }
            }
        };
        for (offset, cell) in row_cells[range.start_col..range.end_col].iter().enumerate() {
            let col = range.start_col + offset;
            let idx = display_row_base + col;
            let selected = selection.is_some_and(|selection| selection.contains(range.row, col));
            if (has_tiles && sequences.is_suppressed(idx))
                || crate::layout::preedit_spans_cover_cell(
                    preedit_spans,
                    range.row,
                    col,
                    cell.grid_width(),
                )
            {
                instances.push(TexturedInstance::default());
                update_occupancy(col, false);
                continue;
            }
            let is_ascii_ordinary =
                (0x21..=0x7e).contains(&(cell.ch as u32)) && cell.suffix().is_empty();
            if cell.ch != ' '
                && (is_ascii_ordinary || !super::box_drawing::is_procedural(cell.ch))
                && !cell.isolated_mark
                && !cell.wide_continuation
                && !cell.attrs.contains(CellAttrs::CONCEAL)
                && let Some(glyph) = atlas.glyph_by_char(cell.ch)
                && glyph.width > 0
                && glyph.height > 0
            {
                let (cell_x, _cell_y) = viewport.cell_pos(range.row, col);
                let local_x = cell_x - ox;
                // Row-0-relative y: GLYPH_INSTANCE_SHADER adds `display_row * line_height`
                // so scrollback / full-screen scrolling rotates `ring_head` in O(1).
                let local_y = viewport.padding;
                let baseline = local_y + metrics.ascent.ceil();
                let is_emoji = has_emojis && sequences.is_emoji_cell(idx);
                let is_icon =
                    !is_ascii_ordinary && !is_emoji && super::nerd_icons::contains(cell.ch);
                if is_emoji || is_icon {
                    let bounds = harbor_text::TileBounds {
                        left: glyph.bearing_x,
                        top: metrics.ascent.ceil() as i32 - glyph.bearing_y - glyph.height as i32,
                        width: glyph.width,
                        height: glyph.height,
                    };
                    let uv = [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom];
                    let color =
                        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected);
                    let inst = if is_icon {
                        let left = local_x + bounds.left as f32;
                        let top = local_y + bounds.top as f32;
                        Some(TexturedInstance::from_local_rect(
                            left,
                            top,
                            left + bounds.width as f32,
                            top + bounds.height as f32,
                            uv,
                            color,
                        ))
                    } else {
                        super::sequence::fitted_local_instance(
                            bounds,
                            uv,
                            [
                                local_x,
                                local_y,
                                viewport.cell_width
                                    * usize::from(cell.grid_width()).min(snap.cols - col) as f32,
                                viewport.line_height,
                            ],
                            color,
                        )
                    };
                    if let Some(inst) = inst {
                        instances.push(inst);
                        update_occupancy(col, true);
                    } else {
                        instances.push(TexturedInstance::default());
                        update_occupancy(col, false);
                    }
                    continue;
                }
                let color = effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected);
                instances.push(ordinary_glyph_instance(
                    glyph,
                    local_x,
                    baseline,
                    metrics.ascent.ceil(),
                    cell.attrs.contains(CellAttrs::ITALIC),
                    color,
                ));
                update_occupancy(col, true);
                continue;
            }
            instances.push(TexturedInstance::default());
            update_occupancy(col, false);
        }
    }

    fn append_all_instances_with_atlas(
        ctx: &TextPassContext<'_>,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        instances.reserve(ctx.snap.rows * ctx.snap.cols);
        for row in 0..ctx.snap.rows {
            Self::append_range_instances_with_atlas(
                ctx,
                &DirtyRange {
                    row,
                    start_col: 0,
                    end_col: ctx.snap.cols,
                },
                row,
                instances,
                cell_non_empty,
                row_glyph_counts,
            );
        }
    }

    #[cfg(test)]
    fn build_all_vertices(
        &self,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Vec<TexturedVertex> {
        let state = self.shared.inner.borrow();
        let ctx = TextPassContext {
            metrics: &self.metrics,
            palette: &self.palette,
            selection: self.selection,
            sequences: &self.sequences,
            preedit_spans: &self.preedit_spans,
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        let mut instances = Vec::with_capacity(snap.rows * snap.cols);
        let mut cell_non_empty = vec![false; snap.rows * snap.cols];
        let mut row_glyph_counts = vec![0u16; snap.rows];
        Self::append_all_instances_with_atlas(
            &ctx,
            &mut instances,
            &mut cell_non_empty,
            &mut row_glyph_counts,
        );
        let mut verts = Vec::with_capacity(instances.len() * 6);
        let surface = viewport.surface_dimensions();
        for (i, inst) in instances.iter().enumerate() {
            let row = if snap.cols > 0 { i / snap.cols } else { 0 };
            let origin = (
                viewport.allocation_origin.0,
                viewport.allocation_origin.1 + row as f32 * viewport.line_height,
            );
            verts.extend_from_slice(&instance_to_quad(inst, origin, surface));
        }
        verts
    }

    pub(super) fn create_pipeline(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let vs_entry = if format.is_srgb() {
            "vs_main_srgb"
        } else {
            "vs_main"
        };
        gpu::textured_pipeline_with_vs(
            device,
            format,
            bind_group_layout,
            SHADER,
            vs_entry,
            "fs_main",
            wgpu::BlendState::ALPHA_BLENDING,
            "terminal textured pipeline",
        )
    }

    /// Prepares only transient IME geometry, sharing the base glyph atlas.
    /// Cell suffix/isolated-mark overlays are retained by `prepare_with_dirty`.
    pub fn prepare_preedit(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        preedit: Option<&Preedit>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) {
        let state = self.shared.inner.borrow();
        self.ime_overlay.prepare(
            gpu,
            snap,
            preedit,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &self.metrics,
                palette: &self.palette,
                viewport,
            },
        );
    }

    pub fn prepare_with_dirty(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        viewport: &RenderViewport,
        preedit: Option<&Preedit>,
    ) {
        self.prepare_with_preedit_layout(gpu, snap, dirty_ranges, viewport, preedit, None);
    }

    pub(super) fn prepare_with_preedit_layout(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        viewport: &RenderViewport,
        preedit: Option<&Preedit>,
        preedit_layout: Option<&crate::layout::PreeditLayout>,
    ) {
        #[cfg(test)]
        {
            super::observations::reset_text();
        }
        let resized = self.sync_viewport_and_metrics(gpu, snap, viewport);
        let bytes_per_cell = std::mem::size_of::<TexturedInstance>();

        let mut state_ref = self.shared.inner.borrow_mut();
        let state = &mut *state_ref;

        let font_changed = self.last_font_revision != state.font_revision;
        if font_changed {
            self.metrics = state.metrics;
            self.last_font_revision = state.font_revision;
            self.dirty = true;
        }
        let scalar_rev_changed = self.last_scalar_revision != state.scalar_atlas.revision();
        if scalar_rev_changed {
            self.dirty = true;
        }

        // Fast scroll-ring path: when only the viewport generation shifted and
        // surviving rows share identical `Arc<[Cell]>` slices, rotate `ring_head`
        // in the GPU uniform and rasterize/upload only the newly exposed rows.
        if !resized
            && !self.dirty
            && !font_changed
            && !scalar_rev_changed
            && !snap.is_alt
            && !self.prev_is_alt
            && self.selection.is_none()
            && self.prev_selection.is_none()
            && preedit.is_none()
            && self.preedit_spans.is_empty()
            && self.sequences.is_empty()
            && self.cell_overlays.is_empty()
            && let Some(prev) = &self.prev_cells
        {
            let next_start = snap.view_start_generation();
            let delta = next_start as i64 - self.prev_view_start as i64;
            if delta != 0 && delta.unsigned_abs() < snap.rows as u64 {
                let mut scroll_dirty = Vec::new();
                for r in 0..snap.rows {
                    let old_r = r as i64 + delta;
                    let unchanged = old_r >= 0
                        && (old_r as usize) < snap.rows
                        && snap.cells.row_ptr_eq(r, prev, old_r as usize);
                    if !unchanged {
                        scroll_dirty.push(DirtyRange {
                            row: r,
                            start_col: 0,
                            end_col: snap.cols,
                        });
                    }
                }
                if scroll_dirty.len() < snap.rows / 2 {
                    let prev_ring = self.ring_head;
                    let next_ring =
                        (self.ring_head as i64 + delta).rem_euclid(self.rows as i64) as usize;
                    let scalar_changed = Self::rasterize_frame_chars(
                        &mut self.dirty,
                        &mut self.last_scalar_revision,
                        gpu,
                        state,
                        snap,
                        &scroll_dirty,
                        None,
                        false,
                        false,
                    );
                    if !self.dirty {
                        self.ring_head = next_ring;
                        self.viewport_uniform.sync_uniform(
                            gpu,
                            gpu::ViewportUniform::from_viewport_ext(
                                viewport,
                                self.rows as u32,
                                self.cols as u32,
                                self.ring_head as u32,
                                false,
                                gpu.format().is_srgb(),
                            ),
                        );
                        let extra = self.sequences.prepare_with_dirty(
                            gpu,
                            SequenceView {
                                fonts: &state.fonts,
                                scalar: &state.scalar_atlas,
                                snap,
                                viewport,
                                palette: &self.palette,
                                scale: self.raster_scale,
                            },
                            SequenceDamage {
                                dirty: &scroll_dirty,
                                preedit_spans: &[],
                                force_full: false,
                                scalar_changed,
                            },
                        );
                        if !extra.is_empty() {
                            extend_merged_dirty_ranges(&mut scroll_dirty, extra);
                        }
                        self.cell_overlays.prepare(
                            gpu,
                            snap,
                            OverlayView {
                                atlas: &state.scalar_atlas,
                                metrics: &self.metrics,
                                palette: &self.palette,
                                viewport,
                            },
                            OverlayDamage {
                                suppressed: self.sequences.suppressed_cells(),
                                preedit_spans: &[],
                                dirty: &scroll_dirty,
                                force_full: false,
                            },
                        );
                        let instances = &mut state.textured_instance_staging;
                        instances.clear();
                        let text_ctx = TextPassContext {
                            metrics: &self.metrics,
                            palette: &self.palette,
                            selection: None,
                            sequences: &self.sequences,
                            preedit_spans: &[],
                            atlas: &state.scalar_atlas,
                            snap,
                            viewport,
                        };
                        let plan = gpu::UploadPlan {
                            mode: UploadMode::Incremental,
                            dirty_range_count: scroll_dirty.len(),
                            dirty_cells: scroll_dirty.len() * snap.cols,
                            dirty_bytes: scroll_dirty.len() * snap.cols * bytes_per_cell,
                            full_bytes: snap.rows * snap.cols * bytes_per_cell,
                        };
                        Self::upload_text_instances(
                            gpu,
                            &self.instance_buffer,
                            &text_ctx,
                            instances,
                            &mut self.cell_non_empty,
                            &mut self.row_glyph_counts,
                            self.ring_head,
                            &scroll_dirty,
                            false,
                            plan,
                        );
                        self.prev_cells = Some(snap.cells.clone());
                        self.prev_view_start = next_start;
                        self.prev_is_alt = snap.is_alt;
                        self.prev_selection = None;
                        return;
                    }
                    // Atlas growth/eviction dirtied the whole layer; reset ring and rebuild full.
                    self.ring_head = prev_ring;
                }
            }
        }

        let projection_dirty = self.dirty || resized;
        let scalar_changed = Self::rasterize_frame_chars(
            &mut self.dirty,
            &mut self.last_scalar_revision,
            gpu,
            state,
            snap,
            dirty_ranges,
            preedit,
            resized || font_changed || scalar_rev_changed,
            scalar_rev_changed,
        );
        self.ime_overlay.prepare_with_layout(
            gpu,
            snap,
            preedit,
            preedit_layout,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &self.metrics,
                palette: &self.palette,
                viewport,
            },
        );
        let has_preedit_delta = Self::update_preedit_damage(
            &mut self.preedit_spans,
            &mut self.combined_damage,
            self.ime_overlay.spans(),
            snap,
            dirty_ranges,
        );
        let extra = self.sequences.prepare_with_dirty(
            gpu,
            SequenceView {
                fonts: &state.fonts,
                scalar: &state.scalar_atlas,
                snap,
                viewport,
                palette: &self.palette,
                scale: self.raster_scale,
            },
            SequenceDamage {
                dirty: if has_preedit_delta {
                    self.combined_damage.as_slice()
                } else {
                    dirty_ranges
                },
                preedit_spans: self.preedit_spans.as_slice(),
                force_full: projection_dirty,
                scalar_changed,
            },
        );
        let dirty_ranges = if Self::merge_combined_damage(
            &mut self.combined_damage,
            dirty_ranges,
            has_preedit_delta,
            extra,
        ) {
            self.combined_damage.as_slice()
        } else {
            dirty_ranges
        };
        // Observe atlas/global invalidation before ordinary text clears its dirty
        // flag or returns early. Suppression damage belongs to cell overlays too.
        self.cell_overlays.prepare(
            gpu,
            snap,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &self.metrics,
                palette: &self.palette,
                viewport,
            },
            OverlayDamage {
                suppressed: self.sequences.suppressed_cells(),
                preedit_spans: self.preedit_spans.as_slice(),
                dirty: dirty_ranges,
                force_full: resized || self.dirty,
            },
        );

        if resized {
            Self::ensure_instance_buffer_capacity(
                &mut self.instance_buffer,
                self.rows,
                self.cols,
                gpu,
                snap,
            );
        }

        let plan = gpu.upload_plan(
            snap.rows,
            snap.cols,
            bytes_per_cell,
            dirty_ranges,
            resized || self.dirty,
        );
        if !resized && plan.mode == UploadMode::None {
            self.prev_cells = Some(snap.cells.clone());
            self.prev_view_start = snap.view_start_generation();
            self.prev_is_alt = snap.is_alt;
            self.prev_selection = self.selection;
            return;
        }
        if resized || plan.mode == UploadMode::Full {
            self.ring_head = 0;
            self.viewport_uniform.sync_uniform(
                gpu,
                gpu::ViewportUniform::from_viewport_ext(
                    viewport,
                    snap.rows as u32,
                    snap.cols as u32,
                    0,
                    false,
                    gpu.format().is_srgb(),
                ),
            );
        }

        let instances = &mut state.textured_instance_staging;
        instances.clear();
        let text_ctx = TextPassContext {
            metrics: &self.metrics,
            palette: &self.palette,
            selection: self.selection,
            sequences: &self.sequences,
            preedit_spans: self.preedit_spans.as_slice(),
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        Self::upload_text_instances(
            gpu,
            &self.instance_buffer,
            &text_ctx,
            instances,
            &mut self.cell_non_empty,
            &mut self.row_glyph_counts,
            self.ring_head,
            dirty_ranges,
            resized,
            plan,
        );
        if resized && plan.mode == UploadMode::Full {
            self.rows = snap.rows;
            self.cols = snap.cols;
        }
        self.prev_cells = Some(snap.cells.clone());
        self.prev_view_start = snap.view_start_generation();
        self.prev_is_alt = snap.is_alt;
        self.prev_selection = self.selection;
        self.dirty = false;
    }

    fn sync_viewport_and_metrics(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> bool {
        self.viewport_uniform.sync_uniform(
            gpu,
            gpu::ViewportUniform::from_viewport_ext(
                viewport,
                snap.rows as u32,
                snap.cols as u32,
                self.ring_head as u32,
                false,
                gpu.format().is_srgb(),
            ),
        );
        let metrics_key = (
            viewport.cell_width.to_bits(),
            viewport.line_height.to_bits(),
            viewport.padding.to_bits(),
        );
        if metrics_key != self.last_cell_metrics {
            self.last_cell_metrics = metrics_key;
            self.dirty = true;
        }
        let resized = snap.rows != self.rows || snap.cols != self.cols;
        if resized {
            self.combined_damage = Vec::new();
        }
        resized
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterize_frame_chars(
        dirty: &mut bool,
        last_scalar_revision: &mut u64,
        gpu: TerminalGpuAccess<'_>,
        state: &mut super::shared::SharedRenderState,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        preedit: Option<&Preedit>,
        full_scan: bool,
        scalar_rev_changed: bool,
    ) -> bool {
        let requested = &mut state.requested_chars;
        requested.clear();
        if full_scan {
            *requested = Self::collect_all_chars(snap);
        } else {
            Self::collect_uncached_dirty_chars_into(
                snap,
                dirty_ranges,
                &state.scalar_atlas,
                requested,
            );
        }
        if let Some(preedit) = preedit {
            requested.extend(preedit.text.chars());
        }
        let result = state
            .scalar_atlas
            .rasterize_new_with_active(&state.fonts, requested, || {
                // Only pressure recovery needs the whole unchanged projection.
                let mut active = Self::collect_all_chars(snap);
                if let Some(preedit) = preedit {
                    active.extend(preedit.text.chars());
                }
                active
            });
        let scalar_changed = scalar_rev_changed || result.evicted || !result.new_keys.is_empty();
        Self::apply_rasterize_result_with(
            dirty,
            gpu,
            &state.scalar_atlas,
            &mut state.scalar_gpu,
            result,
        );
        *last_scalar_revision = state.scalar_atlas.revision();
        scalar_changed
    }

    fn update_preedit_damage(
        preedit_spans: &mut Vec<crate::layout::PreeditSpan>,
        combined_damage: &mut Vec<DirtyRange>,
        next_spans: &[crate::layout::PreeditSpan],
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
    ) -> bool {
        let mut preedit_delta = Vec::new();
        if preedit_spans.as_slice() != next_spans {
            crate::layout::push_preedit_delta_dirty_ranges(
                preedit_spans,
                next_spans,
                snap.rows,
                snap.cols,
                &mut preedit_delta,
            );
            // Skip GPU buffer uploads when preedit only enters/leaves blank cells.
            preedit_delta.retain(|r| {
                snap.row(r.row)[r.start_col..r.end_col].iter().any(|cell| {
                    cell.ch != ' '
                        || cell.isolated_mark
                        || !cell.suffix().is_empty()
                        || cell.wide_continuation
                })
            });
            preedit_spans.clear();
            preedit_spans.extend_from_slice(next_spans);
        }
        let has_preedit_delta = !preedit_delta.is_empty();
        if has_preedit_delta {
            merge_dirty_ranges(combined_damage, dirty_ranges, preedit_delta);
        }
        has_preedit_delta
    }

    fn merge_combined_damage(
        combined_damage: &mut Vec<DirtyRange>,
        dirty_ranges: &[DirtyRange],
        has_preedit_delta: bool,
        extra: Vec<DirtyRange>,
    ) -> bool {
        if has_preedit_delta || !extra.is_empty() {
            if !has_preedit_delta {
                combined_damage.clear();
                combined_damage.extend_from_slice(dirty_ranges);
            }
            extend_merged_dirty_ranges(combined_damage, extra);
            true
        } else {
            false
        }
    }

    fn ensure_instance_buffer_capacity(
        instance_buffer: &mut wgpu::Buffer,
        rows: usize,
        cols: usize,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
    ) {
        tracing::trace!(rows = snap.rows, cols = snap.cols, "text layer resize");
        let new_cap = snap
            .rows
            .checked_mul(snap.cols)
            .expect("text instance count overflow");
        let old_cap = rows
            .checked_mul(cols)
            .expect("text instance count overflow");
        if new_cap > old_cap {
            let placeholder =
                gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), 0);
            let old_buffer = std::mem::replace(instance_buffer, placeholder);
            drop(old_buffer);
            *instance_buffer =
                gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), new_cap);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_text_instances(
        gpu: TerminalGpuAccess<'_>,
        instance_buffer: &wgpu::Buffer,
        text_ctx: &TextPassContext<'_>,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut Vec<bool>,
        row_glyph_counts: &mut Vec<u16>,
        ring_head: usize,
        dirty_ranges: &[DirtyRange],
        resized: bool,
        plan: gpu::UploadPlan,
    ) {
        let snap = text_ctx.snap;
        if resized || plan.mode == UploadMode::Full {
            if !resized {
                tracing::trace!("rebuilding text draw batch (full)");
            }
            let total_cells = snap.rows * snap.cols;
            if cell_non_empty.len() != total_cells {
                cell_non_empty.resize(total_cells, false);
            }
            cell_non_empty.fill(false);
            if row_glyph_counts.len() != snap.rows {
                row_glyph_counts.resize(snap.rows, 0);
            }
            row_glyph_counts.fill(0);
            Self::append_all_instances_with_atlas(
                text_ctx,
                instances,
                cell_non_empty,
                row_glyph_counts,
            );
            if resized {
                debug_assert_eq!(plan.mode, UploadMode::Full);
            }
            gpu.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
            #[cfg(test)]
            {
                super::observations::record_text_upload(
                    0,
                    std::mem::size_of_val(instances.as_slice()),
                );
            }
        } else {
            tracing::trace!("rebuilding text draw batch (incremental)");
            for range in dirty_ranges {
                let phys_row = if snap.rows > 0 {
                    (ring_head + range.row) % snap.rows
                } else {
                    range.row
                };
                instances.clear();
                Self::append_range_instances_with_atlas(
                    text_ctx,
                    range,
                    phys_row,
                    instances,
                    cell_non_empty,
                    row_glyph_counts,
                );
                let offset = (phys_row * snap.cols + range.start_col)
                    * std::mem::size_of::<TexturedInstance>();
                gpu.write_buffer(
                    instance_buffer,
                    offset as u64,
                    bytemuck::cast_slice(instances),
                );
                #[cfg(test)]
                {
                    super::observations::record_text_upload(
                        offset,
                        std::mem::size_of_val(instances.as_slice()),
                    );
                }
            }
        }
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
        preedit: Option<&Preedit>,
    ) {
        if let Some(snap) = snap {
            self.prepare_with_dirty(gpu, snap, &snap.dirty_ranges, viewport, preedit);
        }
    }

    pub(super) fn draw_cells(&self, pass: &mut wgpu::RenderPass) {
        let state = self.shared.inner.borrow();
        let cols = self.cols;
        if self.rows > 0 && cols > 0 {
            pass.set_pipeline(&state.text_instance_pipeline);
            pass.set_bind_group(0, state.scalar_gpu.bind_group(), &[]);
            pass.set_bind_group(1, self.viewport_uniform.bind_group(), &[]);
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            for (start_row, end_row) in compute_active_row_bands(&self.row_glyph_counts) {
                let first = (start_row * cols) as u32;
                let end = (end_row * cols) as u32;
                pass.draw(0..4, first..end);
            }
        }
        let clip = self.viewport_uniform.bind_group();
        self.sequences.draw(pass, clip);
        pass.set_bind_group(1, clip, &[]);
        self.cell_overlays
            .draw(pass, &state.text_pipeline, state.scalar_gpu.bind_group());
    }

    pub(super) fn draw_ime(&self, pass: &mut wgpu::RenderPass) {
        let state = self.shared.inner.borrow();
        // IME remains above scalar, sequence, cell-overlay, decoration, and above-text image paint.
        self.ime_overlay.draw(
            pass,
            &state.colored_quad_pipeline,
            self.viewport_uniform.bind_group(),
            &state.text_pipeline,
            state.scalar_gpu.bind_group(),
        );
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        self.draw_cells(pass);
        self.draw_ime(pass);
    }

    #[cfg(test)]
    pub(super) fn with_scalar_atlas<R>(&self, f: impl FnOnce(&GlyphAtlas) -> R) -> R {
        f(&self.shared.inner.borrow().scalar_atlas)
    }

    #[cfg(test)]
    pub(super) fn scalar_texture(&self) -> wgpu::Texture {
        self.shared.inner.borrow().scalar_gpu.inner.texture.clone()
    }

    #[cfg(test)]
    pub(super) fn reupload_scalar_atlas_for_test(
        &self,
        gpu: TerminalGpuAccess<'_>,
        chars: &[char],
    ) {
        let mut state = self.shared.inner.borrow_mut();
        let state = &mut *state;
        let mut fresh = GlyphAtlas::new();
        let result = fresh.rasterize_new(&state.fonts, chars);
        state
            .scalar_gpu
            .sync_repack(gpu.device(), gpu.queue(), fresh.side(), &result.uploads);
    }

    #[cfg(test)]
    pub(super) fn with_color_atlas<R>(
        &self,
        f: impl FnOnce(&super::color_atlas::ColorAtlas) -> R,
    ) -> R {
        f(&self.sequences.color.borrow().atlas)
    }

    #[cfg(test)]
    pub(super) fn with_color_atlas_mut<R>(
        &mut self,
        f: impl FnOnce(&mut super::color_atlas::ColorAtlas) -> R,
    ) -> R {
        f(&mut self.sequences.color.borrow_mut().atlas)
    }

    #[cfg(test)]
    pub(super) fn with_fonts<R>(&self, f: impl FnOnce(&FontBook) -> R) -> R {
        f(&self.shared.inner.borrow().fonts)
    }

    #[cfg(test)]
    pub(super) fn shared_for_test(&self) -> SharedTerminalRenderResources {
        self.shared.clone()
    }

    #[cfg(test)]
    pub(super) fn pipeline_for_test(&self) -> std::sync::Arc<wgpu::RenderPipeline> {
        std::sync::Arc::clone(&self.shared.inner.borrow().text_pipeline)
    }

    #[cfg(test)]
    pub(super) fn apply_rasterize_result(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        result: harbor_text::RasterizeResult,
    ) {
        let mut state_ref = self.shared.inner.borrow_mut();
        let state = &mut *state_ref;
        Self::apply_rasterize_result_with(
            &mut self.dirty,
            gpu,
            &state.scalar_atlas,
            &mut state.scalar_gpu,
            result,
        );
        self.last_scalar_revision = state.scalar_atlas.revision();
    }

    #[cfg(test)]
    fn draw_text_pipeline_with_buffer(
        &self,
        pass: &mut wgpu::RenderPass,
        buffer: &wgpu::Buffer,
        vertex_count: u32,
    ) {
        let state = self.shared.inner.borrow();
        pass.set_pipeline(&state.text_pipeline);
        pass.set_bind_group(0, state.scalar_gpu.bind_group(), &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..vertex_count, 0..1);
    }

    #[cfg(test)]
    fn draw_with_custom_overlays(
        &self,
        pass: &mut wgpu::RenderPass,
        overlays: &CellOverlays,
        grid_vertices: u32,
    ) {
        let state = self.shared.inner.borrow();
        pass.set_pipeline(&state.text_instance_pipeline);
        pass.set_bind_group(0, state.scalar_gpu.bind_group(), &[]);
        pass.set_bind_group(1, self.viewport_uniform.bind_group(), &[]);
        pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
        pass.draw(0..4, 0..(grid_vertices / 6));
        let clip = self.viewport_uniform.bind_group();
        self.sequences.draw(pass, clip);
        pass.set_bind_group(1, clip, &[]);
        overlays.draw(pass, &state.text_pipeline, state.scalar_gpu.bind_group());
    }
}

/// Position and bounds shared by all extra glyphs painted over one grid cell.
struct OverlayCell {
    x: f32,
    baseline: f32,
    color: [f32; 4],
    surface: (f32, f32),
    width: u8,
}

/// Appends one actual atlas glyph quad at the originating grid cell.
fn append_overlay_glyph(
    atlas: &GlyphAtlas,
    metrics: &TextMetrics,
    vertices: &mut Vec<TexturedVertex>,
    ch: char,
    cell: &OverlayCell,
    center: bool,
) {
    let Some(glyph) = atlas.glyph_by_char(ch) else {
        return;
    };
    if glyph.width == 0 || glyph.height == 0 {
        return;
    }
    let left = if center {
        cell.x + (metrics.cell_width * cell.width as f32 - glyph.width as f32) * 0.5
    } else {
        cell.x + glyph.bearing_x as f32
    };
    let bottom = cell.baseline - glyph.bearing_y as f32;
    let top = bottom - glyph.height as f32;
    let right = left + glyph.width as f32;
    vertices.extend_from_slice(&TexturedVertex::from_pixel_rect(
        [left, top, right, bottom],
        [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
        cell.color,
        cell.surface,
    ));
}

#[cfg(test)]
fn instance_to_quad(
    inst: &TexturedInstance,
    origin: (f32, f32),
    surface: (f32, f32),
) -> [TexturedVertex; 6] {
    if inst.color == [0; 4] {
        return [TexturedVertex {
            color: [0.0; 4],
            ..Default::default()
        }; 6];
    }
    let rect = [
        inst.rect[0] + origin.0,
        inst.rect[1] + origin.1,
        inst.rect[2] + origin.0,
        inst.rect[3] + origin.1,
    ];
    let uv = inst.uv_rect.map(|v| f32::from(v) / 65535.0);
    let color = inst.color.map(|c| f32::from(c) / 255.0);
    let mut verts = TexturedVertex::from_pixel_rect(rect, uv, color, surface);
    if inst.shear != 0.0 {
        let dx_ndc = inst.shear / surface.0 * 2.0;
        verts[0].position[0] += dx_ndc;
        verts[3].position[0] += dx_ndc;
        verts[5].position[0] += dx_ndc;
    }
    verts
}

#[cfg(test)]
fn instances_to_vertices_with_y(
    instances: &[TexturedInstance],
    viewport: &RenderViewport,
    y_shift: f32,
) -> Vec<TexturedVertex> {
    let surface = viewport.surface_dimensions();
    let origin = (
        viewport.allocation_origin.0,
        viewport.allocation_origin.1 + y_shift,
    );
    let mut verts = Vec::with_capacity(instances.len() * 6);
    for inst in instances {
        verts.extend_from_slice(&instance_to_quad(inst, origin, surface));
    }
    verts
}

fn extend_merged_dirty_ranges(combined: &mut Vec<DirtyRange>, extra: Vec<DirtyRange>) {
    for range in extra {
        if let Some(existing) = combined.iter_mut().find(|r| r.row == range.row) {
            existing.start_col = existing.start_col.min(range.start_col);
            existing.end_col = existing.end_col.max(range.end_col);
        } else {
            combined.push(range);
        }
    }
}

fn merge_dirty_ranges(combined: &mut Vec<DirtyRange>, base: &[DirtyRange], extra: Vec<DirtyRange>) {
    combined.clear();
    combined.extend_from_slice(base);
    extend_merged_dirty_ranges(combined, extra);
}

/// Merges occupied rows into draw bands, skipping leading/trailing blank rows
/// and interior blank gaps of at least 4 consecutive empty rows.
fn compute_active_row_bands(row_glyph_counts: &[u16]) -> Vec<(usize, usize)> {
    const MIN_SPLIT_GAP: usize = 4;
    let mut bands = Vec::new();
    let mut row = 0usize;
    while row < row_glyph_counts.len() {
        while row < row_glyph_counts.len() && row_glyph_counts[row] == 0 {
            row += 1;
        }
        if row >= row_glyph_counts.len() {
            break;
        }
        let start = row;
        let mut end = row + 1;
        row += 1;
        while row < row_glyph_counts.len() {
            if row_glyph_counts[row] > 0 {
                end = row + 1;
                row += 1;
            } else {
                let gap_start = row;
                while row < row_glyph_counts.len() && row_glyph_counts[row] == 0 {
                    row += 1;
                }
                if row < row_glyph_counts.len() && row - gap_start < MIN_SPLIT_GAP {
                    end = row + 1;
                    row += 1;
                } else {
                    break;
                }
            }
        }
        bands.push((start, end));
    }
    bands
}

fn ordinary_glyph_instance(
    glyph: &harbor_text::AtlasGlyph,
    cell_x: f32,
    baseline: f32,
    ascent: f32,
    italic: bool,
    color: [f32; 4],
) -> TexturedInstance {
    let glyph_left = cell_x + glyph.bearing_x as f32;
    let glyph_bottom = baseline - glyph.bearing_y as f32;
    let glyph_top = glyph_bottom - glyph.height as f32;
    let glyph_right = glyph_left + glyph.width as f32;

    if italic {
        // Shear all glyphs on a line around a shared vertical pivot so caps,
        // descenders, and punctuation share one oblique plane without collisions.
        let pivot_y = baseline - ascent * 0.35;
        let bottom_shift = (pivot_y - glyph_bottom) * 0.18;
        let shear = (glyph_bottom - glyph_top) * 0.18;
        return TexturedInstance::from_local_rect_sheared(
            glyph_left + bottom_shift,
            glyph_top,
            glyph_right + bottom_shift,
            glyph_bottom,
            [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
            color,
            shear,
        );
    }

    TexturedInstance::from_local_rect(
        glyph_left,
        glyph_top,
        glyph_right,
        glyph_bottom,
        [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
        color,
    )
}

struct TextPassContext<'a> {
    metrics: &'a TextMetrics,
    palette: &'a Palette,
    selection: Option<super::selection::VisibleSelection>,
    sequences: &'a super::sequence::SequenceLayer,
    preedit_spans: &'a [crate::layout::PreeditSpan],
    atlas: &'a GlyphAtlas,
    snap: &'a TerminalSnapshot,
    viewport: &'a RenderViewport,
}

/// GPU atlas upload decision derived from a CPU [`harbor_text::RasterizeResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtlasGpuSync {
    /// No new tiles — skip upload.
    None,
    /// Ordinary additions — upload only new glyph tiles.
    Incremental,
    /// Eviction repack — full texture upload and vertex rebuild.
    FullWithVertexRebuild,
}

fn atlas_gpu_sync(result: &harbor_text::RasterizeResult) -> AtlasGpuSync {
    if result.new_keys.is_empty() {
        AtlasGpuSync::None
    } else if result.evicted {
        AtlasGpuSync::FullWithVertexRebuild
    } else {
        AtlasGpuSync::Incremental
    }
}

#[cfg(test)]
#[path = "nerd_icon_tests.rs"]
mod nerd_icon_tests;

#[cfg(test)]
#[path = "text_tests.rs"]
pub(super) mod sequence_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_space_paint_chars_preserve_base_and_suffix_rules() {
        let mut cell = Cell {
            ch: 'x',
            ..Cell::default()
        };
        {
            let mut chars = paint_chars(&cell);
            assert_eq!(chars.next(), Some('x'));
            assert_eq!(chars.next(), None);
        }

        cell.ch = ' ';
        assert!(paint_chars(&cell).next().is_none());
        cell.push_suffix('\u{301}');
        assert_eq!(paint_chars(&cell).collect::<Vec<_>>(), ['\u{301}']);
    }

    #[test]
    fn paint_chars_streams_long_suffix_without_truncation() {
        let mut cell = Cell {
            ch: 'e',
            ..Cell::default()
        };
        cell.set_suffix("\u{301}".repeat(128));
        let mut chars = paint_chars(&cell);
        assert_eq!(chars.next(), Some('e'));
        assert_eq!(chars.filter(|&ch| ch == '\u{301}').count(), 128);
    }

    #[test]
    fn procedural_box_collection_suppresses_only_the_base_and_retains_marks() {
        for scalar in 0x2500..=0x257f {
            let mut cell = Cell {
                ch: char::from_u32(scalar).unwrap(),
                ..Cell::default()
            };
            cell.push_suffix('\u{301}');
            assert_eq!(paint_chars(&cell).collect::<Vec<_>>(), ['\u{301}']);
            assert_eq!(cell.grid_width(), 1);
            assert_eq!(cell.raw_text(), format!("{}\u{301}", cell.ch));
        }
    }
    use harbor_text::{FaceId, FontSize, FontStyle, GlyphId, GlyphKey, RasterizeResult};

    #[test]
    fn mixed_suffixes_collect_only_paintable_zero_width_scalars() {
        let mut cell = Cell {
            ch: 'e',
            ..Cell::default()
        };
        cell.set_suffix(
            "\u{301}B\u{fe00}\u{fe0f}\u{200d}中\u{e0100}\u{e01ef}\u{327}\u{7}\u{200b}".into(),
        );
        assert_eq!(
            paint_chars(&cell).collect::<Vec<_>>(),
            ['e', '\u{301}', '\u{327}', '\u{200b}']
        );

        cell.ch = '\u{301}';
        cell.isolated_mark = true;
        assert_eq!(
            paint_chars(&cell).collect::<Vec<_>>(),
            ['\u{25cc}', '\u{301}', '\u{301}', '\u{327}', '\u{200b}']
        );
        cell.wide_continuation = true;
        assert!(paint_chars(&cell).next().is_none());
        cell.wide_continuation = false;
        cell.attrs.set(CellAttrs::CONCEAL);
        assert!(paint_chars(&cell).next().is_none());
    }

    #[test]
    fn sequence_fallback_rasterizes_base_not_format_or_joined_scalars() {
        let mut heart = Cell::default();
        heart.set(
            '♥',
            Color::Default,
            Color::Default,
            CellAttrs::default(),
            false,
        );
        heart.push_suffix('\u{fe0f}');
        heart.width = 2;
        assert_eq!(paint_chars(&heart).collect::<Vec<_>>(), ['♥']);
        assert_eq!(heart.raw_text(), "♥️");
        let mut joined = Cell::default();
        joined.set(
            '👩',
            Color::Default,
            Color::Default,
            CellAttrs::default(),
            false,
        );
        joined.push_suffix_str("\u{200d}💻");
        assert_eq!(paint_chars(&joined).collect::<Vec<_>>(), ['👩']);
        assert_eq!(joined.raw_text(), "👩‍💻");
    }

    #[test]
    fn combining_overlay_emits_mark_and_display_only_cue_quads() {
        let fonts = harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: None,
            size: 16.0,
            ..harbor_config::FontSettings::default()
        })
        .unwrap();
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let mut atlas = GlyphAtlas::new();
        atlas.rebuild(&fonts, &['e', '\u{0301}', '\u{25cc}']);
        let mut base = Cell::default();
        base.set(
            'e',
            Color::Default,
            Color::Default,
            CellAttrs::default(),
            false,
        );
        base.push_suffix('\u{0301}');
        let mut isolated = Cell::default();
        isolated.set(
            '\u{0301}',
            Color::Default,
            Color::Default,
            CellAttrs::default(),
            false,
        );
        isolated.isolated_mark = true;
        assert_eq!(paint_chars(&base).collect::<Vec<_>>(), ['e', '\u{0301}']);
        assert_eq!(
            paint_chars(&isolated).collect::<Vec<_>>(),
            ['\u{25cc}', '\u{0301}']
        );
        let mut verts = Vec::new();
        let cell_view = OverlayCell {
            x: 0.0,
            baseline: metrics.ascent,
            color: [1.0; 4],
            surface: (100.0, 100.0),
            width: 1,
        };
        for ch in paint_chars(&isolated) {
            append_overlay_glyph(
                &atlas,
                &metrics,
                &mut verts,
                ch,
                &cell_view,
                ch != '\u{25cc}',
            );
        }
        assert_eq!(
            verts.len(),
            12,
            "cue and mark must each contribute a real atlas quad"
        );
        verts.clear();
        append_overlay_glyph(&atlas, &metrics, &mut verts, '\u{0301}', &cell_view, true);
        assert_eq!(
            verts.len(),
            6,
            "combined mark must be painted over its base"
        );
    }

    #[test]
    fn inverse_default_glyph_uses_background_rgb() {
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::INVERSE);
        let color = glyph_color(Color::Default, Color::Default, attrs);
        assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
    }

    #[test]
    fn inverse_default_glyph_ignores_bold_for_color() {
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::BOLD);
        attrs.set(CellAttrs::INVERSE);
        let color = glyph_color(Color::Default, Color::Default, attrs);
        assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
    }

    #[test]
    fn dim_attr_attenuates_foreground_alpha_preserving_inverse() {
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::DIM);
        let color = glyph_color(Color::Default, Color::Default, attrs);
        assert!(
            (color[3] - 0.65).abs() < 1e-5,
            "DIM must attenuate alpha to 0.65, got {}",
            color[3]
        );
        attrs.set(CellAttrs::INVERSE);
        let inv = glyph_color(Color::Default, Color::Default, attrs);
        assert_eq!(inv[..3], [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]]);
        assert!((inv[3] - 0.65).abs() < 1e-5);
    }

    #[test]
    fn italic_glyph_shears_top_vertices_right_relative_to_bottom() {
        let glyph = harbor_text::AtlasGlyph {
            key: GlyphKey::new(
                FaceId::PRIMARY,
                GlyphId::new(1),
                FontSize::new(22.0).expect("valid test font size"),
                FontStyle::REGULAR,
            ),
            uv: harbor_text::AtlasUv {
                left: 0.1,
                top: 0.2,
                right: 0.3,
                bottom: 0.4,
            },
            width: 10,
            height: 20,
            bearing_x: 1,
            bearing_y: 0,
            advance_width: 12.0,
            atlas_x: 0,
            atlas_y: 0,
            has_ink: true,
        };
        let inst = ordinary_glyph_instance(&glyph, 10.0, 24.0, 12.0, true, [1.0; 4]);
        assert!(
            inst.shear > 0.0,
            "italic glyph must emit positive top shear"
        );
        let verts = instance_to_quad(&inst, (0.0, 0.0), (200.0, 100.0));
        assert!(
            verts[0].position[0] > verts[1].position[0],
            "top-left must shear right relative to bottom-left"
        );
        assert!(
            verts[5].position[0] > verts[2].position[0],
            "top-right must shear right relative to bottom-right"
        );
    }

    #[test]
    fn inverse_named_fg_default_bg_glyph_uses_background_rgb() {
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::INVERSE);
        let color = glyph_color(Color::Named(1), Color::Default, attrs);
        assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
    }

    #[test]
    fn inverse_named_bg_default_fg_glyph_uses_bg_color() {
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::INVERSE);
        let color = glyph_color(Color::Default, Color::Named(1), attrs);
        assert_eq!(color, Color::Named(1).to_rgba());
    }

    #[test]
    fn injected_default_colors_control_normal_and_inverse_glyphs() {
        let palette = Palette {
            foreground: harbor_config::Rgba::from_rgba8(10, 20, 30, 128),
            background: harbor_config::Rgba::from_rgba8(40, 50, 60, 64),
            ..Palette::default()
        };
        assert_eq!(
            glyph_color_with_palette(
                &palette,
                Color::Default,
                Color::Default,
                CellAttrs::default(),
            ),
            palette.foreground.components()
        );

        let mut inverse = CellAttrs::default();
        inverse.set(CellAttrs::INVERSE);
        assert_eq!(
            glyph_color_with_palette(&palette, Color::Default, Color::Default, inverse,),
            [40.0 / 255.0, 50.0 / 255.0, 60.0 / 255.0, 1.0]
        );
    }

    #[test]
    fn named_color_conversion() {
        let attrs = CellAttrs::default();
        let color = glyph_color(Color::Named(1), Color::Default, attrs);
        assert_eq!(color, Color::Named(1).to_rgba());
    }

    #[test]
    fn should_skip_upload_when_no_new_keys() {
        // Arrange
        let result = RasterizeResult {
            new_keys: Vec::new(),
            evicted: true,
            grew_from: None,
            uploads: Vec::new(),
        };

        // Act
        let action = atlas_gpu_sync(&result);

        // Assert
        assert_eq!(action, AtlasGpuSync::None);
    }

    #[test]
    fn should_choose_incremental_when_new_keys_without_eviction() {
        // Arrange
        let result = RasterizeResult {
            new_keys: vec![GlyphKey::new(
                FaceId::PRIMARY,
                GlyphId::new(1),
                FontSize::new(1.0).expect("valid test font size"),
                FontStyle::REGULAR,
            )],
            evicted: false,
            grew_from: None,
            uploads: Vec::new(),
        };

        // Act
        let action = atlas_gpu_sync(&result);

        // Assert
        assert_eq!(action, AtlasGpuSync::Incremental);
    }

    #[test]
    fn should_choose_full_rebuild_when_evicted() {
        // Arrange
        let result = RasterizeResult {
            new_keys: vec![GlyphKey::new(
                FaceId::new(1),
                GlyphId::new(2),
                FontSize::new(1.0).expect("valid test font size"),
                FontStyle::REGULAR,
            )],
            evicted: true,
            grew_from: None,
            uploads: Vec::new(),
        };

        // Act
        let action = atlas_gpu_sync(&result);

        // Assert
        assert_eq!(action, AtlasGpuSync::FullWithVertexRebuild);
    }

    #[test]
    fn effective_glyph_color_preserves_syntax_and_protects_low_contrast_selection() {
        let palette = Palette::default();
        // Unselected cells always return the ordinary glyph color.
        assert_eq!(
            effective_glyph_color(
                &palette,
                Color::Named(1),
                Color::Default,
                CellAttrs::default(),
                false,
            ),
            palette.resolve(Color::Named(1))
        );
        // Default Mocha #89B4FA38 over #1E1E2E preserves normal foreground and syntax colors.
        for fg in [
            Color::Default,
            Color::Named(1),
            Color::Named(2),
            Color::Named(3),
            Color::Named(4),
            Color::Named(5),
            Color::Named(6),
        ] {
            assert_eq!(
                effective_glyph_color(&palette, fg, Color::Default, CellAttrs::default(), true),
                palette.resolve(fg),
                "syntax color {fg:?} should stay preserved under default Mocha selection"
            );
        }
        // Low-contrast dark comment gray on Mocha blue selection flips to bright foreground.
        assert_eq!(
            effective_glyph_color(
                &palette,
                Color::Bright(0),
                Color::Default,
                CellAttrs::default(),
                true,
            ),
            [
                palette.foreground.components()[0],
                palette.foreground.components()[1],
                palette.foreground.components()[2],
                1.0,
            ]
        );
        // Default foreground on bright white SGR background flips to dark terminal background.
        assert_eq!(
            effective_glyph_color(
                &palette,
                Color::Default,
                Color::Rgb(255, 255, 255),
                CellAttrs::default(),
                true,
            ),
            [
                palette.background.components()[0],
                palette.background.components()[1],
                palette.background.components()[2],
                1.0,
            ]
        );
        // Explicit selection_foreground overrides both normal and inverse cells.
        let sel_fg = harbor_config::Rgba::from_rgb8(0x11, 0x22, 0x33);
        let custom = Palette {
            selection_foreground: Some(sel_fg),
            ..palette
        };
        let mut inverse = CellAttrs::default();
        inverse.set(CellAttrs::INVERSE);
        assert_eq!(
            effective_glyph_color(&custom, Color::Named(1), Color::Default, inverse, true),
            sel_fg.components()
        );
    }

    #[test]
    fn ordinary_wide_glyph_preserves_native_aspect_ratio_without_horizontal_squeezing() {
        let glyph = harbor_text::AtlasGlyph {
            key: GlyphKey::new(
                FaceId::PRIMARY,
                GlyphId::new(1),
                FontSize::new(22.0).expect("valid test font size"),
                FontStyle::REGULAR,
            ),
            uv: harbor_text::AtlasUv {
                left: 0.1,
                top: 0.2,
                right: 0.3,
                bottom: 0.4,
            },
            width: 15,
            height: 15,
            bearing_x: -1,
            bearing_y: -1,
            advance_width: 13.0,
            atlas_x: 0,
            atlas_y: 0,
            has_ink: true,
        };
        let cell_x = 26.0;
        let baseline = 24.0;
        let cell_width = 13.0;
        let surface = (200.0, 100.0);

        let inst = ordinary_glyph_instance(&glyph, cell_x, baseline, cell_width, false, [1.0; 4]);
        let verts = instance_to_quad(&inst, (0.0, 0.0), surface);

        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for v in verts {
            let x = (v.position[0] + 1.0) * surface.0 * 0.5;
            let y = (1.0 - v.position[1]) * surface.1 * 0.5;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }

        assert!((left - (cell_x + glyph.bearing_x as f32)).abs() < 0.001);
        assert!(((right - left) - glyph.width as f32).abs() < 0.001);
        assert!(((bottom - top) - glyph.height as f32).abs() < 0.001);
        let expected_uv =
            gpu::pack_unorm16x4([glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom])
                .map(|v| f32::from(v) / 65535.0);
        assert_eq!(verts[0].tex_coords, [expected_uv[0], expected_uv[1]]);
        assert_eq!(verts[2].tex_coords, [expected_uv[2], expected_uv[3]]);
    }

    #[test]
    fn active_row_bands_trim_edges_and_large_gaps_while_merging_small_gaps() {
        assert!(compute_active_row_bands(&[]).is_empty());
        assert!(compute_active_row_bands(&[0, 0, 0, 0]).is_empty());
        // Leading/trailing blanks trimmed; 3-row gap merges; 4-row gap splits.
        let counts = [0, 0, 5, 0, 0, 0, 3, 0, 0, 0, 0, 2, 0];
        assert_eq!(compute_active_row_bands(&counts), vec![(2, 7), (11, 12)]);
    }

    #[test]
    fn gpu_instance_and_vertex_struct_sizes_are_compacted() {
        assert_eq!(std::mem::size_of::<gpu::ColoredInstance>(), 20);
        assert_eq!(std::mem::size_of::<gpu::TexturedInstance>(), 32);
        assert_eq!(std::mem::size_of::<gpu::PackedColoredVertex>(), 12);
        assert_eq!(std::mem::size_of::<gpu::ViewportUniform>(), 80);
    }
}
