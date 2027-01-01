//! Terminal-layer GPU renderer for the pinned OSC 133 sticky prompt header.
//!
//! Composes existing `Background`, `BoxDrawing`, `Text` (sharing
//! `SharedTerminalRenderResources`), and `Decoration` layers over a clipped
//! header viewport with an opaque terminal-theme backing and a 1px bottom
//! separator line. GPU buffers are allocated lazily on first activation.

use std::sync::Arc;

use harbor_config::Palette;

use super::background::Background;
use super::box_drawing::BoxDrawing;
use super::decoration::Decoration;
use super::gpu::{self, PackedColoredVertex, TerminalGpuAccess};
use super::shared::SharedTerminalRenderResources;
use super::text::Text;
use crate::input::InputModes;
use crate::layout::RenderViewport;
use crate::model::{CursorShape, DirtyRange, TerminalSnapshot};
use crate::snapshot::{MAX_STICKY_PROMPT_ROWS, SnapshotCells, StickyPromptHeader};
use crate::sticky_geometry::{
    sticky_backing_tint, sticky_header_rect, sticky_header_viewport, sticky_separator_color,
    sticky_separator_y_bounds,
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct StickyUploadKey {
    row_count: usize,
    cols: usize,
    header_viewport: RenderViewport,
    scrollbar_visible: bool,
    palette: Palette,
    raster_scale_bits: u32,
    font_revision: u64,
    scalar_atlas_revision: u64,
    color_atlas_revision: u64,
}

struct StickyHeaderLayers {
    backing_buffer: wgpu::Buffer,
    background: Background,
    boxes: BoxDrawing,
    text: Text,
    decoration: Decoration,
    separator_buffer: wgpu::Buffer,
    last_key: Option<StickyUploadKey>,
    last_header: Option<Arc<StickyPromptHeader>>,
}

impl StickyHeaderLayers {
    fn new(
        gpu: TerminalGpuAccess<'_>,
        shared: &SharedTerminalRenderResources,
        snap: &TerminalSnapshot,
        header_viewport: &RenderViewport,
        palette: Palette,
        raster_scale: f32,
        colored_quad_pipeline: Arc<wgpu::RenderPipeline>,
    ) -> anyhow::Result<Self> {
        let transparent_tint = [0.0, 0.0, 0.0, 0.0];
        let (metrics, background) = {
            let mut state = shared.inner.borrow_mut();
            let colored_instance_pipeline = Arc::clone(&state.colored_instance_pipeline);
            let state = &mut *state;
            let background = Background::new_with_viewport_and_staging(
                gpu,
                colored_instance_pipeline,
                (&state.viewport_bind_group_layout, header_viewport),
                snap,
                transparent_tint,
                palette,
                &mut state.colored_instance_staging,
            );
            (state.metrics, background)
        };
        // Borrow on `shared.inner` is dropped before calling into `Text`.
        let text = Text::new_with_shared(
            gpu,
            shared.clone(),
            snap,
            header_viewport,
            palette,
            raster_scale,
        )?;
        let decoration = Decoration::new_with_viewport(
            gpu,
            Arc::clone(&colored_quad_pipeline),
            header_viewport,
            snap,
            metrics,
            palette,
        );
        let mut boxes = BoxDrawing::new(colored_quad_pipeline, palette);
        boxes.prepare_with_dirty(gpu, snap, &[], header_viewport);

        let empty_quad = [PackedColoredVertex::default(); 6];
        let backing_buffer = gpu::create_packed_colored_vertex_buffer(gpu.device(), &empty_quad);
        let separator_buffer = gpu::create_packed_colored_vertex_buffer(gpu.device(), &empty_quad);

        Ok(Self {
            backing_buffer,
            background,
            boxes,
            text,
            decoration,
            separator_buffer,
            last_key: None,
            last_header: None,
        })
    }
}

/// Lazily allocated terminal-layer sticky prompt header overlay.
pub(crate) struct StickyHeader {
    shared: SharedTerminalRenderResources,
    colored_quad_pipeline: Arc<wgpu::RenderPipeline>,
    palette: Palette,
    raster_scale: f32,
    layers: Option<StickyHeaderLayers>,
    active: bool,
    dirty: bool,
}

impl StickyHeader {
    pub(crate) fn new(
        shared: SharedTerminalRenderResources,
        colored_quad_pipeline: Arc<wgpu::RenderPipeline>,
        palette: Palette,
        raster_scale: f32,
    ) -> Self {
        Self {
            shared,
            colored_quad_pipeline,
            palette,
            raster_scale,
            layers: None,
            active: false,
            dirty: true,
        }
    }

    #[cfg(test)]
    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    #[cfg(test)]
    pub(super) fn duration_pill_count(&self) -> usize {
        if !self.active {
            return 0;
        }
        self.layers
            .as_ref()
            .map_or(0, |layers| layers.text.command_duration_pill_count())
    }

    pub(crate) fn sync_shared_fonts(&mut self) {
        if let Some(layers) = self.layers.as_mut() {
            let metrics = self.shared.metrics();
            layers.text.sync_shared_fonts();
            layers.decoration.set_metrics(metrics);
            layers.background.invalidate_projection();
            layers.boxes.invalidate_projection();
            layers.last_key = None;
            self.dirty = true;
        }
    }

    pub(crate) fn sync_palette(&mut self, palette: Palette) {
        if self.palette == palette {
            return;
        }
        self.palette = palette;
        if let Some(layers) = self.layers.as_mut() {
            layers.background.set_palette(palette);
            layers.text.set_palette(palette);
            layers.boxes.set_palette(palette);
            layers.decoration.set_palette(palette);
            layers.last_key = None;
        }
        self.dirty = true;
    }

    pub(crate) fn sync_raster_scale(&mut self, scale: f32) {
        if self.raster_scale == scale {
            return;
        }
        self.raster_scale = scale;
        if let Some(layers) = self.layers.as_mut() {
            layers.text.sync_raster_scale(scale);
            layers.last_key = None;
        }
        self.dirty = true;
    }

    pub(crate) fn invalidate_projection(&mut self) {
        if let Some(layers) = self.layers.as_mut() {
            layers.background.invalidate_projection();
            layers.boxes.invalidate_projection();
            layers.text.invalidate_projection();
            layers.decoration.invalidate_projection();
            layers.last_key = None;
        }
        self.dirty = true;
    }

    pub(crate) fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        header: Option<&Arc<StickyPromptHeader>>,
        expected_cols: usize,
        palette: Palette,
        viewport: &RenderViewport,
        scrollbar_visible: bool,
    ) {
        self.sync_palette(palette);
        let Some(header) = header else {
            self.active = false;
            return;
        };
        let row_count = header.rows.len();
        if row_count == 0
            || row_count > MAX_STICKY_PROMPT_ROWS
            || expected_cols == 0
            || header.cols != expected_cols
            || header.rows.iter().any(|row| row.len() != expected_cols)
        {
            self.active = false;
            return;
        }
        let Some(header_rect) = sticky_header_rect(row_count, viewport) else {
            self.active = false;
            return;
        };
        let Some(header_viewport) = sticky_header_viewport(row_count, viewport) else {
            self.active = false;
            return;
        };
        let font_revision = self.shared.font_revision();
        let mut next_key = StickyUploadKey {
            row_count,
            cols: expected_cols,
            header_viewport,
            scrollbar_visible,
            palette,
            raster_scale_bits: self.raster_scale.to_bits(),
            font_revision,
            scalar_atlas_revision: self.shared.scalar_atlas_revision(),
            color_atlas_revision: self.shared.color_atlas_revision(),
        };
        if !self.dirty
            && let Some(layers) = self.layers.as_ref()
            && layers.last_key == Some(next_key)
            && layers
                .last_header
                .as_ref()
                .is_some_and(|prev| Arc::ptr_eq(prev, header) || prev.as_ref() == header.as_ref())
        {
            self.active = true;
            return;
        }

        let flat_cells: Vec<_> = header
            .rows
            .iter()
            .flat_map(|row| row.iter())
            .cloned()
            .collect();
        let snap = TerminalSnapshot {
            rows: row_count,
            cols: expected_cols,
            cells: SnapshotCells::from_grid(flat_cells, expected_cols),
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: false,
            cursor_blink: false,
            cursor_shape: CursorShape::Block,
            scroll_count: 0,
            view_offset: 0,
            history_start: header.start_generation,
            wrapped: vec![false; row_count],
            is_alt: false,
            input_modes: InputModes::default(),
            dirty_ranges: Vec::new(),
        };

        if self.layers.is_none() {
            match StickyHeaderLayers::new(
                gpu,
                &self.shared,
                &snap,
                &header_viewport,
                palette,
                self.raster_scale,
                Arc::clone(&self.colored_quad_pipeline),
            ) {
                Ok(layers) => self.layers = Some(layers),
                Err(error) => {
                    tracing::warn!(%error, "failed to initialize sticky prompt header layers");
                    self.active = false;
                    return;
                }
            }
        }

        let Some(layers) = self.layers.as_mut() else {
            self.active = false;
            return;
        };

        let dirty_ranges: Vec<DirtyRange> = (0..row_count)
            .map(|row| DirtyRange {
                row,
                start_col: 0,
                end_col: expected_cols,
            })
            .collect();
        let tint = sticky_backing_tint(palette);
        let transparent_tint = [0.0, 0.0, 0.0, 0.0];
        layers.background.set_palette(palette);
        layers.background.invalidate_projection();
        {
            let mut state = self.shared.inner.borrow_mut();
            layers.background.prepare_with_dirty_and_staging(
                gpu,
                &snap,
                &dirty_ranges,
                &header_viewport,
                transparent_tint,
                &mut state.colored_instance_staging,
            );
        }
        // Borrow on `shared.inner` is dropped before calling into `Text`.
        layers.boxes.set_palette(palette);
        layers.boxes.invalidate_projection();
        layers
            .boxes
            .prepare_with_dirty(gpu, &snap, &dirty_ranges, &header_viewport);
        layers.text.set_palette(palette);
        layers.text.invalidate_projection();
        layers
            .text
            .prepare_with_dirty(gpu, &snap, &dirty_ranges, &header_viewport, None);
        layers.decoration.set_palette(palette);
        layers.decoration.invalidate_projection();
        layers
            .decoration
            .prepare_with_dirty(gpu, &snap, &dirty_ranges, &header_viewport);

        let sticky_duration =
            header
                .duration_ms
                .map(|duration_ms| crate::types::VisibleCommandDuration {
                    row: 0,
                    duration_ms,
                    status: header
                        .duration_status
                        .unwrap_or(crate::types::CommandDurationStatus::Neutral),
                });
        let sticky_durations = sticky_duration.as_slice();
        layers.text.prepare_command_durations(
            gpu,
            &snap,
            sticky_durations,
            &header_viewport,
            scrollbar_visible,
        );

        let (surf_w, surf_h) = viewport.surface_dimensions();
        let backing_verts = PackedColoredVertex::from_pixel_rect(
            header_rect[0],
            header_rect[1],
            header_rect[2],
            header_rect[3],
            tint,
            surf_w,
            surf_h,
        );
        gpu.write_buffer(
            &layers.backing_buffer,
            0,
            bytemuck::cast_slice(&backing_verts),
        );
        let sep_color = sticky_separator_color(palette);
        let [sep_top, sep_bottom] = sticky_separator_y_bounds(header_rect, viewport);
        let sep_verts = PackedColoredVertex::from_pixel_rect(
            header_rect[0],
            sep_top,
            header_rect[2],
            sep_bottom,
            sep_color,
            surf_w,
            surf_h,
        );
        gpu.write_buffer(
            &layers.separator_buffer,
            0,
            bytemuck::cast_slice(&sep_verts),
        );

        next_key.scalar_atlas_revision = self.shared.scalar_atlas_revision();
        next_key.color_atlas_revision = self.shared.color_atlas_revision();
        layers.last_key = Some(next_key);
        layers.last_header = Some(Arc::clone(header));
        self.active = true;
        self.dirty = false;
    }

    pub(crate) fn draw_with_clip(&self, pass: &mut wgpu::RenderPass, clip_group: &wgpu::BindGroup) {
        if !self.active {
            return;
        }
        let Some(layers) = self.layers.as_ref() else {
            return;
        };
        pass.set_bind_group(0, clip_group, &[]);
        pass.set_pipeline(&self.colored_quad_pipeline);
        pass.set_vertex_buffer(0, layers.backing_buffer.slice(..));
        pass.draw(0..6, 0..1);
        layers.background.draw(pass);
        pass.set_bind_group(0, clip_group, &[]);
        layers.boxes.draw(pass);
        pass.set_bind_group(1, clip_group, &[]);
        layers.text.draw_cells(pass);
        pass.set_bind_group(0, clip_group, &[]);
        layers.decoration.draw(pass);
        layers.text.draw_command_durations(pass);
        pass.set_bind_group(0, clip_group, &[]);
        pass.set_pipeline(&self.colored_quad_pipeline);
        pass.set_vertex_buffer(0, layers.separator_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }
}
