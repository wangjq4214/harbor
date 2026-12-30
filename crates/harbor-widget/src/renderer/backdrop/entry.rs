use super::{
    begin_pass,
    glass::{GlassParams, GlassRegion},
    progressive::{ProgressiveBlurParams, ProgressiveBlurRegion},
    pyramid::MipDownsampleStep,
};
use crate::scene::primitive::ScissorRect;

pub(super) const BYTES_PER_PIXEL: u64 = 4;
pub(super) const CACHED_OUTPUT_FLAG: u32 = 16;

pub(super) fn bytes_match_ignoring_cached<T: Copy + bytemuck::Pod>(
    prev: &T,
    prev_clip_meta_w: u32,
    next: T,
    clip_meta_w_mut: impl FnOnce(&mut T) -> &mut u32,
) -> bool {
    let mut cmp = next;
    *clip_meta_w_mut(&mut cmp) |= prev_clip_meta_w & CACHED_OUTPUT_FLAG;
    bytemuck::bytes_of(prev) == bytemuck::bytes_of(&cmp)
}

pub(super) fn cached_output_geometry(
    destination: ScissorRect,
) -> ((u32, u32), (u32, u32), (u32, u32)) {
    let even_origin = (destination.x & !1, destination.y & !1);
    let parity = (destination.x & 1, destination.y & 1);
    let size = (
        (parity.0 + destination.width + 1) & !1,
        (parity.1 + destination.height + 1) & !1,
    );
    (even_origin, parity, size)
}

pub(super) struct SizedView {
    pub(super) size: (u32, u32),
    pub(super) view: wgpu::TextureView,
}

impl SizedView {
    pub(super) fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

pub(super) struct CachedFilterOutput {
    pub(super) size: (u32, u32),
    pub(super) view: wgpu::TextureView,
    pub(super) blit_group: wgpu::BindGroup,
}

impl CachedFilterOutput {
    pub(super) fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

pub(super) struct FrameTarget {
    pub(super) size: (u32, u32),
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) blit_group: wgpu::BindGroup,
}

impl FrameTarget {
    pub(super) fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

pub(super) enum FilterRegion {
    Glass(Box<GlassRegion>),
    Progressive(Box<ProgressiveBlurRegion>),
}

pub(super) fn progressive_required_mips(
    max_blur_dp: f32,
    scale: f32,
    crop_size: (u32, u32),
    pyr_mips: u32,
) -> u32 {
    let cap = crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
    let blur_px = max_blur_dp * scale;
    let max_lod = if blur_px <= 1.0 {
        0.0
    } else {
        (blur_px.log2() * 0.85).max(0.0)
    };
    let needed = (max_lod.ceil() as u32) + 1;
    needed.clamp(1, cap)
}

pub(super) fn union_scissor(a: ScissorRect, b: ScissorRect) -> ScissorRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.x.saturating_add(a.width).max(b.x.saturating_add(b.width));
    let bottom =
        a.y.saturating_add(a.height)
            .max(b.y.saturating_add(b.height));
    ScissorRect {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    }
}

impl FilterRegion {
    pub(super) fn crop(&self) -> ScissorRect {
        match self {
            Self::Glass(r) => r.crop,
            Self::Progressive(r) => r.crop,
        }
    }

    pub(super) fn destination(&self) -> ScissorRect {
        match self {
            Self::Glass(r) => r.destination,
            Self::Progressive(r) => r.destination,
        }
    }

    pub(super) fn is_glass(&self) -> bool {
        matches!(self, Self::Glass(_))
    }

    pub(super) fn has_lens_content(&self) -> bool {
        matches!(self, Self::Glass(r) if r.has_lens_content)
    }

    pub(super) fn required_mips(&self, crop_size: (u32, u32), pyr_mips: u32) -> u32 {
        let cap = crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
        if self.meter_info().is_some() {
            return cap;
        }
        let (max_blur_dp, scale, has_bleed) = match self {
            Self::Glass(r) => (
                r.params.blur_refract[0].max(r.params.blur_refract[1]),
                r.params.viewport_meta[0],
                r.params.bleed_params[0] > 0.0 && r.params.bleed_params[1] > 0.0,
            ),
            Self::Progressive(r) => (r.params.blur_meta[0], r.params.viewport_meta[0], false),
        };
        let blur_px = max_blur_dp * scale;
        let max_lod = if blur_px <= 1.0 {
            0.0
        } else {
            (blur_px.log2() * 0.85).max(0.0)
        };
        let needed = (max_lod.ceil() as u32) + 1 + u32::from(has_bleed);
        needed.clamp(1, cap)
    }

    pub(super) fn meter_info(&self) -> Option<ScissorRect> {
        match self {
            Self::Glass(r) if r.meter => Some(r.shape_scissor),
            _ => None,
        }
    }

