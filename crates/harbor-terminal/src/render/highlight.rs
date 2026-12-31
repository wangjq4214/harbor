use super::gpu::{PackedColoredVertex, TerminalGpuAccess, VertexBuffer};
use crate::read_model::CellSpan;
use crate::render::RenderViewport;
use std::sync::Arc;

const SEARCH_HIGHLIGHT_COLOR: [f32; 4] = [1.0, 0.65, 0.05, 0.3];

/// Prepared current-geometry overlay, independent of terminal cells/SGR/selection.
pub(super) struct Highlights {
    pipeline: Arc<wgpu::RenderPipeline>,
    quads: VertexBuffer<PackedColoredVertex>,
    spans: Vec<CellSpan>,
    color: [f32; 4],
    viewport: Option<RenderViewport>,
}

impl Highlights {
    pub fn new(gpu: TerminalGpuAccess<'_>, pipeline: Arc<wgpu::RenderPipeline>) -> Self {
        Self {
            pipeline,
            quads: VertexBuffer::new(gpu.device()),
            spans: Vec::new(),
            color: SEARCH_HIGHLIGHT_COLOR,
            viewport: None,
        }
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        spans: &[CellSpan],
        viewport: RenderViewport,
    ) {
        self.prepare_with_color(gpu, spans, viewport, SEARCH_HIGHLIGHT_COLOR);
    }

    pub fn prepare_with_color(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        spans: &[CellSpan],
        viewport: RenderViewport,
        color: [f32; 4],
    ) {
        if self.spans == spans && self.viewport == Some(viewport) && self.color == color {
            return;
        }
        self.spans = spans.to_vec();
        self.color = color;
        self.viewport = Some(viewport);
        let (sw, sh) = viewport.surface_dimensions();
        let mut vertices = Vec::with_capacity(spans.len() * 6);
        for span in spans {
            if span.start_col >= span.end_col {
                continue;
            }
            let (left, top, _, bottom) = viewport.cell_bounds(span.row, span.start_col);
            let (_, _, right, _) = viewport.cell_bounds(span.row, span.end_col - 1);
            vertices.extend_from_slice(&PackedColoredVertex::from_pixel_rect(
                left, top, right, bottom, color, sw, sh,
            ));
        }
        self.quads.write(gpu, &vertices);
    }

    pub fn invalidate_projection(&mut self) {
        self.viewport = None;
    }

    pub fn reproject_if_needed(&mut self, gpu: TerminalGpuAccess<'_>, viewport: RenderViewport) {
        if self.viewport == Some(viewport) {
            return;
        }
        if self.spans.is_empty() {
            self.viewport = Some(viewport);
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        let color = self.color;
        self.prepare_with_color(gpu, &spans, viewport, color);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        self.quads.draw(pass, &self.pipeline, None);
    }
}

#[cfg(test)]
#[path = "highlight_tests.rs"]
mod tests;
