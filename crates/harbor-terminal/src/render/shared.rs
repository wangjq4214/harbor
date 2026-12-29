use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use harbor_text::{FontBook, GlyphAtlas, TextMetrics};

use super::gpu::{self, ColoredInstance, TerminalGpuAccess, TexturedInstance};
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
    pub colored_instance_pipeline: Arc<wgpu::RenderPipeline>,
    pub viewport_bind_group_layout: wgpu::BindGroupLayout,
    pub text_bind_group_layout: wgpu::BindGroupLayout,
    pub text_pipeline: Arc<wgpu::RenderPipeline>,
    pub text_instance_pipeline: Arc<wgpu::RenderPipeline>,
    pub scrollbar_pipeline: Arc<wgpu::RenderPipeline>,
    pub image_cache: Rc<RefCell<SharedImageCache>>,
    pub colored_instance_staging: Vec<ColoredInstance>,
    pub textured_instance_staging: Vec<TexturedInstance>,
    pub requested_chars: Vec<(char, harbor_text::FontStyle)>,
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
        let viewport_bind_group_layout = gpu::create_viewport_bind_group_layout(gpu.device());
        let text_bind_group_layout = gpu::create_texture_bind_group_layout(gpu.device());
        let text_pipeline = Arc::new(Text::create_pipeline(
            gpu.device(),
            gpu.format(),
            &text_bind_group_layout,
        ));
        let text_instance_pipeline = Arc::new(gpu::create_glyph_instance_pipeline(
            gpu.device(),
            gpu.format(),
            &text_bind_group_layout,
            &viewport_bind_group_layout,
        ));
        let colored_quad_pipeline = Arc::new(gpu::create_colored_quad_pipeline(
            gpu.device(),
            gpu.format(),
            "terminal colored-quad pipeline",
        ));
        let colored_instance_pipeline = Arc::new(gpu::create_colored_instance_pipeline(
            gpu.device(),
            gpu.format(),
            &viewport_bind_group_layout,
            "terminal colored-instance pipeline",
        ));
        let scrollbar_pipeline = Scrollbar::create_shared_pipeline(gpu.device(), gpu.format());
        let scalar_atlas = GlyphAtlas::for_terminal();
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
                colored_instance_pipeline,
                viewport_bind_group_layout,
                text_bind_group_layout,
                text_pipeline,
                text_instance_pipeline,
                scrollbar_pipeline,
                image_cache,
                colored_instance_staging: Vec::new(),
                textured_instance_staging: Vec::new(),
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

    /// Trims shared Kitty image GPU textures via LRU until resident bytes fit `max_bytes`.
    pub fn trim_image_cache(&self, max_bytes: usize) -> usize {
        self.inner
            .borrow()
            .image_cache
            .borrow_mut()
            .trim_to_budget(max_bytes)
    }

    pub fn invalidate_presentations(&self) {
        self.inner.borrow().fonts.invalidate_presentations();
    }

    /// Drops the idle D3D11 WARP offscreen renderer while keeping `shapes`/`rasters` caches warm.
    pub fn trim_idle_resources(
        &self,
        now: std::time::Instant,
        max_idle: std::time::Duration,
    ) -> bool {
        self.inner.borrow().fonts.trim_idle_resources(now, max_idle)
    }

    /// Returns when the active D3D11 WARP offscreen renderer becomes eligible for idle release.
    pub fn idle_resource_deadline(
        &self,
        max_idle: std::time::Duration,
    ) -> Option<std::time::Instant> {
        self.inner.borrow().fonts.idle_resource_deadline(max_idle)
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
        let (scalar_atlas, scalar_gpu) = super::gpu::with_error_scopes(
            gpu.device(),
            "shared terminal font resource preparation failed",
            || {
                let state = self.inner.borrow();
                let scalar_atlas = GlyphAtlas::for_terminal();
                let scalar_gpu = GpuGlyphAtlas::new(
                    gpu.device(),
                    gpu.queue(),
                    &state.text_bind_group_layout,
                    &scalar_atlas,
                );
                Ok((scalar_atlas, scalar_gpu))
            },
        )?;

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