    pub(super) fn set_srgb_flag(&mut self) {
        match self {
            Self::Glass(r) => r.params.clip_meta[3] |= 2,
            Self::Progressive(r) => r.params.clip_meta[3] |= 2,
        }
    }

    pub(super) fn set_pyramid_meta(&mut self, bounds: [f32; 4], max_mip: f32) {
        match self {
            Self::Glass(r) => {
                r.params.pool_bounds = bounds;
                r.params.viewport_meta[1] = max_mip;
            }
            Self::Progressive(r) => {
                r.params.pool_bounds = bounds;
                r.params.viewport_meta[1] = max_mip;
            }
        }
    }

    pub(super) fn cached_flag(&self) -> u32 {
        match self {
            Self::Glass(r) => r.params.clip_meta[3] & CACHED_OUTPUT_FLAG,
            Self::Progressive(r) => r.params.clip_meta[3] & CACHED_OUTPUT_FLAG,
        }
    }

    pub(super) fn set_cached_flag(&mut self, flag: u32) {
        let meta = match self {
            Self::Glass(r) => &mut r.params.clip_meta[3],
            Self::Progressive(r) => &mut r.params.clip_meta[3],
        };
        *meta = (*meta & !CACHED_OUTPUT_FLAG) | flag;
    }

    pub(super) fn params_bytes(&self) -> &[u8] {
        match self {
            Self::Glass(r) => bytemuck::bytes_of(&r.params),
            Self::Progressive(r) => bytemuck::bytes_of(&r.params),
        }
    }

    pub(super) fn params_size(&self) -> u64 {
        match self {
            Self::Glass(_) => std::mem::size_of::<GlassParams>() as u64,
            Self::Progressive(_) => std::mem::size_of::<ProgressiveBlurParams>() as u64,
        }
    }

    pub(super) fn params_label(&self) -> &'static str {
        match self {
            Self::Glass(_) => "per-glass optics params",
            Self::Progressive(_) => "per-progressive-blur params",
        }
    }

    pub(super) fn matches_ignoring_cached(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Glass(prev), Self::Glass(next)) => {
                prev.crop == next.crop
                    && prev.destination == next.destination
                    && bytes_match_ignoring_cached(
                        &prev.params,
                        prev.params.clip_meta[3],
                        next.params,
                        |p| &mut p.clip_meta[3],
                    )
            }
            (Self::Progressive(prev), Self::Progressive(next)) => {
                prev.crop == next.crop
                    && prev.destination == next.destination
                    && bytes_match_ignoring_cached(
                        &prev.params,
                        prev.params.clip_meta[3],
                        next.params,
                        |p| &mut p.clip_meta[3],
                    )
            }
            _ => false,
        }
    }
}

pub(super) struct FilterEntry {
    pub(super) params: wgpu::Buffer,
    pub(super) pyramid_generation: u64,
    pub(super) lens_content_generation: u64,
    pub(super) mip_steps: Vec<MipDownsampleStep>,
    pub(super) composite_group: wgpu::BindGroup,
    pub(super) cached_output: Option<CachedFilterOutput>,
    pub(super) cache_valid: std::cell::Cell<bool>,
    pub(super) use_cache: bool,
    pub(super) damaged_streak: u8,
    pub(super) region: FilterRegion,
    pub(super) extra_strip: Option<Box<ProgressiveStripGpu>>,
}

pub(super) struct ProgressiveStripGpu {
    pub(super) crop: ScissorRect,
    pub(super) destination: ScissorRect,
    pub(super) params: wgpu::Buffer,
    pub(super) params_data: ProgressiveBlurParams,
    pub(super) mip_steps: Vec<MipDownsampleStep>,
    pub(super) composite_group: wgpu::BindGroup,
}

pub(super) struct FilterPipelines {
    pub(super) composite: wgpu::RenderPipeline,
    pub(super) cached_blit: wgpu::RenderPipeline,
}

pub(super) fn encode_cached_blit_pass<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipeline: &'a wgpu::RenderPipeline,
    entry: &'a FilterEntry,
    viewport_size: (u32, u32),
) -> bool {
    let Some(cached) = entry.cached_output.as_ref() else {
        return false;
    };
    let scissor = entry.region.destination();
    pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &cached.blit_group, &[]);
    pass.draw(0..3, 0..1);
    pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
    true
}

pub(super) fn encode_filter_composite(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    entry: &FilterEntry,
    dst_view: &wgpu::TextureView,
) {
    let destination = entry.region.destination();
    if entry.use_cache
        && let Some(cached) = entry.cached_output.as_ref()
    {
        let (_, (px, py), (cw, ch)) = cached_output_geometry(destination);
        let mut pass = begin_pass(
            encoder,
            &cached.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
        pass.set_scissor_rect(px, py, destination.width, destination.height);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
    } else {
        let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
        pass.set_scissor_rect(
            destination.x,
            destination.y,
            destination.width,
            destination.height,
        );
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
