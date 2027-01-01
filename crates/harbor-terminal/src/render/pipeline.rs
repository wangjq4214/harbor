use super::box_drawing::BoxDrawing;
use super::image::ImageLayer;
use super::selection::VisibleSelection;
use super::shared::SharedTerminalRenderResources;
use super::sticky_header::StickyHeader;
use crate::TerminalProjection;
use crate::damage::DirtyRange;
use crate::graphics::{DecodedImage, ImagePlacementDescriptor};
use crate::model::UpdateDamage;
use crate::render::layers::{Background, Cursor, Decoration, Scrollbar, Selection, Text};
use crate::render::{RenderViewport, TerminalGpuAccess};
use harbor_config::Palette;
use harbor_text::{FontBook, TextMetrics};
use std::sync::Arc;

fn validate_raster_scale(scale: f32) -> anyhow::Result<()> {
    anyhow::ensure!(
        scale.is_finite() && scale > 0.0 && (96.0 * scale).is_finite(),
        "invalid terminal raster scale"
    );
    Ok(())
}

/// Encapsulates the GPU rendering pipeline components for the terminal.
pub struct TerminalRenderPipeline {
    shared: SharedTerminalRenderResources,
    last_font_revision: u64,
    viewport: RenderViewport,
    background: Background,
    text: Text,
    boxes: BoxDrawing,
    decoration: Decoration,
    highlights: super::highlight::Highlights,
    images: ImageLayer,
    selection: Selection,
    last_visible_selection: Option<VisibleSelection>,
    last_block_cursor_cover: Option<super::cursor::BlockCursorCover>,
    last_preedit_spans: Vec<crate::layout::PreeditSpan>,
    cursor: Cursor,
    sticky_header: StickyHeader,
    scrollbar: Scrollbar,
    palette: Palette,
    raster_scale: f32,
    grid: (usize, usize),
    prev_cells: Option<crate::snapshot::SnapshotCells>,
    prev_view_start: u64,
    prev_is_alt: bool,
    prev_palette: Palette,
    clip_uniform: super::gpu::ViewportUniformBuffer,
}

