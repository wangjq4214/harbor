use anyhow::Result;
use harbor_config::Palette;
use harbor_text::{FontBook, GlyphAtlas, TextMetrics};

pub(super) use super::glyph_atlas::GpuGlyphAtlas;
use super::gpu::{
    self, TerminalGpuAccess, TexturedInstance, TexturedVertex, UploadMode, VertexBuffer,
};
use super::sequence::{SequenceDamage, SequenceView};
use super::shared::SharedTerminalRenderResources;
use crate::input::Preedit;
#[cfg(test)]
use crate::model::Cell;
use crate::model::TerminalSnapshot;
use crate::render::{RenderViewport, layout_preedit};
use crate::snapshot::{CellAttrs, Color, DirtyRange};

mod color;
#[path = "text_overlay.rs"]
mod overlay;
mod upload;

pub(super) use color::effective_glyph_color;
#[cfg(test)]
pub use color::glyph_color;
pub use color::glyph_color_with_palette;
use overlay::{
    CellOverlays, CommandDurationOverlay, ImeOverlay, OverlayDamage, OverlayView,
    QuickSelectCellOverlay, resolve_duration_pills,
};
#[cfg(test)]
use upload::{
    AtlasGpuSync, atlas_gpu_sync, instance_to_quad, ordinary_glyph_instance, paint_chars,
    paint_styled_chars,
};
use upload::{
    OverlayCell, TextPassContext, append_overlay_glyph, compute_active_row_bands,
    extend_merged_dirty_ranges, suffix_paint_chars,
};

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
        let gamma = mix(0.64, 1.50, perceptual_luma);
        raw_alpha = pow(raw_alpha, gamma);
    }
    let alpha = raw_alpha * clip_alpha;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;

/// Diagnostic resource counters; never part of the retained terminal model.
#[derive(Clone, Copy, Debug)]
pub struct PresentationStats {
    pub native: harbor_text::SequenceCacheStats,
    pub cached_requests: usize,
    pub cached_pixel_bytes: usize,
    pub color_atlas_bytes: usize,
    pub color_atlas_revision: u64,
}

