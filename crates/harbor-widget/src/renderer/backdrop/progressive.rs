use super::{
    CachedFilterOutput, FilterEntryAccess, MipDownsampleStep, cached_output_geometry,
    clip_destination,
};
use crate::renderer::{Viewport, pack_active_clips};
use crate::scene::{
    SceneItem,
    primitive::{ExternalDrawContext, Primitive, ScissorRect},
};
use crate::{BorderRadius, ClipBehavior, layout::Point};
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ProgressiveBlurParams {
    pub(super) crop: [f32; 4],
    pub(super) rect: [f32; 4],
    pub(super) radii: [f32; 4],
    pub(super) edges: [f32; 4],
    pub(super) viewport_meta: [f32; 4], // scale, max_lod, dest_even_x, dest_even_y
    pub(super) pool_bounds: [f32; 4],   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    pub(super) blur_meta: [f32; 4],     // max_blur_dp, 0, 0, 0
    pub(super) clip_rect0: [f32; 4],
    pub(super) clip_radii0: [f32; 4],
    pub(super) clip_rect1: [f32; 4],
    pub(super) clip_radii1: [f32; 4],
    pub(super) clip_meta: [u32; 4], // clip_count, mode0, mode1, flags (2=sRGB, 16=cached_output)
}

pub(super) struct ProgressiveBlurRegion {
    pub(super) crop: ScissorRect,
    pub(super) destination: ScissorRect,
    pub(super) params: ProgressiveBlurParams,
}

impl ProgressiveBlurRegion {
    pub(super) fn new(item: &SceneItem, viewport: &Viewport) -> Option<Self> {
        let (raw_rect, raw_radii, raw_edges, max_blur) = match item.primitive {
            Primitive::ProgressiveBlur {
                rect,
                corner_radii,
                edges,
                max_blur,
            } => (rect, corner_radii, edges, max_blur),
            _ => return None,
        };
        let t = item.transform;
        let (rect, corner_radii, edges) = if t.is_identity() {
            (raw_rect, raw_radii, raw_edges)
        } else {
            (
                t.transform_rect(raw_rect),
                t.transform_radii(raw_radii),
                [
                    raw_edges[0] * t.scale_y,
                    raw_edges[1] * t.scale_x,
                    raw_edges[2] * t.scale_y,
                    raw_edges[3] * t.scale_x,
                ],
            )
        };
        if !viewport.is_drawable()
            || !viewport.scale_factor.is_finite()
            || viewport.scale_factor <= 0.0
            || !max_blur.is_finite()
            || max_blur <= 0.0
            || edges.iter().any(|e| !e.is_finite() || *e < 0.0)
            || edges.iter().all(|e| *e <= 0.0)
        {
            return None;
        }
        let size = rect.size();
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width <= 0.0
            || size.height <= 0.0
        {
            return None;
        }
        let radius = BorderRadius::only(
            corner_radii[0],
            corner_radii[1],
            corner_radii[2],
            corner_radii[3],
        )
        .ok()?;
        let shape =
            crate::scene::clip::RoundedClip::new(rect, radius, ClipBehavior::AntiAlias).ok()?;
        let scale = viewport.scale_factor;
        let destination = clip_destination(
            ExternalDrawContext::compute_scissor(rect, scale, viewport.physical_size),
            &item.clips,
            scale,
            viewport.physical_size,
        )?;
        let safe_blur = max_blur.min(64.0);
        let support = (f64::from(safe_blur) * 2.5 * f64::from(scale))
            .ceil()
            .min(f64::from(u32::MAX)) as u32;
        let x = destination.x.saturating_sub(support);
        let y = destination.y.saturating_sub(support);
        let right = destination
            .x
            .saturating_add(destination.width)
            .saturating_add(support)
            .min(viewport.physical_size.0);
        let bottom = destination
            .y
            .saturating_add(destination.height)
            .saturating_add(support)
            .min(viewport.physical_size.1);
        let crop = ScissorRect {
            x,
            y,
            width: right.saturating_sub(x),
            height: bottom.saturating_sub(y),
        };
        if crop.is_empty() {
            return None;
        }
        let clips = pack_active_clips(&item.clips, Point::ZERO);
        let (even_origin, _, _) = cached_output_geometry(destination);
        Some(Self {
            crop,
            destination,
            params: ProgressiveBlurParams {
                crop: [x as f32, y as f32, crop.width as f32, crop.height as f32],
                rect: [rect.min.x, rect.min.y, size.width, size.height],
                radii: shape.radii().as_array(),
                edges,
                viewport_meta: [scale, 0.0, even_origin.0 as f32, even_origin.1 as f32],
                pool_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_meta: [safe_blur, 0.0, 0.0, 0.0],
                clip_rect0: clips.clip_rect0,
                clip_radii0: clips.clip_radii0,
                clip_rect1: clips.clip_rect1,
                clip_radii1: clips.clip_radii1,
                clip_meta: [
                    clips.clip_meta[0],
                    clips.clip_meta[1],
                    clips.clip_meta[2],
                    0,
                ],
            },
        })
    }
}

pub(super) struct ProgressiveBlurEntry {
    pub(super) params: wgpu::Buffer,
    pub(super) pyramid_generation: u64,
    pub(super) mip_steps: Vec<MipDownsampleStep>,
    pub(super) composite_group: wgpu::BindGroup,
    pub(super) cached_output: Option<CachedFilterOutput>,
    pub(super) cache_valid: std::cell::Cell<bool>,
    pub(super) region: ProgressiveBlurRegion,
}

impl FilterEntryAccess for ProgressiveBlurEntry {
    fn destination(&self) -> ScissorRect {
        self.region.destination
    }
    fn params_buffer(&self) -> &wgpu::Buffer {
        &self.params
    }
    fn mip_steps_mut(&mut self) -> &mut [MipDownsampleStep] {
        &mut self.mip_steps
    }
    fn composite_group(&self) -> &wgpu::BindGroup {
        &self.composite_group
    }
    fn cached_output(&self) -> Option<&CachedFilterOutput> {
        self.cached_output.as_ref()
    }
    fn set_cached_output(&mut self, output: Option<CachedFilterOutput>) {
        self.cached_output = output;
    }
    fn cache_valid(&self) -> &std::cell::Cell<bool> {
        &self.cache_valid
    }
    fn params_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.region.params)
    }
    fn set_cached_flag(&mut self, flag: u32) {
        self.region.params.clip_meta[3] =
            (self.region.params.clip_meta[3] & !super::CACHED_OUTPUT_FLAG) | flag;
    }
}