impl TerminalRenderPipeline {
    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        initial_surface_size: (u32, u32),
        font_book: FontBook,
        metrics: TextMetrics,
        update: &TerminalProjection,
    ) -> anyhow::Result<Self> {
        let shared = SharedTerminalRenderResources::new(gpu, font_book, metrics)?;
        Self::new_with_shared(gpu, initial_surface_size, shared, update)
    }

    pub fn new_with_shared(
        gpu: TerminalGpuAccess<'_>,
        initial_surface_size: (u32, u32),
        shared: SharedTerminalRenderResources,
        update: &TerminalProjection,
    ) -> anyhow::Result<Self> {
        Self::new_with_shared_at_scale(gpu, initial_surface_size, shared, update, 1.0)
    }

    fn new_with_shared_at_scale(
        gpu: TerminalGpuAccess<'_>,
        initial_surface_size: (u32, u32),
        shared: SharedTerminalRenderResources,
        update: &TerminalProjection,
        raster_scale: f32,
    ) -> anyhow::Result<Self> {
        let metrics = shared.metrics();
        let viewport = RenderViewport::with_surface(
            metrics.cell_width,
            metrics.line_height,
            initial_surface_size,
            initial_surface_size,
        );
        Self::new_with_shared_viewport(gpu, viewport, shared, update, raster_scale)
    }

    fn new_with_shared_viewport(
        gpu: TerminalGpuAccess<'_>,
        viewport: RenderViewport,
        shared: SharedTerminalRenderResources,
        update: &TerminalProjection,
        raster_scale: f32,
    ) -> anyhow::Result<Self> {
        let metrics = shared.metrics();
        anyhow::ensure!(
            super::decoration::valid_metrics(&metrics),
            "invalid terminal text metrics"
        );
        validate_raster_scale(raster_scale)?;
        anyhow::ensure!(
            supports_snapshot_slots(gpu.device(), &update.snapshot),
            "terminal grid exceeds resource capacity"
        );
        let snap = &update.snapshot;
        let palette = update.appearance.palette();
        let tint = update.appearance.clear_rgba(update.backdrop_available);
        anyhow::ensure!(
            valid_projection(&viewport, (snap.rows, snap.cols), &metrics),
            "invalid terminal viewport projection"
        );

        let (
            last_font_revision,
            colored_quad_pipeline,
            scrollbar_pipeline,
            image_cache,
            background,
            clip_uniform,
        ) = {
            let mut state = shared.inner.borrow_mut();
            let colored_quad_pipeline = Arc::clone(&state.colored_quad_pipeline);
            let colored_instance_pipeline = Arc::clone(&state.colored_instance_pipeline);
            let scrollbar_pipeline = Arc::clone(&state.scrollbar_pipeline);
            let image_cache = std::rc::Rc::clone(&state.image_cache);
            let state = &mut *state;
            let background = Background::new_with_viewport_and_staging(
                gpu,
                colored_instance_pipeline,
                (&state.viewport_bind_group_layout, &viewport),
                snap,
                tint,
                palette,
                &mut state.colored_instance_staging,
            );
            let clip_uniform = super::gpu::ViewportUniformBuffer::new(
                gpu.device(),
                &state.viewport_bind_group_layout,
                super::gpu::ViewportUniform::from_viewport_ext(
                    &viewport,
                    0,
                    0,
                    0,
                    false,
                    gpu.format().is_srgb(),
                ),
            );
            (
                state.font_revision,
                colored_quad_pipeline,
                scrollbar_pipeline,
                image_cache,
                background,
                clip_uniform,
            )
        };

        let text =
            Text::new_with_shared(gpu, shared.clone(), snap, &viewport, palette, raster_scale)?;
        let decoration = Decoration::new_with_viewport(
            gpu,
            Arc::clone(&colored_quad_pipeline),
            &viewport,
            snap,
            metrics,
            palette,
        );
        let mut boxes = BoxDrawing::new(Arc::clone(&colored_quad_pipeline), palette);
        boxes.prepare_with_dirty(gpu, snap, &[], &viewport);
        let selection = Selection::new(gpu, Arc::clone(&colored_quad_pipeline), palette.selection);
        let cursor =
            Cursor::new_with_pipeline(gpu, Arc::clone(&colored_quad_pipeline), palette.cursor);
        let sticky_header = StickyHeader::new(
            shared.clone(),
            Arc::clone(&colored_quad_pipeline),
            palette,
            raster_scale,
        );
        let scrollbar = Scrollbar::new_with_pipelines(
            gpu,
            scrollbar_pipeline,
            Arc::clone(&colored_quad_pipeline),
            snap,
            &viewport,
        );
        let images = ImageLayer::new_shared(gpu.device(), image_cache);

        Ok(Self {
            shared,
            last_font_revision,
            viewport,
            background,
            text,
            boxes,
            decoration,
            highlights: super::highlight::Highlights::new(gpu, colored_quad_pipeline),
            images,
            selection,
            last_visible_selection: None,
            last_block_cursor_cover: None,
            last_preedit_spans: Vec::new(),
            cursor,
            sticky_header,
            scrollbar,
            palette,
            raster_scale,
            grid: (snap.rows, snap.cols),
            prev_cells: Some(snap.cells.clone()),
            prev_view_start: snap.view_start_generation(),
            prev_is_alt: snap.is_alt,
            prev_palette: palette,
            clip_uniform,
        })
    }

    pub fn shared_resources(&self) -> &SharedTerminalRenderResources {
        &self.shared
    }

    pub fn sync_shared_fonts(&mut self) {
        let (font_rev, metrics) = {
            let state = self.shared.inner.borrow();
            (state.font_revision, state.metrics)
        };
        if self.last_font_revision == font_rev {
            return;
        }
        self.last_font_revision = font_rev;
        self.viewport.cell_width = metrics.cell_width;
        self.viewport.line_height = metrics.line_height;
        self.text.sync_shared_fonts();
        self.decoration.set_metrics(metrics);
        self.background.invalidate_projection();
        self.boxes.invalidate_projection();
        self.highlights.invalidate_projection();
        self.images.invalidate_draws();
        self.selection.invalidate_projection();
        self.cursor.invalidate_projection();
        self.sticky_header.sync_shared_fonts();
    }
    /// Installs a prepared replacement for single-renderer callers.
    pub fn replace_fonts(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
        update: &TerminalProjection,
    ) -> anyhow::Result<()> {
        *self = self.prepare_fonts(gpu, fonts, update)?;
        Ok(())
    }
    /// Prepare a replacement projection before committing a font/fallback session.
    /// Detached preparation lets the application validate all sessions before publication.
    pub fn prepare_fonts(
        &self,
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
        update: &TerminalProjection,
    ) -> anyhow::Result<Self> {
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        // Candidate resources may fail GPU validation/allocation even after the
        // CPU preflight. Scope every preparation error and publish only afterwards.
        super::gpu::with_error_scopes(
            gpu.device(),
            "terminal font resource preparation failed",
            || {
                let mut viewport = self.viewport;
                viewport.cell_width = metrics.cell_width;
                viewport.line_height = metrics.line_height;
                let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics)?;
                let mut replacement = Self::new_with_shared_viewport(
                    gpu,
                    viewport,
                    shared,
                    update,
                    self.raster_scale,
                )?;
                anyhow::ensure!(
                    replacement.prepare(gpu, update, false),
                    "invalid replacement grid projection"
                );
                Ok(replacement)
            },
        )
    }

    /// Refresh DPI-dependent sequence resources without changing physical font
    /// metrics or rebuilding the ordinary-text atlas and GPU pipelines. A new
    /// presentation revision invalidates sequence successes and failures together.
    pub fn sync_raster_scale(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        scale: f32,
        update: &TerminalProjection,
    ) -> anyhow::Result<bool> {
        validate_raster_scale(scale)?;
        if self.raster_scale == scale {
            return Ok(false);
        }
        anyhow::ensure!(
            self.can_prepare(gpu, update),
            "invalid terminal raster projection"
        );
        self.text.sync_raster_scale(scale);
        self.sticky_header.sync_raster_scale(scale);
        self.raster_scale = scale;
        let prepared = self.prepare(gpu, update, false);
        debug_assert!(prepared);
        Ok(true)
    }

    pub fn sync_palette(&mut self, palette: Palette) {
        if self.palette == palette {
            return;
        }
        self.palette = palette;
        self.background.set_palette(palette);
        self.text.set_palette(palette);
        self.boxes.set_palette(palette);
        self.decoration.set_palette(palette);
        self.cursor.set_color(palette.cursor);
        self.selection.set_color(palette.selection);
        self.sticky_header.sync_palette(palette);
    }

    pub fn set_unfocused_cursor_style(&mut self, style: crate::model::UnfocusedCursorStyle) {
        self.cursor.set_unfocused_style(style);
    }

    /// Returns false for a rejected target, leaving the valid projection intact.
    pub fn sync_viewport(&mut self, viewport: RenderViewport, grid_changed: bool) -> bool {
        // Malformed records must not replace the last valid projection. A zero
        // target is a skipped frame, not a reason to normalize vertices by zero.
        if !valid_projection(&viewport, self.grid, self.metrics()) {
            return false;
        }
        let prev = self.viewport;
        let viewport_changed = prev != viewport;
        if viewport_changed || grid_changed {
            let metrics_changed = prev.cell_width != viewport.cell_width
                || prev.line_height != viewport.line_height
                || prev.padding != viewport.padding;
            self.viewport = viewport;
            // Background and Text store allocation-relative pixels and apply
            // `ViewportUniform` in VS, so origin/surface-size resizes with the
            // same cell metrics and grid never rebuild per-cell GPU buffers.
            if grid_changed || metrics_changed {
                self.background.invalidate_projection();
                self.text.invalidate_projection();
            }
            self.boxes.invalidate_projection();
            self.decoration.invalidate_projection();
            self.highlights.invalidate_projection();
            self.images.invalidate_draws();
            self.selection.invalidate_projection();
            self.cursor.invalidate_projection();
            self.sticky_header.invalidate_projection();
        }
        true
    }

    pub fn raster_scale(&self) -> f32 {
        self.raster_scale
    }

    /// Grid represented by the last prepared GPU projection, not the latest
    /// allocation viewport (which can change before a reader ACK is admitted).
    pub fn grid_size(&self) -> crate::TerminalSize {
        crate::TerminalSize {
            rows: self.grid.0,
            cols: self.grid.1,
        }
    }

    pub fn viewport(&self) -> RenderViewport {
        self.viewport
    }

    fn can_prepare(&self, gpu: TerminalGpuAccess<'_>, update: &TerminalProjection) -> bool {
        let snap = &update.snapshot;
        supports_snapshot_slots(gpu.device(), snap)
            && valid_projection(&self.viewport, (snap.rows, snap.cols), self.metrics())
    }

    /// Spans must come from the active engine's validated current-geometry projection.
    pub fn prepare_highlights(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        spans: &[crate::read_model::CellSpan],
    ) {
        self.highlights.prepare(gpu, spans, self.viewport);
    }

    /// Prepares highlight quads with an explicit RGBA color (used by Quick Select).
    pub fn prepare_highlights_with_color(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        spans: &[crate::read_model::CellSpan],
        color: [f32; 4],
    ) {
        self.highlights
            .prepare_with_color(gpu, spans, self.viewport, color);
    }

    /// Prepares transient Quick Select hint cells directly in the terminal grid.
    pub fn prepare_quick_select_cells(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        cells: &[crate::quick_select::QuickSelectHintCell],
    ) {
        self.text.prepare_quick_select(gpu, cells, &self.viewport);
    }

    /// Sets transient hover-underline spans (for implicit Ctrl+hover URLs).
    /// Marks the decoration layer dirty only when the ranges change.
    pub fn set_hover_underline(&mut self, ranges: &[DirtyRange]) {
        self.decoration.set_hover_underline(ranges);
    }

    /// Reports whether the decoration layer requires re-preparation on the next draw.
    pub fn has_pending_decoration_update(&self) -> bool {
        self.decoration.is_dirty()
    }

    /// Uploads missing static Kitty images within the `128 MiB` VRAM LRU cache and stages quads.
    pub fn prepare_images(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        descriptors: &[ImagePlacementDescriptor],
        resolve_image: impl FnMut(u32, u64) -> Option<Arc<DecodedImage>>,
    ) {
        self.images
            .prepare(gpu, descriptors, &self.viewport, resolve_image);
    }

    /// Drops cached GPU textures whose `(image_id, revision)` are no longer live.
    pub fn retain_images(&mut self, keep: impl FnMut(u32, u64) -> bool) {
        self.images.retain_images(keep);
    }

    /// Releases all GPU-resident image textures and staged quads.
    pub fn clear_images(&mut self) {
        self.images.clear();
    }

    /// Total GPU texture memory currently resident in `ImageLayer`.
    pub fn image_vram_bytes(&self) -> usize {
        self.images.vram_bytes()
    }

    /// Prepare every retained GPU layer from one coherent, read-only engine update.
    /// A true return leaves the projection sufficient for a subsequent draw.
    /// On false, the caller must not draw/acknowledge this update.
    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        update: &TerminalProjection,
        blink_visible: bool,
    ) -> bool {
        self.prepare_with_focus(gpu, update, blink_visible, true)
    }

    /// Prepare every retained GPU layer with explicit pane focus state for cursor visibility.
    pub fn prepare_with_focus(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        update: &TerminalProjection,
        blink_visible: bool,
        focused: bool,
    ) -> bool {
        self.sync_shared_fonts();
        let snap = &update.snapshot;
        if !self.can_prepare(gpu, update) {
            return false;
        }
        let grid_unchanged = self.grid == (snap.rows, snap.cols);
        self.grid = (snap.rows, snap.cols);
        self.sync_palette(update.appearance.palette());
        let viewport = self.viewport;
        self.clip_uniform.sync_uniform(
            gpu,
            super::gpu::ViewportUniform::from_viewport_ext(
                &viewport,
                0,
                0,
                0,
                false,
                gpu.format().is_srgb(),
            ),
        );
        let dirty_ranges = update_dirty_ranges(update);
        let cursor_color = super::cursor::resolve_cursor_color(
            &update.appearance.palette(),
            update.copy_mode.as_ref(),
        );
        self.cursor.set_color(cursor_color);
        let block_cover = Cursor::compute_block_cover(
            snap,
            update.preedit.is_some(),
            blink_visible,
            focused,
            cursor_color,
            &update.appearance.palette(),
        );
        let visible_selection = update
            .selection
            .and_then(|bounds| VisibleSelection::from_snapshot(snap, bounds));
        let preedit_layout = update.preedit.as_ref().filter(|p| !p.is_empty()).map(|p| {
            crate::layout::layout_preedit(p, (snap.cursor_x, snap.cursor_y), snap.rows, snap.cols)
        });
        let next_preedit_spans = preedit_layout
            .as_ref()
            .map(|layout| layout.spans.as_slice())
            .unwrap_or(&[]);
        let selection_changed = visible_selection != self.last_visible_selection;
        let block_cursor_changed = block_cover != self.last_block_cursor_cover;
        let preedit_changed = next_preedit_spans != self.last_preedit_spans.as_slice();
        let foreground_dirty_ranges =
            if (selection_changed || block_cursor_changed || preedit_changed)
                && matches!(update.damage, UpdateDamage::Ranges(_))
            {
                let mut merged = dirty_ranges.to_vec();
                if selection_changed {
                    VisibleSelection::push_delta_dirty_ranges(
                        self.last_visible_selection,
                        visible_selection,
                        snap.rows,
                        snap.cols,
                        &mut merged,
                    );
                }
                if block_cursor_changed {
                    super::cursor::BlockCursorCover::push_delta_dirty_ranges(
                        self.last_block_cursor_cover,
                        block_cover,
                        snap.rows,
                        snap.cols,
                        &mut merged,
                    );
                }
                if preedit_changed {
                    crate::layout::push_preedit_delta_dirty_ranges(
                        &self.last_preedit_spans,
                        next_preedit_spans,
                        snap.rows,
                        snap.cols,
                        &mut merged,
                    );
                }
                std::borrow::Cow::Owned(merged)
            } else {
                std::borrow::Cow::Borrowed(dirty_ranges.as_ref())
            };
        let tint = update.appearance.clear_rgba(update.backdrop_available);
        let scroll_fast = if !selection_changed
            && !block_cursor_changed
            && !preedit_changed
            && !snap.is_alt
            && !self.prev_is_alt
            && self.prev_palette == update.appearance.palette()
            && grid_unchanged
            && !self.background.is_dirty()
            && let Some(prev) = &self.prev_cells
        {
            let next_start = snap.view_start_generation();
            let delta = next_start as i64 - self.prev_view_start as i64;
            if delta != 0 && delta.unsigned_abs() < snap.rows as u64 {
                let mut rows_dirty = Vec::new();
                for r in 0..snap.rows {
                    let old_r = r as i64 + delta;
                    let unchanged = old_r >= 0
                        && (old_r as usize) < snap.rows
                        && snap.cells.row_ptr_eq(r, prev, old_r as usize);
                    if !unchanged {
                        rows_dirty.push(r);
                    }
                }
                if rows_dirty.len() < snap.rows / 2 {
                    Some((delta, rows_dirty))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let scroll_fg_ranges: Option<Vec<DirtyRange>> = scroll_fast.as_ref().map(|(_, rows)| {
            rows.iter()
                .map(|&row| DirtyRange {
                    row,
                    start_col: 0,
                    end_col: snap.cols,
                })
                .collect()
        });
        {
            let mut state = self.shared.inner.borrow_mut();
            if let Some((delta, ref rows_dirty)) = scroll_fast {
                self.background.prepare_scrolled_with_staging(
                    gpu,
                    snap,
                    delta,
                    rows_dirty,
                    &viewport,
                    tint,
                    &mut state.colored_instance_staging,
                );
            } else {
                self.background.prepare_with_dirty_and_staging(
                    gpu,
                    snap,
                    &dirty_ranges,
                    &viewport,
                    tint,
                    &mut state.colored_instance_staging,
                );
            }
        }
        self.highlights.reproject_if_needed(gpu, viewport);
        self.selection.set_bounds(update.selection);
        self.selection
            .prepare_with_visible(gpu, Some(snap), visible_selection, &viewport);
        self.boxes.set_selection(visible_selection);
        self.boxes.set_block_cursor(block_cover);
        self.boxes.set_preedit_spans(next_preedit_spans);
        let box_ranges = match (&scroll_fg_ranges, self.boxes.is_empty()) {
            (Some(r), true) => r.as_slice(),
            _ => &foreground_dirty_ranges,
        };
        self.boxes
            .prepare_with_dirty(gpu, snap, box_ranges, &viewport);
        // Prepare sticky header and duration pills before the main text layer so
        // shared-atlas additions are visible on the single text prepare pass.
        let scrollbar_visible = !snap.is_alt && snap.scroll_count > 0;
        self.sticky_header.prepare(
            gpu,
            update.sticky_prompt.as_ref(),
            snap.cols,
            update.appearance.palette(),
            &viewport,
            scrollbar_visible,
        );
        self.text.prepare_command_durations(
            gpu,
            snap,
            &update.command_durations,
            &viewport,
            scrollbar_visible,
        );
        // Sample atlas revisions after both overlays prepare so glyphs added by
        // command durations do not trigger a redundant re-prepare of both layers.
        let after_overlay_scalar_rev = self.shared.scalar_atlas_revision();
        let after_overlay_color_rev = self.shared.color_atlas_revision();
        self.text.set_selection(visible_selection);
        self.text.set_block_cursor(block_cover);
        self.text.prepare_with_preedit_layout(
            gpu,
            super::text::TextPrepareInput {
                snap,
                dirty_ranges: &foreground_dirty_ranges,
                viewport: &viewport,
                preedit: update.preedit.as_ref(),
                preedit_layout: preedit_layout.as_ref(),
                precomputed_scroll: scroll_fast.as_ref().map(|(d, r)| (*d, r.as_slice())),
            },
        );
        self.decoration.set_selection(visible_selection);
        self.decoration.set_block_cursor(block_cover);
        self.decoration.set_preedit_spans(next_preedit_spans);
        let dec_ranges = match (&scroll_fg_ranges, self.decoration.is_empty()) {
            (Some(r), true) => r.as_slice(),
            _ => &foreground_dirty_ranges,
        };
        self.decoration
            .prepare_with_dirty(gpu, snap, dec_ranges, &viewport);
        self.prev_cells = Some(snap.cells.clone());
        self.prev_view_start = snap.view_start_generation();
        self.prev_is_alt = snap.is_alt;
        self.prev_palette = update.appearance.palette();
        self.last_visible_selection = visible_selection;
        self.last_block_cursor_cover = block_cover;
        if let Some(layout) = preedit_layout {
            self.last_preedit_spans = layout.spans;
        } else {
            self.last_preedit_spans.clear();
        }
        self.cursor.prepare_with_focus(
            gpu,
            Some(snap),
            &viewport,
            update.preedit.is_some(),
            blink_visible,
            focused,
        );
        if self.shared.scalar_atlas_revision() != after_overlay_scalar_rev
            || self.shared.color_atlas_revision() != after_overlay_color_rev
        {
            self.sticky_header.prepare(
                gpu,
                update.sticky_prompt.as_ref(),
                snap.cols,
                update.appearance.palette(),
                &viewport,
                scrollbar_visible,
            );
            self.text.prepare_command_durations(
                gpu,
                snap,
                &update.command_durations,
                &viewport,
                scrollbar_visible,
            );
        }
        self.scrollbar.prepare_with_marks(
            gpu,
            Some(snap),
            &update.scrollbar_marks,
            update.appearance.palette(),
            &viewport,
        );
        true
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let clip = self.clip_uniform.bind_group();
        self.background.draw(pass);
        pass.set_bind_group(1, clip, &[]);
        self.images.draw_below_text(pass);
        pass.set_bind_group(0, clip, &[]);
        self.highlights.draw(pass);
        self.selection.draw(pass);
        self.cursor.draw_below_text(pass);
        self.boxes.draw(pass);
        pass.set_bind_group(1, clip, &[]);
        self.text.draw_cells(pass);
        pass.set_bind_group(0, clip, &[]);
        self.decoration.draw(pass);
        pass.set_bind_group(1, clip, &[]);
        self.images.draw_above_text(pass);
        self.text.draw_command_durations(pass);
        self.text.draw_ime(pass);
        self.text.draw_quick_select(pass);
        pass.set_bind_group(0, clip, &[]);
        self.cursor.draw_above_text(pass);
        self.sticky_header.draw_with_clip(pass, clip);
        self.scrollbar.draw_with_clip(pass, clip);
    }

    #[cfg(test)]
    pub(super) fn text_for_test(&self) -> &Text {
        &self.text
    }
    #[cfg(test)]
    pub(super) fn text_mut_for_test(&mut self) -> &mut Text {
        &mut self.text
    }
    #[cfg(test)]
    pub(super) fn decoration_for_test(&self) -> &Decoration {
        &self.decoration
    }
    #[cfg(test)]
    pub(super) fn background_for_test(&self) -> &Background {
        &self.background
    }
    #[cfg(test)]
    pub(super) fn boxes_for_test(&self) -> &BoxDrawing {
        &self.boxes
    }
    #[cfg(test)]
    pub(super) fn sticky_header_for_test(&self) -> &StickyHeader {
        &self.sticky_header
    }

    /// Read-only diagnostics without exposing independently mutable layers.
    pub fn presentation_stats(&self) -> super::text::PresentationStats {
        self.text.presentation_stats()
    }

    pub fn metrics(&self) -> &TextMetrics {
        self.text.metrics()
    }
}

/// Other retained layers still use f32 pixel arithmetic. Do not publish a
/// projection whose cell/baseline or NDC arithmetic would overflow those layers.
fn valid_projection(view: &RenderViewport, grid: (usize, usize), metrics: &TextMetrics) -> bool {
    if !view.is_drawable() {
        return false;
    }
    let (rows, cols) = grid;
    let x = f64::from(view.allocation_origin.0) + f64::from(view.padding);
    let y = f64::from(view.allocation_origin.1) + f64::from(view.padding);
    let right = x + cols as f64 * f64::from(view.cell_width);
    let bottom = y + rows as f64 * f64::from(view.line_height) + f64::from(metrics.ascent);
    let limit = f64::from(f32::MAX) / 4.0;
    [x, y, right, bottom].into_iter().all(|v| v.abs() < limit)
        && [x, right]
            .into_iter()
            .all(|v| v.abs() / f64::from(view.surface_size.0) < limit)
        && [y, bottom]
            .into_iter()
            .all(|v| v.abs() / f64::from(view.surface_size.1) < limit)
}

fn supports_snapshot_slots(device: &wgpu::Device, snap: &crate::TerminalSnapshot) -> bool {
    let max_buffer_size = device.limits().max_buffer_size;
    super::decoration::slot_count(snap, max_buffer_size).is_some()
        && super::box_drawing::slot_count(snap, max_buffer_size).is_some()
}

/// Translate explicit full damage into complete ranges for the existing layer upload policy.
fn update_dirty_ranges(update: &TerminalProjection) -> std::borrow::Cow<'_, [DirtyRange]> {
    match &update.damage {
        UpdateDamage::Ranges(ranges) => std::borrow::Cow::Borrowed(ranges),
        UpdateDamage::FullUpload => std::borrow::Cow::Owned(
            (0..update.snapshot.rows)
                .map(|row| DirtyRange {
                    row,
                    start_col: 0,
                    end_col: update.snapshot.cols,
                })
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests;
