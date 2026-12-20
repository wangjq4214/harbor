use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use harbor_text::{FontBook, GlyphAtlas, TextMetrics};

use super::gpu::{self, ColoredVertex, TerminalGpuAccess, TexturedVertex};
use super::image::{MAX_GPU_IMAGE_VRAM_BYTES, SharedImageCache};
use super::scrollbar::Scrollbar;
use super::sequence::SharedColorAtlas;
use super::text::{GpuGlyphAtlas, Text};

/// Pre-validated replacement font bundle prepared before atomic publication.
pub struct PreparedFontSwap {
    fonts: FontBook,
    metrics: TextMetrics,
    scalar_atlas: GlyphAtlas,
    scalar_gpu: GpuGlyphAtlas,
}

pub(super) struct SharedRenderState {
    pub fonts: FontBook,
    pub metrics: TextMetrics,
    pub font_revision: u64,
    pub scalar_atlas: GlyphAtlas,
    pub scalar_gpu: GpuGlyphAtlas,
    pub color: Rc<RefCell<SharedColorAtlas>>,
    pub colored_quad_pipeline: Arc<wgpu::RenderPipeline>,
    pub text_bind_group_layout: wgpu::BindGroupLayout,
    pub text_pipeline: Arc<wgpu::RenderPipeline>,
    pub scrollbar_pipeline: Arc<wgpu::RenderPipeline>,
    pub image_cache: Rc<RefCell<SharedImageCache>>,
    pub colored_staging: Vec<ColoredVertex>,
    pub textured_staging: Vec<TexturedVertex>,
    pub requested_chars: Vec<char>,
}

/// Window-level render resources shared across all terminal panes on the UI thread.
#[derive(Clone)]
pub struct SharedTerminalRenderResources {
    pub(super) inner: Rc<RefCell<SharedRenderState>>,
}

impl SharedTerminalRenderResources {
    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
        metrics: TextMetrics,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            super::decoration::valid_metrics(&metrics),
            "invalid terminal text metrics"
        );
        let text_bind_group_layout = gpu::create_texture_bind_group_layout(gpu.device());
        let text_pipeline = Arc::new(Text::create_pipeline(
            gpu.device(),
            gpu.format(),
            &text_bind_group_layout,
        ));
        let colored_quad_pipeline = Arc::new(gpu::create_colored_quad_pipeline(
            gpu.device(),
            gpu.format(),
            "terminal colored-quad pipeline",
        ));
        let scrollbar_pipeline = Scrollbar::create_shared_pipeline(gpu.device(), gpu.format());
        let scalar_atlas = GlyphAtlas::new();
        let scalar_gpu = GpuGlyphAtlas::new(
            gpu.device(),
            gpu.queue(),
            &text_bind_group_layout,
            &scalar_atlas,
        );
        let color = Rc::new(RefCell::new(SharedColorAtlas::default()));
        let image_cache = Rc::new(RefCell::new(SharedImageCache::new(
            gpu.device(),
            gpu.format(),
            MAX_GPU_IMAGE_VRAM_BYTES,
        )));

        Ok(Self {
            inner: Rc::new(RefCell::new(SharedRenderState {
                fonts,
                metrics,
                font_revision: 0,
                scalar_atlas,
                scalar_gpu,
                color,
                colored_quad_pipeline,
                text_bind_group_layout,
                text_pipeline,
                scrollbar_pipeline,
                image_cache,
                colored_staging: Vec::new(),
                textured_staging: Vec::new(),
                requested_chars: Vec::new(),
            })),
        })
    }

    pub fn metrics(&self) -> TextMetrics {
        self.inner.borrow().metrics
    }

    pub fn font_revision(&self) -> u64 {
        self.inner.borrow().font_revision
    }

    pub fn scalar_atlas_revision(&self) -> u64 {
        self.inner.borrow().scalar_atlas.revision()
    }

    pub fn scalar_atlas_side(&self) -> u32 {
        self.inner.borrow().scalar_atlas.side()
    }

    pub fn color_atlas_revision(&self) -> u64 {
        self.inner.borrow().color.borrow().atlas.revision
    }

    pub fn color_atlas_side(&self) -> u32 {
        self.inner.borrow().color.borrow().atlas.side()
    }

    pub fn image_vram_bytes(&self) -> usize {
        self.inner.borrow().image_cache.borrow().vram_bytes()
    }

    pub fn invalidate_presentations(&self) {
        self.inner.borrow().fonts.invalidate_presentations();
    }

    /// Prepares one replacement font bundle without mutating the active shared resources.
    pub fn prepare_font_swap(
        &self,
        gpu: TerminalGpuAccess<'_>,
        fonts: FontBook,
    ) -> anyhow::Result<PreparedFontSwap> {
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        anyhow::ensure!(
            super::decoration::valid_metrics(&metrics),
            "invalid terminal text metrics"
        );
        let allocation = gpu
            .device()
            .push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = gpu.device().push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = gpu.device().push_error_scope(wgpu::ErrorFilter::Validation);

        let (scalar_atlas, scalar_gpu) = {
            let state = self.inner.borrow();
            let scalar_atlas = GlyphAtlas::new();
            let scalar_gpu = GpuGlyphAtlas::new(
                gpu.device(),
                gpu.queue(),
                &state.text_bind_group_layout,
                &scalar_atlas,
            );
            (scalar_atlas, scalar_gpu)
        };

        let mut gpu_error = None;
        for scope in [validation, internal, allocation] {
            if let Some(error) = pollster::block_on(scope.pop()) {
                gpu_error = Some(error);
            }
        }
        if let Some(error) = gpu_error {
            anyhow::bail!("shared terminal font resource preparation failed: {error}");
        }

        Ok(PreparedFontSwap {
            fonts,
            metrics,
            scalar_atlas,
            scalar_gpu,
        })
    }

    /// Commits a previously prepared font swap atomically across all panes sharing this bundle.
    pub fn commit_font_swap(&self, swap: PreparedFontSwap) {
        let mut state = self.inner.borrow_mut();
        state.fonts = swap.fonts;
        state.metrics = swap.metrics;
        state.scalar_atlas = swap.scalar_atlas;
        state.scalar_gpu = swap.scalar_gpu;
        {
            let mut color = state.color.borrow_mut();
            color.atlas.clear_all();
            color.gpu = None;
        }
        state.font_revision = state
            .font_revision
            .checked_add(1)
            .expect("shared font revision overflow");
    }

    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}
