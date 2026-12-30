use harbor_text::GlyphAtlas;

use super::gpu;

// ── GPU glyph atlas ───────────────────────────────────────────────────────

/// GPU-side glyph atlas: texture, sampler, and bind group.
pub(super) struct GpuGlyphAtlas {
    pub(super) inner: gpu::AtlasTexture,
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

    pub(super) fn upload_tiles(&self, queue: &wgpu::Queue, uploads: &[harbor_text::GlyphUpload]) {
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