pub(super) struct TextPrepareInput<'a> {
    pub snap: &'a TerminalSnapshot,
    pub dirty_ranges: &'a [DirtyRange],
    pub viewport: &'a RenderViewport,
    pub preedit: Option<&'a Preedit>,
    pub preedit_layout: Option<&'a crate::layout::PreeditLayout>,
    pub precomputed_scroll: Option<(i64, &'a [usize])>,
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
    quick_select_overlay: QuickSelectCellOverlay,
    command_duration_overlay: Box<CommandDurationOverlay>,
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
    prev_block_cursor: Option<super::cursor::BlockCursorCover>,
    palette: Palette,
    selection: Option<super::selection::VisibleSelection>,
    block_cursor: Option<super::cursor::BlockCursorCover>,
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
        match upload::atlas_gpu_sync(&result) {
            upload::AtlasGpuSync::None => {}
            upload::AtlasGpuSync::Incremental => {
                gpu_atlas.upload_tiles(gpu.queue(), &result.uploads);
            }
            upload::AtlasGpuSync::FullWithVertexRebuild => {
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
            quick_select_overlay: QuickSelectCellOverlay::default(),
            command_duration_overlay: Box::default(),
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
            prev_block_cursor: None,
            palette,
            selection: None,
            block_cursor: None,
            sequences,
            raster_scale,
        };

        let all_chars = Self::collect_all_styled_chars(snap);
        let mut state_ref = layer.shared.inner.borrow_mut();
        let state = &mut *state_ref;
        let result = state
            .scalar_atlas
            .rasterize_styled(&state.fonts, &all_chars);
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
            block_cursor: layer.block_cursor,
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

    pub(super) fn set_block_cursor(
        &mut self,
        block_cursor: Option<super::cursor::BlockCursorCover>,
    ) {
        self.block_cursor = block_cursor;
        self.cell_overlays.set_block_cursor(block_cursor);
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

    fn ensure_scalar_glyphs(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        chars: impl IntoIterator<Item = char>,
    ) {
        let mut state_ref = self.shared.inner.borrow_mut();
        let state = &mut *state_ref;
        let mut missing = Vec::new();
        for ch in chars {
            if state.scalar_atlas.glyph_by_char(ch).is_none() && !missing.contains(&ch) {
                missing.push(ch);
            }
        }
        if !missing.is_empty() {
            let result = state.scalar_atlas.rasterize_new(&state.fonts, &missing);
            Self::apply_rasterize_result_with(
                &mut self.dirty,
                gpu,
                &state.scalar_atlas,
                &mut state.scalar_gpu,
                result,
            );
            self.last_scalar_revision = state.scalar_atlas.revision();
        }
    }

    /// Prepares transient Quick Select hint cells directly in the terminal grid.
    pub(super) fn prepare_quick_select(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        cells: &[crate::quick_select::QuickSelectHintCell],
        viewport: &RenderViewport,
    ) {
        if !cells.is_empty() {
            self.ensure_scalar_glyphs(gpu, cells.iter().map(|cell| cell.ch));
        }
        let state = self.shared.inner.borrow();
        self.quick_select_overlay.prepare(
            gpu,
            cells,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &self.metrics,
                palette: &self.palette,
                viewport,
            },
        );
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
        self.prepare_with_preedit_layout(
            gpu,
            TextPrepareInput {
                snap,
                dirty_ranges,
                viewport,
                preedit,
                preedit_layout: None,
                precomputed_scroll: None,
            },
        );
    }

    pub(super) fn prepare_with_preedit_layout(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        input: TextPrepareInput<'_>,
    ) {
        let TextPrepareInput {
            snap,
            dirty_ranges,
            viewport,
            preedit,
            preedit_layout,
            precomputed_scroll,
        } = input;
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
            && self.block_cursor.is_none()
            && self.prev_block_cursor.is_none()
            && preedit.is_none()
            && self.preedit_spans.is_empty()
            && self.sequences.is_empty()
            && self.cell_overlays.is_empty()
        {
            let next_start = snap.view_start_generation();
            let scroll_candidate = if let Some((delta, rows)) = precomputed_scroll {
                Some((
                    delta,
                    rows.iter()
                        .map(|&row| DirtyRange {
                            row,
                            start_col: 0,
                            end_col: snap.cols,
                        })
                        .collect::<Vec<_>>(),
                ))
            } else if let Some(prev) = &self.prev_cells {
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
                    (scroll_dirty.len() < snap.rows / 2).then_some((delta, scroll_dirty))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((delta, mut scroll_dirty)) = scroll_candidate {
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
                        block_cursor: None,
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
            self.prev_block_cursor = self.block_cursor;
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
            block_cursor: self.block_cursor,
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
        self.prev_block_cursor = self.block_cursor;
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

    /// Prepares non-mutating right-aligned OSC 133 completed command duration pills.
    pub(super) fn prepare_command_durations(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        durations: &[crate::types::VisibleCommandDuration],
        viewport: &RenderViewport,
        scrollbar_visible: bool,
    ) {
        let pills = resolve_duration_pills(snap, durations, viewport, scrollbar_visible);
        if !pills.is_empty() {
            self.ensure_scalar_glyphs(gpu, pills.iter().flat_map(|pill| pill.label.chars()));
        }
        let state = self.shared.inner.borrow();
        self.command_duration_overlay.prepare(
            gpu,
            pills,
            OverlayView {
                atlas: &state.scalar_atlas,
                metrics: &self.metrics,
                palette: &self.palette,
                viewport,
            },
        );
    }

    pub(super) fn draw_command_durations(&self, pass: &mut wgpu::RenderPass) {
        let state = self.shared.inner.borrow();
        self.command_duration_overlay.draw(
            pass,
            &state.colored_quad_pipeline,
            self.viewport_uniform.bind_group(),
            &state.text_pipeline,
            state.scalar_gpu.bind_group(),
        );
    }

    #[cfg(test)]
    pub(super) fn command_duration_pill_count(&self) -> usize {
        self.command_duration_overlay.active_pill_count()
    }

    pub(super) fn draw_quick_select(&self, pass: &mut wgpu::RenderPass) {
        let state = self.shared.inner.borrow();
        self.quick_select_overlay.draw(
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

#[cfg(test)]
#[path = "nerd_icon_tests.rs"]
mod nerd_icon_tests;

#[cfg(test)]
#[path = "text_tests.rs"]
pub(super) mod sequence_tests;

#[cfg(test)]
mod tests;
