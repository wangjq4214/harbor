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
use overlay::{CellOverlays, ImeOverlay, OverlayView};

const SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) color: vec4<f32>,
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tex_coords: vec2<f32>,
    @location(1) color: vec4<f32>,
}
@group(0) @binding(0) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(1) var glyph_sampler: sampler;
@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.tex_coords = in.tex_coords;
    out.color = in.color;
    return out;
}
fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let alpha = textureSample(glyph_atlas, glyph_sampler, in.tex_coords).r;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
@fragment
fn fs_main_srgb(in: VertexOutput) -> @location(0) vec4<f32> {
    let alpha = textureSample(glyph_atlas, glyph_sampler, in.tex_coords).r;
    return vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a * alpha);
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
    if attrs.contains(CellAttrs::INVERSE) {
        if bg == Color::Default {
            let [red, green, blue, _] = palette.background.components();
            [red, green, blue, 1.0]
        } else {
            palette.resolve(bg)
        }
    } else {
        palette.resolve(fg)
    }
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
        queue: &wgpu::Queue,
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
        let gpu_atlas = Self { inner };
        // wgpu zero-initializes untouched rows. Only the packed shelves need staging.
        gpu_atlas.upload_rows(queue, atlas, atlas.height());
        gpu_atlas
    }

    pub(super) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.inner.bind_group
    }

    pub(super) fn sync_full(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas: &GlyphAtlas,
    ) {
        let side = atlas.side();
        self.inner.ensure_side(device, side);
        self.upload_rows(queue, atlas, side);
    }

    pub(super) fn upload_rows(&self, queue: &wgpu::Queue, atlas: &GlyphAtlas, height: u32) {
        let side = atlas.side();
        let height = height.min(side);
        if height == 0 {
            return;
        }
        self.inner.write_rect(
            queue,
            [0, 0],
            [side, height],
            side,
            &atlas.pixels()[..(height * side) as usize],
        );
    }

    /// Uploads new glyph tiles into the dynamic glyph atlas texture.
    fn update_glyphs(
        &self,
        queue: &wgpu::Queue,
        atlas: &GlyphAtlas,
        new_keys: &[harbor_text::GlyphKey],
    ) {
        let side = atlas.side();
        let pixels = atlas.pixels();
        let mut tile_data = Vec::new();
        for key in new_keys {
            let Some(glyph) = atlas.glyph(*key) else {
                continue;
            };
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            let row_bytes = glyph.width as usize;
            tile_data.clear();
            tile_data.reserve(row_bytes * glyph.height as usize);
            for row in 0..glyph.height {
                let src_offset = ((glyph.atlas_y + row) * side + glyph.atlas_x) as usize;
                tile_data.extend_from_slice(&pixels[src_offset..src_offset + row_bytes]);
            }
            self.inner.write_rect(
                queue,
                [glyph.atlas_x, glyph.atlas_y],
                [glyph.width, glyph.height],
                glyph.width,
                &tile_data,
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
            color_atlas_bytes: atlas.pixels.len(),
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
                gpu_atlas.update_glyphs(gpu.queue(), atlas, &result.new_keys);
            }
            AtlasGpuSync::FullWithVertexRebuild => {
                gpu_atlas.sync_full(gpu.device(), gpu.queue(), atlas);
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

    #[allow(clippy::too_many_arguments)]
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
                gpu::ViewportUniform::from_viewport(viewport),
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
            &state.fonts,
            &state.scalar_atlas,
            snap,
            viewport,
            &layer.palette,
            layer.raster_scale,
            &[],
            &[],
            true,
            true,
        );
        let instances = &mut state.textured_instance_staging;
        instances.clear();
        layer.row_glyph_counts.fill(0);
        Self::append_all_instances_with_atlas(
            &layer.metrics,
            &layer.palette,
            layer.selection,
            &layer.sequences,
            &[],
            &state.scalar_atlas,
            snap,
            viewport,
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
            layer.sequences.suppressed_cells(),
            &[],
            &[],
            true,
        );
        drop(state_ref);

        Ok(layer)
    }

    pub(super) fn sync_shared_fonts(&mut self) {
        let state = self.shared.inner.borrow();
        if self.last_font_revision != state.font_revision {
            self.metrics = state.metrics;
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
        let mut verts = Vec::with_capacity((range.end_col - range.start_col) * 6);
        Self::append_range_vertices_with_atlas(
            &self.metrics,
            &self.palette,
            self.selection,
            &self.sequences,
            &self.preedit_spans,
            &state.scalar_atlas,
            range,
            snap,
            viewport,
            &mut verts,
        );
        verts
    }

    #[allow(clippy::too_many_arguments)]
    fn append_range_instances_with_atlas(
        metrics: &TextMetrics,
        palette: &Palette,
        selection: Option<super::selection::VisibleSelection>,
        sequences: &super::sequence::SequenceLayer,
        preedit_spans: &[crate::layout::PreeditSpan],
        atlas: &GlyphAtlas,
        range: &DirtyRange,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        let (ox, oy) = viewport.allocation_origin;
        instances.reserve(range.end_col - range.start_col);
        let row_cells = snap.row(range.row);
        let has_tiles = sequences.has_tiles();
        let has_emojis = sequences.has_emojis();
        let row_base = range.row * snap.cols;
        let mut update_occupancy = |idx: usize, non_empty: bool| {
            let prev = cell_non_empty[idx];
            if prev != non_empty {
                cell_non_empty[idx] = non_empty;
                if non_empty {
                    row_glyph_counts[range.row] = row_glyph_counts[range.row].saturating_add(1);
                } else {
                    row_glyph_counts[range.row] = row_glyph_counts[range.row].saturating_sub(1);
                }
            }
        };
        for (offset, cell) in row_cells[range.start_col..range.end_col].iter().enumerate() {
            let col = range.start_col + offset;
            let idx = row_base + col;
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
                update_occupancy(idx, false);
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
                let (cell_x, cell_y) = viewport.cell_pos(range.row, col);
                let local_x = cell_x - ox;
                let local_y = cell_y - oy;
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
                        update_occupancy(idx, true);
                    } else {
                        instances.push(TexturedInstance::default());
                        update_occupancy(idx, false);
                    }
                    continue;
                }
                let color = effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected);
                instances.push(ordinary_glyph_instance(
                    glyph,
                    local_x,
                    baseline,
                    metrics.cell_width,
                    cell.attrs.contains(CellAttrs::ITALIC),
                    color,
                ));
                update_occupancy(idx, true);
                continue;
            }
            instances.push(TexturedInstance::default());
            update_occupancy(idx, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn append_all_instances_with_atlas(
        metrics: &TextMetrics,
        palette: &Palette,
        selection: Option<super::selection::VisibleSelection>,
        sequences: &super::sequence::SequenceLayer,
        preedit_spans: &[crate::layout::PreeditSpan],
        atlas: &GlyphAtlas,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        instances.reserve(snap.rows * snap.cols);
        for row in 0..snap.rows {
            Self::append_range_instances_with_atlas(
                metrics,
                palette,
                selection,
                sequences,
                preedit_spans,
                atlas,
                &DirtyRange {
                    row,
                    start_col: 0,
                    end_col: snap.cols,
                },
                snap,
                viewport,
                instances,
                cell_non_empty,
                row_glyph_counts,
            );
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn append_range_vertices_with_atlas(
        metrics: &TextMetrics,
        palette: &Palette,
        selection: Option<super::selection::VisibleSelection>,
        sequences: &super::sequence::SequenceLayer,
        preedit_spans: &[crate::layout::PreeditSpan],
        atlas: &GlyphAtlas,
        range: &DirtyRange,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        verts: &mut Vec<TexturedVertex>,
    ) {
        let (surf_w, surf_h) = viewport.surface_dimensions();
        verts.reserve((range.end_col - range.start_col) * 6);
        let row_cells = snap.row(range.row);
        let has_tiles = sequences.has_tiles();
        let has_emojis = sequences.has_emojis();
        let row_base = range.row * snap.cols;
        for (offset, cell) in row_cells[range.start_col..range.end_col].iter().enumerate() {
            let col = range.start_col + offset;
            let idx = row_base + col;
            let selected = selection.is_some_and(|selection| selection.contains(range.row, col));
            if (has_tiles && sequences.is_suppressed(idx))
                || crate::layout::preedit_spans_cover_cell(
                    preedit_spans,
                    range.row,
                    col,
                    cell.grid_width(),
                )
            {
                push_transparent_quad(verts);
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
                let (cell_x, cell_y) = viewport.cell_pos(range.row, col);
                let baseline = cell_y + metrics.ascent.ceil();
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
                    let quad = if is_icon {
                        super::nerd_icons::natural_quad(
                            bounds,
                            uv,
                            [cell_x, cell_y],
                            (surf_w, surf_h),
                            color,
                        )
                    } else {
                        super::sequence::fitted_quad(
                            bounds,
                            uv,
                            [
                                cell_x,
                                cell_y,
                                viewport.cell_width
                                    * usize::from(cell.grid_width()).min(snap.cols - col) as f32,
                                viewport.line_height,
                            ],
                            (surf_w, surf_h),
                            color,
                        )
                    }
                    .unwrap_or(
                        [TexturedVertex {
                            color: [0.0; 4],
                            ..Default::default()
                        }; 6],
                    );
                    verts.extend(quad);
                    continue;
                }
                let color = effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected);

                verts.extend_from_slice(&ordinary_glyph_quad(
                    glyph,
                    cell_x,
                    baseline,
                    metrics.cell_width,
                    cell.attrs.contains(CellAttrs::ITALIC),
                    color,
                    (surf_w, surf_h),
                ));
                continue;
            }
            push_transparent_quad(verts);
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn append_all_vertices_with_atlas(
        metrics: &TextMetrics,
        palette: &Palette,
        selection: Option<super::selection::VisibleSelection>,
        sequences: &super::sequence::SequenceLayer,
        preedit_spans: &[crate::layout::PreeditSpan],
        atlas: &GlyphAtlas,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        verts: &mut Vec<TexturedVertex>,
    ) {
        verts.reserve(snap.rows * snap.cols * 6);
        for row in 0..snap.rows {
            Self::append_range_vertices_with_atlas(
                metrics,
                palette,
                selection,
                sequences,
                preedit_spans,
                atlas,
                &DirtyRange {
                    row,
                    start_col: 0,
                    end_col: snap.cols,
                },
                snap,
                viewport,
                verts,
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
        let mut verts = Vec::with_capacity(snap.rows * snap.cols * 6);
        Self::append_all_vertices_with_atlas(
            &self.metrics,
            &self.palette,
            self.selection,
            &self.sequences,
            &self.preedit_spans,
            &state.scalar_atlas,
            snap,
            viewport,
            &mut verts,
        );
        verts
    }

    pub(super) fn create_pipeline(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let fs_entry = if format.is_srgb() {
            "fs_main_srgb"
        } else {
            "fs_main"
        };
        gpu::textured_pipeline(
            device,
            format,
            bind_group_layout,
            SHADER,
            fs_entry,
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
        #[cfg(test)]
        {
            super::observations::reset_text();
        }
        self.viewport_uniform.sync(gpu, viewport);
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

        let requested = &mut state.requested_chars;
        requested.clear();
        if resized || font_changed || scalar_rev_changed {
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
        let projection_dirty = self.dirty || resized;
        Self::apply_rasterize_result_with(
            &mut self.dirty,
            gpu,
            &state.scalar_atlas,
            &mut state.scalar_gpu,
            result,
        );
        self.last_scalar_revision = state.scalar_atlas.revision();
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
        let next_spans = self.ime_overlay.spans();
        let mut preedit_delta = Vec::new();
        if self.preedit_spans.as_slice() != next_spans {
            crate::layout::push_preedit_delta_dirty_ranges(
                &self.preedit_spans,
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
            self.preedit_spans.clear();
            self.preedit_spans.extend_from_slice(next_spans);
        }
        let has_preedit_delta = !preedit_delta.is_empty();
        if has_preedit_delta {
            let combined = &mut self.combined_damage;
            combined.clear();
            combined.extend_from_slice(dirty_ranges);
            for range in preedit_delta {
                if let Some(existing) = combined.iter_mut().find(|r| r.row == range.row) {
                    existing.start_col = existing.start_col.min(range.start_col);
                    existing.end_col = existing.end_col.max(range.end_col);
                } else {
                    combined.push(range);
                }
            }
        }
        let extra = self.sequences.prepare_with_dirty(
            gpu,
            &state.fonts,
            &state.scalar_atlas,
            snap,
            viewport,
            &self.palette,
            self.raster_scale,
            if has_preedit_delta {
                self.combined_damage.as_slice()
            } else {
                dirty_ranges
            },
            self.preedit_spans.as_slice(),
            projection_dirty,
            scalar_changed,
        );
        let dirty_ranges = if has_preedit_delta || !extra.is_empty() {
            if !has_preedit_delta {
                self.combined_damage.clear();
                self.combined_damage.extend_from_slice(dirty_ranges);
            }
            let combined = &mut self.combined_damage;
            for range in extra {
                if let Some(existing) = combined.iter_mut().find(|r| r.row == range.row) {
                    existing.start_col = existing.start_col.min(range.start_col);
                    existing.end_col = existing.end_col.max(range.end_col);
                } else {
                    combined.push(range);
                }
            }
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
            self.sequences.suppressed_cells(),
            self.preedit_spans.as_slice(),
            dirty_ranges,
            resized || self.dirty,
        );

        if resized {
            tracing::trace!(rows = snap.rows, cols = snap.cols, "text layer resize");
            let new_cap = snap
                .rows
                .checked_mul(snap.cols)
                .expect("text instance count overflow");
            let old_cap = self
                .rows
                .checked_mul(self.cols)
                .expect("text instance count overflow");
            if new_cap > old_cap {
                let placeholder =
                    gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), 0);
                let old_buffer = std::mem::replace(&mut self.instance_buffer, placeholder);
                drop(old_buffer);
                self.instance_buffer =
                    gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), new_cap);
            }
        }

        let plan = gpu.upload_plan(
            snap.rows,
            snap.cols,
            bytes_per_cell,
            dirty_ranges,
            resized || self.dirty,
        );
        if !resized && plan.mode == UploadMode::None {
            return;
        }

        let instances = &mut state.textured_instance_staging;
        instances.clear();
        if resized || plan.mode == UploadMode::Full {
            if !resized {
                tracing::trace!("rebuilding text draw batch (full)");
            }
            let total_cells = snap.rows * snap.cols;
            if self.cell_non_empty.len() != total_cells {
                self.cell_non_empty.resize(total_cells, false);
            }
            self.cell_non_empty.fill(false);
            if self.row_glyph_counts.len() != snap.rows {
                self.row_glyph_counts.resize(snap.rows, 0);
            }
            self.row_glyph_counts.fill(0);
            Self::append_all_instances_with_atlas(
                &self.metrics,
                &self.palette,
                self.selection,
                &self.sequences,
                self.preedit_spans.as_slice(),
                &state.scalar_atlas,
                snap,
                viewport,
                instances,
                &mut self.cell_non_empty,
                &mut self.row_glyph_counts,
            );
            if resized {
                debug_assert_eq!(plan.mode, UploadMode::Full);
            }
            gpu.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
            #[cfg(test)]
            {
                super::observations::record_text_upload(
                    0,
                    std::mem::size_of_val(instances.as_slice()),
                );
            }
            if resized {
                self.rows = snap.rows;
                self.cols = snap.cols;
            }
        } else {
            tracing::trace!("rebuilding text draw batch (incremental)");
            for range in dirty_ranges {
                instances.clear();
                Self::append_range_instances_with_atlas(
                    &self.metrics,
                    &self.palette,
                    self.selection,
                    &self.sequences,
                    self.preedit_spans.as_slice(),
                    &state.scalar_atlas,
                    range,
                    snap,
                    viewport,
                    instances,
                    &mut self.cell_non_empty,
                    &mut self.row_glyph_counts,
                );
                let offset = (range.row * snap.cols + range.start_col)
                    * std::mem::size_of::<TexturedInstance>();
                gpu.write_buffer(
                    &self.instance_buffer,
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
        self.dirty = false;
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
        self.sequences.draw(pass);
        self.cell_overlays
            .draw(pass, &state.text_pipeline, state.scalar_gpu.bind_group());
    }

    pub(super) fn draw_ime(&self, pass: &mut wgpu::RenderPass) {
        let state = self.shared.inner.borrow();
        // IME remains above scalar, sequence, cell-overlay, decoration, and above-text image paint.
        self.ime_overlay.draw(
            pass,
            &state.colored_quad_pipeline,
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
    pub(super) fn upload_scalar_rows_for_test(&self, queue: &wgpu::Queue, height: u32) {
        let state = self.shared.inner.borrow();
        state
            .scalar_gpu
            .upload_rows(queue, &state.scalar_atlas, height);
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
        self.sequences.draw(pass);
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
        left,
        top,
        right,
        bottom,
        glyph.uv.left,
        glyph.uv.top,
        glyph.uv.right,
        glyph.uv.bottom,
        cell.color,
        cell.surface.0,
        cell.surface.1,
    ));
}

#[cfg(test)]
fn push_transparent_quad(verts: &mut Vec<TexturedVertex>) {
    verts.extend(std::iter::repeat_n(
        TexturedVertex {
            color: [0.0; 4],
            ..Default::default()
        },
        6,
    ));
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
    cell_width: f32,
    italic: bool,
    color: [f32; 4],
) -> TexturedInstance {
    let mut glyph_left = cell_x + glyph.bearing_x as f32;
    let glyph_bottom = baseline - glyph.bearing_y as f32;
    let glyph_top = glyph_bottom - glyph.height as f32;
    let mut glyph_right = glyph_left + glyph.width as f32;

    if italic {
        let offset = cell_width * 0.15;
        glyph_left += offset;
        glyph_right += offset;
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

#[cfg(test)]
fn ordinary_glyph_quad(
    glyph: &harbor_text::AtlasGlyph,
    cell_x: f32,
    baseline: f32,
    cell_width: f32,
    italic: bool,
    color: [f32; 4],
    surface: (f32, f32),
) -> [TexturedVertex; 6] {
    let mut glyph_left = cell_x + glyph.bearing_x as f32;
    let glyph_bottom = baseline - glyph.bearing_y as f32;
    let glyph_top = glyph_bottom - glyph.height as f32;
    let mut glyph_right = glyph_left + glyph.width as f32;

    if italic {
        let offset = cell_width * 0.15;
        glyph_left += offset;
        glyph_right += offset;
    }

    TexturedVertex::from_pixel_rect(
        glyph_left,
        glyph_top,
        glyph_right,
        glyph_bottom,
        glyph.uv.left,
        glyph.uv.top,
        glyph.uv.right,
        glyph.uv.bottom,
        color,
        surface.0,
        surface.1,
    )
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
        };
        let cell_x = 26.0;
        let baseline = 24.0;
        let cell_width = 13.0;
        let surface = (200.0, 100.0);

        let verts = ordinary_glyph_quad(
            &glyph, cell_x, baseline, cell_width, false, [1.0; 4], surface,
        );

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
        assert_eq!(verts[0].tex_coords, [glyph.uv.left, glyph.uv.top]);
        assert_eq!(verts[2].tex_coords, [glyph.uv.right, glyph.uv.bottom]);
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
        assert_eq!(std::mem::size_of::<gpu::TexturedInstance>(), 28);
        assert_eq!(std::mem::size_of::<gpu::PackedColoredVertex>(), 12);
        assert_eq!(std::mem::size_of::<gpu::ViewportUniform>(), 16);
    }
}
