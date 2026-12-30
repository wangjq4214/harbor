use super::{cached_output_geometry, clip_destination};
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

#[derive(Clone, Copy)]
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

    /// Decomposes vertical-only `ProgressiveBlur` (e.g. Command Palette top/bottom fades)
    /// into tight horizontal edge strips whenever doing so skips more than 30% of the panel's
    /// unblurred interior (`t == 0`), avoiding pyramid work and shader dispatch over sharp text.
    pub(super) fn decompose_vertical_strips(&self, viewport_size: (u32, u32)) -> Vec<Self> {
        let edges = self.params.edges;
        if edges[1] > 0.0 || edges[3] > 0.0 || (edges[0] <= 0.0 && edges[2] <= 0.0) {
            return Vec::new();
        }
        let scale = f64::from(self.params.viewport_meta[0]);
        let safe_blur = f64::from(self.params.blur_meta[0]);
        let support = (safe_blur * 2.5 * scale).ceil().min(f64::from(u32::MAX)) as u32;
        let dest = self.destination;
        let mut strips = Vec::with_capacity(2);
        let push_strip = |strips: &mut Vec<Self>, y0: u32, h: u32| {
            if h == 0 {
                return;
            }
            let sd = ScissorRect {
                x: dest.x,
                y: y0,
                width: dest.width,
                height: h,
            };
            let cx = sd.x.saturating_sub(support);
            let cy = sd.y.saturating_sub(support);
            let cr =
                sd.x.saturating_add(sd.width)
                    .saturating_add(support)
                    .min(viewport_size.0);
            let cb =
                sd.y.saturating_add(sd.height)
                    .saturating_add(support)
                    .min(viewport_size.1);
            let sc = ScissorRect {
                x: cx,
                y: cy,
                width: cr.saturating_sub(cx),
                height: cb.saturating_sub(cy),
            };
            if sc.is_empty() {
                return;
            }
            let mut params = self.params;
            params.crop = [cx as f32, cy as f32, sc.width as f32, sc.height as f32];
            let (even_origin, _, _) = cached_output_geometry(sd);
            params.viewport_meta[2] = even_origin.0 as f32;
            params.viewport_meta[3] = even_origin.1 as f32;
            strips.push(Self {
                crop: sc,
                destination: sd,
                params,
            });
        };
        if edges[0] > 0.0 {
            let top_px = ((f64::from(edges[0]) * scale).ceil() as u32)
                .saturating_add(1)
                .min(dest.height);
            push_strip(&mut strips, dest.y, top_px);
        }
        if edges[2] > 0.0 {
            let bot_px = ((f64::from(edges[2]) * scale).ceil() as u32)
                .saturating_add(1)
                .min(dest.height);
            let y0 = dest.y.saturating_add(dest.height).saturating_sub(bot_px);
            push_strip(&mut strips, y0, bot_px);
        }
        let total_crop_h: u32 = strips.iter().map(|s| s.crop.height).sum();
        if strips.is_empty() || total_crop_h >= self.crop.height.saturating_mul(7) / 10 {
            return Vec::new();
        }
        if strips.len() == 2
            && (strips[0].crop.intersects(&strips[1].destination)
                || strips[1].crop.intersects(&strips[0].destination))
        {
            return Vec::new();
        }
        strips
    }
}
