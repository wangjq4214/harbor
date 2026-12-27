//! Encoder-level local filters. Backgrounds are captured at their paint-order
//! boundary, never by replaying external callbacks or sampling an active attachment.
use super::{Viewport, pack_active_clips};
use crate::{
    BorderRadius, ClipBehavior,
    layout::Point,
    scene::{
        SceneItem,
        primitive::{ExternalDrawContext, Primitive, ScissorRect},
    },
};
use bytemuck::{Pod, Zeroable};
use hashbrown::HashMap;
use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use wgpu::util::DeviceExt;

const BYTES_PER_PIXEL: u64 = 4;
const BLUR_EPSILON: f32 = 0.001;
const MAX_PRECOMPUTED_TAPS: usize = 48;
const LUMA_RING_SLOTS: usize = 8;
const LUMA_MIN_SLOT_BYTES: u64 = 4096;
const CACHED_OUTPUT_FLAG: u32 = 16;

fn bytes_match_ignoring_cached<T: Copy + bytemuck::Pod>(
    prev: &T,
    prev_clip_meta_w: u32,
    next: T,
    clip_meta_w_mut: impl FnOnce(&mut T) -> &mut u32,
) -> bool {
    let mut cmp = next;
    *clip_meta_w_mut(&mut cmp) |= prev_clip_meta_w & CACHED_OUTPUT_FLAG;
    bytemuck::bytes_of(prev) == bytemuck::bytes_of(&cmp)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MipDownsampleParams {
    src_bounds: [f32; 4],
    texel_step: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlassParams {
    crop: [f32; 4],
    shape: [f32; 4],
    radii: [f32; 4],
    viewport_meta: [f32; 4], // scale, max_lod, dest_even_x, dest_even_y
    pool_bounds: [f32; 4],   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    clip_rect0: [f32; 4],
    clip_radii0: [f32; 4],
    clip_rect1: [f32; 4],
    clip_radii1: [f32; 4],
    clip_meta: [u32; 4], // clip_count, mode0, mode1, flags (1=dark, 2=sRGB, 4=lens_content, 16=cached_output)
    blur_refract: [f32; 4],
    refract_rays: [f32; 4],
    bleed_params: [f32; 4],
    rim_params: [f32; 4],
    rim_extra: [f32; 4],
    shadow_params: [f32; 4],
    glow_params: [f32; 4],
    glow_levels: [f32; 4],
    lens_params: [f32; 4],
    content_viewport: [f32; 4],
    tone_row0: [f32; 4],
    tone_row1: [f32; 4],
    tone_row2: [f32; 4],
    bleed_row0: [f32; 4],
    bleed_row1: [f32; 4],
    bleed_row2: [f32; 4],
    tint_row0: [f32; 4],
    tint_row1: [f32; 4],
    tint_row2: [f32; 4],
    group_meta: [f32; 4], // shape_count (1..=8), melt, soft, 0
    shapes: [[f32; 4]; 8],
    shape_radii: [[f32; 4]; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ProgressiveBlurParams {
    crop: [f32; 4],
    rect: [f32; 4],
    radii: [f32; 4],
    edges: [f32; 4],
    viewport_meta: [f32; 4], // scale, max_lod, dest_even_x, dest_even_y
    pool_bounds: [f32; 4],   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    blur_meta: [f32; 4],     // max_blur_dp, 0, 0, 0
    clip_rect0: [f32; 4],
    clip_radii0: [f32; 4],
    clip_rect1: [f32; 4],
    clip_radii1: [f32; 4],
    clip_meta: [u32; 4], // clip_count, mode0, mode1, flags (2=sRGB, 16=cached_output)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    crop: [f32; 4],
    shape: [f32; 4],
    radii: [f32; 4],
    settings: [f32; 4],
    material: [f32; 4], // physical fill sigma, signed frost mix, highlight, shade
    tone: [f32; 4],
    clip_rect0: [f32; 4],
    clip_radii0: [f32; 4],
    clip_rect1: [f32; 4],
    clip_radii1: [f32; 4],
    clip_meta: [u32; 4], // count, modes, flags (1 material, 2 sRGB, 4 frost_downsampled, 8 blur_downsampled, 16 cached_output)
    pool_bounds: [f32; 4],
    blur_bounds: [f32; 4],
    frost_bounds: [f32; 4],
    blur_h_bounds: [f32; 4],
    frost_h_bounds: [f32; 4],
    blur_params: [f32; 4], // blur_sigma_texels, frost_sigma_texels, blur_w, blur_h
    frost_dims: [f32; 4],  // frost_w, frost_h, dest_origin_x, dest_origin_y
    tap_counts: [u32; 4],  // blur_tap_count, frost_tap_count, 0, 0
    center_weights: [f32; 4], // blur_center_weight, frost_center_weight, 0, 0
    blur_taps: [[f32; 4]; 24],
    frost_taps: [[f32; 4]; 24],
}

/// Precomputes normalized linear-paired Gaussian `(offset_texels, weight)` taps on the CPU
/// so fragment shaders avoid per-pixel `exp()` on integrated GPUs.
/// Returns `(tap_count, center_weight, packed_taps)`; `tap_count == 0` signals fallback to
/// the shader's analytic loop for extreme radii beyond `MAX_PRECOMPUTED_TAPS * 2`.
fn precompute_gaussian_taps(requested_sigma: f32) -> (u32, f32, [[f32; 4]; 24]) {
    let mut packed = [[0.0f32; 4]; 24];
    let sigma = requested_sigma.max(0.001);
    let radius = (sigma * 3.0).ceil() as i32;
    let tap_count = ((radius + 1) / 2).max(0) as usize;
    if radius <= 0 || tap_count > MAX_PRECOMPUTED_TAPS {
        return (0, 1.0, packed);
    }
    let mut raw = [(0.0f32, 0.0f32); MAX_PRECOMPUTED_TAPS];
    let mut weight_sum = 1.0f32;
    let mut out_len = 0usize;
    let mut i = 1i32;
    while i <= radius {
        let a = i as f32 / sigma;
        let b = (i + 1) as f32 / sigma;
        let first = (-0.5 * a * a).exp();
        let second = if i < radius {
            (-0.5 * b * b).exp()
        } else {
            0.0
        };
        let weight = first + second;
        if weight > 0.0 {
            let distance = (i as f32 * first + (i + 1) as f32 * second) / weight;
            raw[out_len] = (distance, weight);
            out_len += 1;
            weight_sum += 2.0 * weight;
        }
        i += 2;
    }
    if out_len == 0 {
        return (0, 1.0, packed);
    }
    let inv_sum = 1.0 / weight_sum;
    for (idx, &(dist, weight)) in raw[..out_len].iter().enumerate() {
        let slot = idx / 2;
        let base = (idx % 2) * 2;
        packed[slot][base] = dist;
        packed[slot][base + 1] = weight * inv_sum;
    }
    (out_len as u32, inv_sum, packed)
}

fn blur_downsample_factor(sigma: f32, crop: (u32, u32)) -> u32 {
    if sigma >= 6.0 && crop.0 >= 32 && crop.1 >= 32 {
        2
    } else {
        1
    }
}

fn frost_downsample_factor(fill_sigma: f32, crop: (u32, u32)) -> u32 {
    if fill_sigma >= 12.0 && crop.0 >= 64 && crop.1 >= 64 {
        4
    } else if fill_sigma >= 6.0 && crop.0 >= 32 && crop.1 >= 32 {
        2
    } else {
        1
    }
}

fn pool_bounds(active: (u32, u32), pool: (u32, u32)) -> [f32; 4] {
    let pw = pool.0.max(1) as f32;
    let ph = pool.1.max(1) as f32;
    [
        active.0 as f32 / pw,
        active.1 as f32 / ph,
        0.5 / pw,
        0.5 / ph,
    ]
}

fn downsampled_size(crop: (u32, u32), factor: u32) -> (u32, u32) {
    (
        crop.0.div_ceil(factor).max(1),
        crop.1.div_ceil(factor).max(1),
    )
}

fn pool_target_size(current: Option<(u32, u32)>, required: (u32, u32)) -> Option<(u32, u32)> {
    match current {
        None => Some(required),
        Some(cur) if required.0 > cur.0 || required.1 > cur.1 => {
            Some((cur.0.max(required.0), cur.1.max(required.1)))
        }
        Some(cur) => {
            let cur_area = u64::from(cur.0) * u64::from(cur.1);
            let req_area = u64::from(required.0) * u64::from(required.1);
            (cur_area > req_area.saturating_mul(4)).then_some(required)
        }
    }
}

struct Region {
    crop: ScissorRect,
    destination: ScissorRect,
    params: Params,
}

impl Region {
    fn new(item: &SceneItem, viewport: &Viewport) -> Option<Self> {
        let (raw_rect, sigma, raw_radii, refraction, material) = match item.primitive {
            Primitive::Backdrop {
                rect,
                sigma,
                corner_radii,
                refraction,
                material,
            } => (rect, sigma, corner_radii, refraction, material),
            _ => return None,
        };
        let t = item.transform;
        let (rect, corner_radii) = if t.is_identity() {
            (raw_rect, raw_radii)
        } else {
            (t.transform_rect(raw_rect), t.transform_radii(raw_radii))
        };
        if !viewport.is_drawable()
            || !viewport.scale_factor.is_finite()
            || viewport.scale_factor <= 0.0
            || !sigma.is_finite()
            || sigma < 0.0
            || (material.is_none() && sigma == 0.0 && !refraction.enabled())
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
        // RoundedClip validates endpoints as well as radii and dimensions.
        let shape =
            crate::scene::clip::RoundedClip::new(rect, radius, ClipBehavior::AntiAlias).ok()?;
        let size = rect.size();
        let frost = material.map_or([0.0; 2], |m| m.frost());
        let rim = material.map_or([0.0; 2], |m| m.rim());
        let fill_sigma = (f64::from(frost[0]) * f64::from(viewport.scale_factor)).min(f64::from(
            viewport.physical_size.0.max(viewport.physical_size.1),
        )) as f32;
        if !size.width.is_finite() || !size.height.is_finite() {
            return None;
        }
        let mut destination = ExternalDrawContext::compute_scissor(
            rect,
            viewport.scale_factor,
            viewport.physical_size,
        );
        for clip in &item.clips {
            if clip.behavior() != ClipBehavior::None {
                destination = destination.intersect(&ExternalDrawContext::compute_scissor(
                    clip.rect(),
                    viewport.scale_factor,
                    viewport.physical_size,
                ));
            }
        }
        if destination.is_empty() {
            return None;
        }
        let sigma = (f64::from(sigma.min(64.0)) * f64::from(viewport.scale_factor)).min(f64::from(
            viewport.physical_size.0.max(viewport.physical_size.1),
        )) as f32;
        // Expand the sampled crop, not the destination. Clamp before integer
        // arithmetic so even extreme finite scales cannot overflow dimensions.
        let displacement = f64::from(refraction.displacement()) * f64::from(viewport.scale_factor);
        let support = (f64::from(sigma.max(fill_sigma)) * 3.0 + displacement)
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
            width: right - x,
            height: bottom - y,
        };
        let clips = pack_active_clips(&item.clips, Point::ZERO);
        Some(Self {
            crop,
            destination,
            params: Params {
                crop: [x as f32, y as f32, crop.width as f32, crop.height as f32],
                shape: [
                    rect.min.x,
                    rect.min.y,
                    rect.size().width,
                    rect.size().height,
                ],
                radii: shape.radii().as_array(),
                settings: [
                    sigma,
                    viewport.scale_factor,
                    refraction.width().min(size.width.min(size.height) * 0.5),
                    refraction.displacement(),
                ],
                clip_rect0: clips.clip_rect0,
                clip_radii0: clips.clip_radii0,
                clip_rect1: clips.clip_rect1,
                clip_radii1: clips.clip_radii1,
                material: [fill_sigma, frost[1], rim[0], rim[1]],
                tone: material.map_or([0.0, 1.0, 0.0, 1.0], |m| m.tone()),
                clip_meta: [
                    clips.clip_meta[0],
                    clips.clip_meta[1],
                    clips.clip_meta[2],
                    u32::from(material.is_some()),
                ],
                pool_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_bounds: [1.0, 1.0, 0.0, 0.0],
                frost_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_h_bounds: [1.0, 1.0, 0.0, 0.0],
                frost_h_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_params: [sigma, fill_sigma, crop.width as f32, crop.height as f32],
                frost_dims: [
                    crop.width as f32,
                    crop.height as f32,
                    (destination.x & !1) as f32,
                    (destination.y & !1) as f32,
                ],
                tap_counts: [0; 4],
                center_weights: [1.0, 1.0, 0.0, 0.0],
                blur_taps: [[0.0; 4]; 24],
                frost_taps: [[0.0; 4]; 24],
            },
        })
    }
}

struct GlassRegion {
    crop: ScissorRect,
    destination: ScissorRect,
    shape_scissor: ScissorRect,
    meter: bool,
    has_lens_content: bool,
    params: GlassParams,
}

impl GlassRegion {
    fn new(
        item: &SceneItem,
        viewport: &Viewport,
        cache: &mut crate::glass::GlassRecipeCache,
        darkness_override: Option<f32>,
    ) -> Option<Self> {
        let (raw_rect, raw_corner_radii, raw_shapes, raw_melt, raw_soft, spec) =
            match &item.primitive {
                Primitive::Glass {
                    rect,
                    corner_radii,
                    shapes,
                    melt,
                    soft,
                    spec,
                } => (*rect, *corner_radii, shapes.as_slice(), *melt, *soft, *spec),
                _ => return None,
            };
        let t = item.transform;
        let is_identity = t.is_identity();
        let rect = if is_identity {
            raw_rect
        } else {
            t.transform_rect(raw_rect)
        };
        let corner_radii = if is_identity {
            raw_corner_radii
        } else {
            t.transform_radii(raw_corner_radii)
        };
        let melt = if is_identity {
            raw_melt
        } else {
            raw_melt * t.min_scale()
        };
        let soft = if is_identity {
            raw_soft
        } else {
            raw_soft * t.min_scale()
        };
        if !viewport.is_drawable()
            || !viewport.scale_factor.is_finite()
            || viewport.scale_factor <= 0.0
        {
            return None;
        }
        let mut packed_shapes = [[0.0f32; 4]; crate::glass::MAX_GLASS_SHAPES];
        let mut packed_radii = [[0.0f32; 4]; crate::glass::MAX_GLASS_SHAPES];
        let mut shape_count = 0usize;
        let mut valid_shapes = Vec::new();
        if raw_shapes.is_empty() {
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
            packed_shapes[0] = [rect.min.x, rect.min.y, size.width, size.height];
            packed_radii[0] = shape.radii().as_array();
            shape_count = 1;
            valid_shapes.push(crate::glass::GlassShape::new(rect, packed_radii[0]));
        } else {
            for candidate in raw_shapes.iter().take(crate::glass::MAX_GLASS_SHAPES) {
                let cand_rect = if is_identity {
                    candidate.rect
                } else {
                    t.transform_rect(candidate.rect)
                };
                let cand_radii = if is_identity {
                    candidate.corner_radii
                } else {
                    t.transform_radii(candidate.corner_radii)
                };
                let s = cand_rect.size();
                if !s.width.is_finite()
                    || !s.height.is_finite()
                    || s.width <= 0.0
                    || s.height <= 0.0
                {
                    continue;
                }
                let Ok(radius) =
                    BorderRadius::only(cand_radii[0], cand_radii[1], cand_radii[2], cand_radii[3])
                else {
                    continue;
                };
                let Ok(clipped) = crate::scene::clip::RoundedClip::new(
                    cand_rect,
                    radius,
                    ClipBehavior::AntiAlias,
                ) else {
                    continue;
                };
                let r_arr = clipped.radii().as_array();
                packed_shapes[shape_count] = [cand_rect.min.x, cand_rect.min.y, s.width, s.height];
                packed_radii[shape_count] = r_arr;
                shape_count += 1;
                valid_shapes.push(crate::glass::GlassShape::new(cand_rect, r_arr));
            }
            if shape_count == 0 {
                return None;
            }
        }
        let union_rect = crate::glass::union_shape_bounds(&valid_shapes)?;
        let union_size = union_rect.size();
        let shortest_side = union_size.width.min(union_size.height);
        let scale = viewport.scale_factor;
        let safe_melt = if melt.is_finite() {
            melt.clamp(0.0, 128.0)
        } else {
            0.0
        };
        let safe_soft = if soft.is_finite() {
            soft.clamp(0.0, 128.0)
        } else {
            0.0
        };
        let effective_darkness = darkness_override
            .filter(|d| d.is_finite())
            .map(|d| d.clamp(0.0, 1.0))
            .unwrap_or_else(|| spec.effective_darkness());
        let effective_dark = effective_darkness >= 0.5;
        let meter = crate::glass::is_auto_tone_eligible(spec.appearance, shortest_side, spec.tint);

        let (recipe, tone, bleed, mut out, mut reach_dp) = match spec.recipe_override {
            Some(override_recipe) => {
                let valid = override_recipe.validate().ok()?;
                (
                    valid,
                    crate::glass::tone_matrix(&valid, effective_dark),
                    crate::glass::bleed_matrix_for_darkness(&valid, effective_darkness),
                    crate::glass::outset(&valid, scale),
                    crate::glass::reach(&valid, scale),
                )
            }
            None if effective_darkness <= 0.0 || effective_darkness >= 1.0 => {
                let cached =
                    cache.get_or_compute(spec.material, shortest_side, effective_dark, scale);
                (
                    cached.recipe,
                    cached.tone,
                    cached.bleed,
                    cached.outset,
                    cached.reach,
                )
            }
            None => {
                let blended = crate::glass::GlassRecipe::for_surface_with_darkness(
                    spec.material,
                    shortest_side,
                    effective_darkness,
                );
                (
                    blended,
                    crate::glass::tone_matrix(&blended, effective_dark),
                    crate::glass::bleed_matrix_for_darkness(&blended, effective_darkness),
                    crate::glass::outset(&blended, scale),
                    crate::glass::reach(&blended, scale),
                )
            }
        };
        let extra_outset = (safe_melt * 0.25 + safe_soft * 0.5).min(64.0);
        if extra_outset > 0.0 {
            out.top += extra_outset;
            out.right += extra_outset;
            out.bottom += extra_outset;
            out.left += extra_outset;
            reach_dp = (reach_dp + extra_outset).min(128.0);
        }
        let default_luma = 0.8 - 0.6 * effective_darkness;
        let tint = crate::glass::tint_matrix(spec.tint, effective_dark, default_luma);

        // Expand destination scissor by layout-neutral outset (drop shadow + outward hairline),
        // then intersect with ancestor clips and clamp to viewport.
        let expanded_rect = out.expand_rect(union_rect);
        let mut destination =
            ExternalDrawContext::compute_scissor(expanded_rect, scale, viewport.physical_size);
        for clip in &item.clips {
            if clip.behavior() != ClipBehavior::None {
                destination = destination.intersect(&ExternalDrawContext::compute_scissor(
                    clip.rect(),
                    scale,
                    viewport.physical_size,
                ));
            }
        }
        if destination.is_empty() {
            return None;
        }

        // Expand sampled crop beyond union rect by `reach` (in physical pixels),
        // also ensuring it covers the entire outset destination.
        let support = (f64::from(reach_dp) * f64::from(scale))
            .ceil()
            .min(f64::from(u32::MAX)) as u32;
        let shape_scissor =
            ExternalDrawContext::compute_scissor(union_rect, scale, viewport.physical_size);
        let x = shape_scissor.x.saturating_sub(support).min(destination.x);
        let y = shape_scissor.y.saturating_sub(support).min(destination.y);
        let right = shape_scissor
            .x
            .saturating_add(shape_scissor.width)
            .saturating_add(support)
            .max(destination.x.saturating_add(destination.width))
            .min(viewport.physical_size.0);
        let bottom = shape_scissor
            .y
            .saturating_add(shape_scissor.height)
            .saturating_add(support)
            .max(destination.y.saturating_add(destination.height))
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
        let glow_intensity = if spec.glow.intensity.is_finite() {
            spec.glow.intensity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let glow_pos = if spec.glow.position.x.is_finite() && spec.glow.position.y.is_finite() {
            spec.glow.position
        } else {
            Point::ZERO
        };

        let validated_lens_content = spec.lens_content.and_then(|lc| lc.validate().ok());
        let has_lens_content = validated_lens_content.is_some();
        let lens_params = validated_lens_content.map_or([0.0, 1.0, 0.0, 0.0], |lc| {
            [
                lc.content_refract,
                lc.content_scale,
                lc.fringe,
                lc.fringe_width,
            ]
        });
        let vp_w = viewport.physical_size.0.max(1) as f32;
        let vp_h = viewport.physical_size.1.max(1) as f32;
        let content_viewport = [vp_w, vp_h, 0.5 / vp_w, 0.5 / vp_h];

        Some(Self {
            crop,
            destination,
            shape_scissor,
            meter,
            has_lens_content,
            params: GlassParams {
                crop: [x as f32, y as f32, crop.width as f32, crop.height as f32],
                shape: [
                    union_rect.min.x,
                    union_rect.min.y,
                    union_size.width,
                    union_size.height,
                ],
                radii: packed_radii[0],
                viewport_meta: [scale, 0.0, even_origin.0 as f32, even_origin.1 as f32],
                pool_bounds: [1.0, 1.0, 0.0, 0.0],
                clip_rect0: clips.clip_rect0,
                clip_radii0: clips.clip_radii0,
                clip_rect1: clips.clip_rect1,
                clip_radii1: clips.clip_radii1,
                clip_meta: [
                    clips.clip_meta[0],
                    clips.clip_meta[1],
                    clips.clip_meta[2],
                    u32::from(effective_dark) | (u32::from(has_lens_content) << 2),
                ],
                blur_refract: [
                    recipe.blur_center,
                    recipe.blur_edge,
                    recipe.blur_depth,
                    recipe.ovalization,
                ],
                refract_rays: [
                    recipe.refract_inner_width,
                    recipe.refract_inner_strength,
                    recipe.refract_outer_width,
                    recipe.refract_outer_strength,
                ],
                bleed_params: [
                    recipe.bleed_amount,
                    recipe.bleed_width,
                    recipe.bleed_offset,
                    recipe.squircle_n,
                ],
                rim_params: [
                    recipe.rim_top_gain,
                    recipe.rim_bottom_gain,
                    recipe.rim_saturation,
                    recipe.rim_width,
                ],
                rim_extra: [
                    recipe.rim_diffuse,
                    recipe.hairline_opacity,
                    recipe.hairline_width,
                    recipe.ring_opacity,
                ],
                shadow_params: [
                    recipe.ring_width,
                    recipe.shadow_opacity,
                    recipe.shadow_blur,
                    recipe.shadow_offset_y,
                ],
                glow_params: [glow_pos.x, glow_pos.y, glow_intensity, recipe.glow_radius],
                glow_levels: [recipe.glow_lift, recipe.glow_spot, 0.0, 0.0],
                lens_params,
                content_viewport,
                tone_row0: tone[0],
                tone_row1: tone[1],
                tone_row2: tone[2],
                bleed_row0: bleed[0],
                bleed_row1: bleed[1],
                bleed_row2: bleed[2],
                tint_row0: tint[0],
                tint_row1: tint[1],
                tint_row2: tint[2],
                group_meta: [shape_count as f32, safe_melt, safe_soft, 0.0],
                shapes: packed_shapes,
                shape_radii: packed_radii,
            },
        })
    }
}

struct ProgressiveBlurRegion {
    crop: ScissorRect,
    destination: ScissorRect,
    params: ProgressiveBlurParams,
}

impl ProgressiveBlurRegion {
    fn new(item: &SceneItem, viewport: &Viewport) -> Option<Self> {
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
        let mut destination =
            ExternalDrawContext::compute_scissor(rect, scale, viewport.physical_size);
        for clip in &item.clips {
            if clip.behavior() != ClipBehavior::None {
                destination = destination.intersect(&ExternalDrawContext::compute_scissor(
                    clip.rect(),
                    scale,
                    viewport.physical_size,
                ));
            }
        }
        if destination.is_empty() {
            return None;
        }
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

fn mip_size_at(base: (u32, u32), level: u32) -> (u32, u32) {
    ((base.0 >> level).max(1), (base.1 >> level).max(1))
}

struct PyramidPool {
    size: (u32, u32),
    mip_count: u32,
    texture: wgpu::Texture,
    full_view: wgpu::TextureView,
    mip_views: Vec<wgpu::TextureView>,
    generation: u64,
}

impl PyramidPool {
    fn vram_bytes(&self) -> u64 {
        let mut total = 0u64;
        for level in 0..self.mip_count {
            let (w, h) = mip_size_at(self.size, level);
            total += u64::from(w) * u64::from(h) * BYTES_PER_PIXEL;
        }
        total
    }
}

struct MipDownsampleStep {
    params: wgpu::Buffer,
    group: wgpu::BindGroup,
    dst_active_size: (u32, u32),
}

struct GlassFilterEntry {
    params: wgpu::Buffer,
    pyramid_generation: u64,
    lens_content_generation: u64,
    mip_steps: Vec<MipDownsampleStep>,
    composite_group: wgpu::BindGroup,
    cached_output: Option<CachedFilterOutput>,
    cache_valid: std::cell::Cell<bool>,
    region: GlassRegion,
}

struct ProgressiveBlurEntry {
    params: wgpu::Buffer,
    pyramid_generation: u64,
    mip_steps: Vec<MipDownsampleStep>,
    composite_group: wgpu::BindGroup,
    cached_output: Option<CachedFilterOutput>,
    cache_valid: std::cell::Cell<bool>,
    region: ProgressiveBlurRegion,
}

fn cached_output_geometry(destination: ScissorRect) -> ((u32, u32), (u32, u32), (u32, u32)) {
    let even_origin = (destination.x & !1, destination.y & !1);
    let parity = (destination.x & 1, destination.y & 1);
    let size = (
        (parity.0 + destination.width + 1) & !1,
        (parity.1 + destination.height + 1) & !1,
    );
    (even_origin, parity, size)
}

struct SizedView {
    size: (u32, u32),
    view: wgpu::TextureView,
}

impl SizedView {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

struct BackdropPool {
    snapshot_size: (u32, u32),
    snapshot: wgpu::Texture,
    snapshot_view: wgpu::TextureView,
    // Blur and frost H->V passes run serially, so a single horizontal scratch target suffices.
    shared_horizontal: Option<SizedView>,
    blur_vertical: Option<SizedView>,
    frost_vertical: Option<SizedView>,
    generation: u64,
}

impl BackdropPool {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.snapshot_size.0) * u64::from(self.snapshot_size.1) * BYTES_PER_PIXEL
            + self
                .shared_horizontal
                .as_ref()
                .map_or(0, SizedView::vram_bytes)
            + self.blur_vertical.as_ref().map_or(0, SizedView::vram_bytes)
            + self
                .frost_vertical
                .as_ref()
                .map_or(0, SizedView::vram_bytes)
    }
}

struct CachedFilterOutput {
    size: (u32, u32),
    view: wgpu::TextureView,
    blit_group: wgpu::BindGroup,
}

impl CachedFilterOutput {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

struct FilterEntry {
    params: wgpu::Buffer,
    pool_generation: u64,
    needs_blur: bool,
    blur_factor: u32,
    needs_frost: bool,
    frost_factor: u32,
    blur_size: (u32, u32),
    frost_size: (u32, u32),
    blur_down_group: Option<wgpu::BindGroup>,
    horizontal_group: Option<wgpu::BindGroup>,
    vertical_group: Option<wgpu::BindGroup>,
    frost_down_group: Option<wgpu::BindGroup>,
    frost_h_group: Option<wgpu::BindGroup>,
    frost_v_group: Option<wgpu::BindGroup>,
    composite_group: wgpu::BindGroup,
    cached_output: Option<CachedFilterOutput>,
    cache_valid: std::cell::Cell<bool>,
    region: Region,
}

const LUMA_READY_PENDING: u8 = 0;
const LUMA_READY_OK: u8 = 1;
const LUMA_READY_ERR: u8 = 2;

enum LumaSlotState {
    Idle,
    Recorded {
        surface_id: u64,
        width: u32,
        height: u32,
        padded_bytes_per_row: u32,
        byte_len: u64,
    },
    Mapping {
        surface_id: u64,
        width: u32,
        height: u32,
        padded_bytes_per_row: u32,
        byte_len: u64,
        ready: Arc<AtomicU8>,
    },
}

struct LumaSlot {
    buffer: wgpu::Buffer,
    capacity: u64,
    state: LumaSlotState,
}

/// Ring-buffered non-blocking lowest-mip luminance readback helper owned by [`BackdropRenderer`].
///
/// Copies the projected footprint of eligible `Auto Tone` glass surfaces from the lowest
/// Mipmap pyramid level into `COPY_DST | MAP_READ` staging buffers, starts `map_async`
/// after queue submission, and polls completions with `wgpu::PollType::Poll` (never blocking).
struct LumaMeter {
    is_bgra: bool,
    slots: Vec<LumaSlot>,
}

impl LumaMeter {
    fn new(format: wgpu::TextureFormat) -> Self {
        let is_bgra = matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        Self {
            is_bgra,
            slots: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.slots.clear();
    }

    fn has_pending(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| !matches!(slot.state, LumaSlotState::Idle))
    }

    fn has_in_flight_for(&self, surface_id: u64) -> bool {
        self.slots.iter().any(|slot| match slot.state {
            LumaSlotState::Idle => false,
            LumaSlotState::Recorded { surface_id: id, .. }
            | LumaSlotState::Mapping { surface_id: id, .. } => id == surface_id,
        })
    }

    fn acquire_slot(&mut self, device: &wgpu::Device, needed_bytes: u64) -> Option<&mut LumaSlot> {
        let target_cap = needed_bytes.max(LUMA_MIN_SLOT_BYTES);
        if let Some(idx) = self
            .slots
            .iter()
            .position(|slot| matches!(slot.state, LumaSlotState::Idle))
        {
            if self.slots[idx].capacity < target_cap {
                self.slots[idx].buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("liquid glass luma staging buffer"),
                    size: target_cap,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                self.slots[idx].capacity = target_cap;
            }
            return Some(&mut self.slots[idx]);
        }
        if self.slots.len() >= LUMA_RING_SLOTS {
            return None;
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("liquid glass luma staging buffer"),
            size: target_cap,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        self.slots.push(LumaSlot {
            buffer,
            capacity: target_cap,
            state: LumaSlotState::Idle,
        });
        self.slots.last_mut()
    }

    #[allow(clippy::too_many_arguments)]
    fn record_copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        surface_id: u64,
        pyramid: &PyramidPool,
        lowest_mip: u32,
        crop: ScissorRect,
        shape_scissor: ScissorRect,
    ) {
        if self.has_in_flight_for(surface_id) || crop.is_empty() || shape_scissor.is_empty() {
            return;
        }
        let lowest_mip = lowest_mip.min(pyramid.mip_count.saturating_sub(1));
        let (lw, lh) = mip_size_at((crop.width, crop.height), lowest_mip);
        let (tex_lw, tex_lh) = mip_size_at(pyramid.size, lowest_mip);
        let max_w = lw.min(tex_lw).max(1);
        let max_h = lh.min(tex_lh).max(1);

        let rel_x = shape_scissor.x.saturating_sub(crop.x);
        let rel_y = shape_scissor.y.saturating_sub(crop.y);
        let shift = lowest_mip.min(31);
        let denom = 1u32 << shift;
        let mip_x = (rel_x >> shift).min(max_w.saturating_sub(1));
        let mip_y = (rel_y >> shift).min(max_h.saturating_sub(1));
        let mip_right = rel_x
            .saturating_add(shape_scissor.width)
            .div_ceil(denom)
            .clamp(mip_x + 1, max_w);
        let mip_bottom = rel_y
            .saturating_add(shape_scissor.height)
            .div_ceil(denom)
            .clamp(mip_y + 1, max_h);
        let copy_w = mip_right.saturating_sub(mip_x).max(1);
        let copy_h = mip_bottom.saturating_sub(mip_y).max(1);

        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let unpadded = copy_w.saturating_mul(BYTES_PER_PIXEL as u32);
        let padded_bytes_per_row = unpadded.div_ceil(align).saturating_mul(align);
        let byte_len = u64::from(padded_bytes_per_row).saturating_mul(u64::from(copy_h));
        let Some(slot) = self.acquire_slot(device, byte_len) else {
            return;
        };

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &pyramid.texture,
                mip_level: lowest_mip,
                origin: wgpu::Origin3d {
                    x: mip_x,
                    y: mip_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &slot.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(copy_h),
                },
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
        slot.state = LumaSlotState::Recorded {
            surface_id,
            width: copy_w,
            height: copy_h,
            padded_bytes_per_row,
            byte_len,
        };
    }

    fn begin_pending_maps(&mut self) {
        for slot in &mut self.slots {
            if let LumaSlotState::Recorded {
                surface_id,
                width,
                height,
                padded_bytes_per_row,
                byte_len,
            } = slot.state
            {
                let ready = Arc::new(AtomicU8::new(LUMA_READY_PENDING));
                let ready_cb = Arc::clone(&ready);
                slot.buffer
                    .slice(..byte_len)
                    .map_async(wgpu::MapMode::Read, move |res| {
                        let code = if res.is_ok() {
                            LUMA_READY_OK
                        } else {
                            LUMA_READY_ERR
                        };
                        ready_cb.store(code, Ordering::Release);
                    });
                slot.state = LumaSlotState::Mapping {
                    surface_id,
                    width,
                    height,
                    padded_bytes_per_row,
                    byte_len,
                    ready,
                };
            }
        }
    }

    fn poll_readings(&mut self, device: &wgpu::Device) -> Vec<(u64, f32)> {
        self.begin_pending_maps();
        if !self.has_pending() {
            return Vec::new();
        }
        let _ = device.poll(wgpu::PollType::Poll);
        let mut readings = Vec::new();
        for slot in &mut self.slots {
            let status = match &slot.state {
                LumaSlotState::Mapping { ready, .. } => ready.load(Ordering::Acquire),
                _ => continue,
            };
            match status {
                LUMA_READY_OK => {
                    let LumaSlotState::Mapping {
                        surface_id,
                        width,
                        height,
                        padded_bytes_per_row,
                        byte_len,
                        ..
                    } = slot.state
                    else {
                        continue;
                    };
                    let luma = slot
                        .buffer
                        .slice(..byte_len)
                        .get_mapped_range()
                        .ok()
                        .and_then(|view| {
                            crate::glass::compute_premultiplied_luma(
                                &view,
                                width,
                                height,
                                padded_bytes_per_row,
                                self.is_bgra,
                            )
                        });
                    slot.buffer.unmap();
                    slot.state = LumaSlotState::Idle;
                    if let Some(luma) = luma {
                        readings.push((surface_id, luma));
                    }
                }
                LUMA_READY_ERR => {
                    slot.state = LumaSlotState::Idle;
                }
                _ => {}
            }
        }
        readings
    }
}

struct LegacyBackdropPipelines {
    downsample2_blur: wgpu::RenderPipeline,
    downsample2_frost: wgpu::RenderPipeline,
    horizontal: wgpu::RenderPipeline,
    vertical: wgpu::RenderPipeline,
    downsample4: wgpu::RenderPipeline,
    fill_horizontal: wgpu::RenderPipeline,
    fill_vertical: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    cached_blit: wgpu::RenderPipeline,
}

struct GlassBackdropPipelines {
    composite: wgpu::RenderPipeline,
    cached_blit: wgpu::RenderPipeline,
}

struct ProgressiveBackdropPipelines {
    composite: wgpu::RenderPipeline,
    cached_blit: wgpu::RenderPipeline,
}

fn create_backdrop_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    pipe_layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(pipe_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) struct BackdropRenderer {
    format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    mip_layout: wgpu::BindGroupLayout,
    glass_layout: wgpu::BindGroupLayout,
    progressive_blur_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    mip_pipeline_layout: wgpu::PipelineLayout,
    glass_pipeline_layout: wgpu::PipelineLayout,
    progressive_blur_pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    mipmap_sampler: wgpu::Sampler,
    blit: wgpu::RenderPipeline,
    downsample_mip: Option<wgpu::RenderPipeline>,
    legacy: Option<LegacyBackdropPipelines>,
    glass: Option<GlassBackdropPipelines>,
    progressive: Option<ProgressiveBackdropPipelines>,
    frame: Option<FrameTarget>,
    pool: Option<BackdropPool>,
    pyramid: Option<PyramidPool>,
    lens_content: Option<SizedView>,
    lens_content_generation: u64,
    pool_generation: u64,
    recipe_cache: crate::glass::GlassRecipeCache,
    luma_meter: RefCell<LumaMeter>,
    filters: HashMap<u64, FilterEntry>,
    glass_filters: HashMap<u64, GlassFilterEntry>,
    progressive_filters: HashMap<u64, ProgressiveBlurEntry>,
}

struct FrameTarget {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    blit_group: wgpu::BindGroup,
}

impl FrameTarget {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

impl BackdropRenderer {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("local backdrop layout"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let mip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop mip downsample layout"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let glass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("liquid glass optics layout"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(8),
            ],
        });
        let progressive_blur_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("progressive blur layout"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 7,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("local backdrop pipelines"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let mip_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop mip downsample pipeline"),
            bind_group_layouts: &[Some(&mip_layout)],
            immediate_size: 0,
        });
        let glass_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("liquid glass pipelines"),
                bind_group_layouts: &[Some(&glass_layout)],
                immediate_size: 0,
            });
        let progressive_blur_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("progressive blur pipelines"),
                bind_group_layouts: &[Some(&progressive_blur_layout)],
                immediate_size: 0,
            });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("local backdrop shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("backdrop.wgsl").into()),
        });
        let blit = create_backdrop_pipeline(device, &shader, format, &pipeline_layout, "fs_blit");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("local backdrop clamp sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mipmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("liquid glass trilinear mipmap sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        Self {
            format,
            shader,
            layout,
            mip_layout,
            glass_layout,
            progressive_blur_layout,
            pipeline_layout,
            mip_pipeline_layout,
            glass_pipeline_layout,
            progressive_blur_pipeline_layout,
            sampler,
            mipmap_sampler,
            blit,
            downsample_mip: None,
            legacy: None,
            glass: None,
            progressive: None,
            frame: None,
            pool: None,
            pyramid: None,
            lens_content: None,
            lens_content_generation: 0,
            pool_generation: 0,
            recipe_cache: crate::glass::GlassRecipeCache::new(),
            luma_meter: RefCell::new(LumaMeter::new(format)),
            filters: HashMap::new(),
            glass_filters: HashMap::new(),
            progressive_filters: HashMap::new(),
        }
    }

    fn ensure_downsample_mip(&mut self, device: &wgpu::Device) {
        if self.downsample_mip.is_none() {
            self.downsample_mip = Some(create_backdrop_pipeline(
                device,
                &self.shader,
                self.format,
                &self.mip_pipeline_layout,
                "fs_downsample_mip",
            ));
        }
    }

    fn ensure_legacy_pipelines(&mut self, device: &wgpu::Device) {
        if self.legacy.is_none() {
            let make = |entry| {
                create_backdrop_pipeline(
                    device,
                    &self.shader,
                    self.format,
                    &self.pipeline_layout,
                    entry,
                )
            };
            self.legacy = Some(LegacyBackdropPipelines {
                downsample2_blur: make("fs_downsample2_blur"),
                downsample2_frost: make("fs_downsample2_frost"),
                horizontal: make("fs_horizontal"),
                vertical: make("fs_vertical"),
                downsample4: make("fs_downsample4"),
                fill_horizontal: make("fs_fill_horizontal"),
                fill_vertical: make("fs_fill_vertical"),
                composite: make("fs_composite"),
                cached_blit: make("fs_cached_blit"),
            });
        }
    }

    fn ensure_glass_pipelines(&mut self, device: &wgpu::Device) {
        self.ensure_downsample_mip(device);
        if self.glass.is_none() {
            self.glass = Some(GlassBackdropPipelines {
                composite: create_backdrop_pipeline(
                    device,
                    &self.shader,
                    self.format,
                    &self.glass_pipeline_layout,
                    "fs_glass",
                ),
                cached_blit: create_backdrop_pipeline(
                    device,
                    &self.shader,
                    self.format,
                    &self.glass_pipeline_layout,
                    "fs_glass_cached_blit",
                ),
            });
        }
    }

    fn ensure_progressive_pipelines(&mut self, device: &wgpu::Device) {
        self.ensure_downsample_mip(device);
        if self.progressive.is_none() {
            self.progressive = Some(ProgressiveBackdropPipelines {
                composite: create_backdrop_pipeline(
                    device,
                    &self.shader,
                    self.format,
                    &self.progressive_blur_pipeline_layout,
                    "fs_progressive_blur",
                ),
                cached_blit: create_backdrop_pipeline(
                    device,
                    &self.shader,
                    self.format,
                    &self.progressive_blur_pipeline_layout,
                    "fs_progressive_blur_cached_blit",
                ),
            });
        }
    }

    /// Compiles only the Liquid Glass and shared mipmap pipelines ahead of first glass presentation.
    #[cfg(any(feature = "winit", test))]
    pub(crate) fn prewarm_glass(&mut self, device: &wgpu::Device) {
        self.ensure_glass_pipelines(device);
    }

    fn texture(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retained local backdrop target"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage,
            view_formats: &[],
        })
    }

    fn sized_view(&self, device: &wgpu::Device, size: (u32, u32)) -> SizedView {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        SizedView {
            size,
            view: self
                .texture(device, size, usage)
                .create_view(&Default::default()),
        }
    }

    fn group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        original: &wgpu::TextureView,
        fill: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("retained local backdrop bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(fill),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn next_generation(&mut self) -> u64 {
        self.pool_generation = self.pool_generation.wrapping_add(1);
        self.pool_generation
    }

    fn ensure_pool(
        &mut self,
        device: &wgpu::Device,
        max_snapshot: (u32, u32),
        max_blur: Option<(u32, u32)>,
        max_frost: Option<(u32, u32)>,
    ) {
        let max_horizontal = match (max_blur, max_frost) {
            (Some(b), Some(f)) => Some((b.0.max(f.0), b.1.max(f.1))),
            (Some(b), None) => Some(b),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        };
        let snap_realloc =
            pool_target_size(self.pool.as_ref().map(|p| p.snapshot_size), max_snapshot);
        let h_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.shared_horizontal.as_ref().map(|h| h.size));
        let h_realloc = max_horizontal.and_then(|req| pool_target_size(h_cur, req));
        let h_drop = max_horizontal.is_none() && h_cur.is_some();

        let blur_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.blur_vertical.as_ref().map(|b| b.size));
        let blur_realloc = max_blur.and_then(|req| pool_target_size(blur_cur, req));
        let blur_drop = max_blur.is_none() && blur_cur.is_some();

        let frost_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.frost_vertical.as_ref().map(|f| f.size));
        let frost_realloc = max_frost.and_then(|req| pool_target_size(frost_cur, req));
        let frost_drop = max_frost.is_none() && frost_cur.is_some();

        let changed = snap_realloc.is_some()
            || h_realloc.is_some()
            || h_drop
            || blur_realloc.is_some()
            || blur_drop
            || frost_realloc.is_some()
            || frost_drop;
        if !changed {
            return;
        }
        let next_gen = self.next_generation();
        if let Some(size) = snap_realloc {
            let snapshot = self.texture(
                device,
                size,
                wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let snapshot_view = snapshot.create_view(&Default::default());
            if let Some(pool) = &mut self.pool {
                pool.snapshot_size = size;
                pool.snapshot = snapshot;
                pool.snapshot_view = snapshot_view;
            } else {
                self.pool = Some(BackdropPool {
                    snapshot_size: size,
                    snapshot,
                    snapshot_view,
                    shared_horizontal: None,
                    blur_vertical: None,
                    frost_vertical: None,
                    generation: next_gen,
                });
            }
        }
        let shared_horizontal = if h_drop {
            None
        } else if let Some(size) = h_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.shared_horizontal.take())
        };
        let blur_vertical = if blur_drop {
            None
        } else if let Some(size) = blur_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.blur_vertical.take())
        };
        let frost_vertical = if frost_drop {
            None
        } else if let Some(size) = frost_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.frost_vertical.take())
        };
        let pool = self.pool.as_mut().expect("pool initialized above");
        pool.shared_horizontal = shared_horizontal;
        pool.blur_vertical = blur_vertical;
        pool.frost_vertical = frost_vertical;
        pool.generation = next_gen;
    }

    fn mip_group(
        &self,
        device: &wgpu::Device,
        src_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop mip downsample bindings"),
            layout: &self.mip_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn glass_group(
        &self,
        device: &wgpu::Device,
        pyramid_view: &wgpu::TextureView,
        original_view: &wgpu::TextureView,
        content_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("liquid glass optics bindings"),
            layout: &self.glass_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(pyramid_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(content_view),
                },
            ],
        })
    }

    fn progressive_blur_group(
        &self,
        device: &wgpu::Device,
        pyramid_view: &wgpu::TextureView,
        original_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("progressive blur bindings"),
            layout: &self.progressive_blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(pyramid_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn ensure_pyramid(&mut self, device: &wgpu::Device, max_crop: (u32, u32)) {
        // Quantize pyramid allocation to 256px buckets so animated glass growth
        // (e.g. CompactFlyout / HiddenPopover expansion) avoids per-frame GPU texture
        // and bind-group churn.
        let bucketed = (
            max_crop.0.max(1).div_ceil(256) * 256,
            max_crop.1.max(1).div_ceil(256) * 256,
        );
        let realloc = pool_target_size(self.pyramid.as_ref().map(|p| p.size), bucketed);
        let Some(size) = realloc else {
            return;
        };
        let mip_count = crate::glass::pyramid_mip_levels(size.0, size.1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shared liquid glass mipmap pyramid"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let full_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("pyramid full view"),
            base_mip_level: 0,
            mip_level_count: Some(mip_count),
            ..Default::default()
        });
        let mip_views = (0..mip_count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("pyramid mip slice"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let next_gen = self.next_generation();
        self.pyramid = Some(PyramidPool {
            size,
            mip_count,
            texture,
            full_view,
            mip_views,
            generation: next_gen,
        });
    }

    pub(crate) fn trim(&mut self) {
        self.frame = None;
        self.pool = None;
        self.pyramid = None;
        self.lens_content = None;
        self.luma_meter.borrow_mut().clear();
        self.filters.clear();
        self.glass_filters.clear();
        self.progressive_filters.clear();
    }

    pub(crate) fn lens_content_view(&self) -> Option<&wgpu::TextureView> {
        self.lens_content.as_ref().map(|v| &v.view)
    }

    pub(crate) fn has_lens_content(&self, id: u64) -> bool {
        self.glass_filters
            .get(&id)
            .is_some_and(|entry| entry.region.has_lens_content)
    }

    pub(crate) fn begin_luminance_readbacks(&self) {
        self.luma_meter.borrow_mut().begin_pending_maps();
    }

    pub(crate) fn poll_luminance_readings(&self, device: &wgpu::Device) -> Vec<(u64, f32)> {
        self.luma_meter.borrow_mut().poll_readings(device)
    }

    pub(crate) fn has_pending_luminance_readbacks(&self) -> bool {
        self.luma_meter.borrow().has_pending()
    }

    pub(crate) fn vram_bytes(&self) -> u64 {
        let cached: u64 = self
            .filters
            .values()
            .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
            .sum::<u64>()
            + self
                .glass_filters
                .values()
                .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
                .sum::<u64>()
            + self
                .progressive_filters
                .values()
                .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
                .sum::<u64>();
        self.frame.as_ref().map_or(0, FrameTarget::vram_bytes)
            + self.pool.as_ref().map_or(0, BackdropPool::vram_bytes)
            + self.pyramid.as_ref().map_or(0, PyramidPool::vram_bytes)
            + self.lens_content.as_ref().map_or(0, SizedView::vram_bytes)
            + cached
    }

    pub(crate) fn filter_region(&self, id: u64) -> Option<(ScissorRect, ScissorRect, bool)> {
        if let Some(f) = self.filters.get(&id) {
            return Some((f.region.crop, f.region.destination, f.cache_valid.get()));
        }
        if let Some(f) = self.glass_filters.get(&id) {
            return Some((f.region.crop, f.region.destination, f.cache_valid.get()));
        }
        self.progressive_filters
            .get(&id)
            .map(|f| (f.region.crop, f.region.destination, f.cache_valid.get()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &Viewport,
        items: &[SceneItem],
        has_direct_copy_source: bool,
        auto_tone_darkness: &HashMap<u64, f32>,
        is_crop_damaged: impl Fn(u64, ScissorRect) -> bool,
    ) {
        let mut prepared = Vec::new();
        let mut prepared_glass = Vec::new();
        let mut prepared_progressive = Vec::new();
        let mut max_snapshot = (0u32, 0u32);
        let mut max_pyramid = (0u32, 0u32);
        let mut max_blur: Option<(u32, u32)> = None;
        let mut max_frost: Option<(u32, u32)> = None;

        for item in items {
            let darkness_override = auto_tone_darkness.get(&item.id).copied();
            if let Some(mut region) =
                GlassRegion::new(item, viewport, &mut self.recipe_cache, darkness_override)
            {
                if self.format.is_srgb() {
                    region.params.clip_meta[3] |= 2;
                }
                let crop_size = (region.crop.width, region.crop.height);
                max_pyramid = (
                    max_pyramid.0.max(crop_size.0),
                    max_pyramid.1.max(crop_size.1),
                );
                prepared_glass.push((item.id, region));
                continue;
            }
            if let Some(mut region) = ProgressiveBlurRegion::new(item, viewport) {
                if self.format.is_srgb() {
                    region.params.clip_meta[3] |= 2;
                }
                let crop_size = (region.crop.width, region.crop.height);
                max_pyramid = (
                    max_pyramid.0.max(crop_size.0),
                    max_pyramid.1.max(crop_size.1),
                );
                prepared_progressive.push((item.id, region));
                continue;
            }
            let Some(mut region) = Region::new(item, viewport) else {
                continue;
            };
            if self.format.is_srgb() {
                region.params.clip_meta[3] |= 2;
            }
            let crop_size = (region.crop.width, region.crop.height);
            max_snapshot = (
                max_snapshot.0.max(crop_size.0),
                max_snapshot.1.max(crop_size.1),
            );

            let sigma = region.params.settings[0];
            let needs_blur = sigma > BLUR_EPSILON;
            let blur_factor = if needs_blur {
                blur_downsample_factor(sigma, crop_size)
            } else {
                1
            };
            if needs_blur && blur_factor > 1 {
                region.params.clip_meta[3] |= 8;
            }
            let blur_size = downsampled_size(crop_size, blur_factor);
            if needs_blur {
                max_blur = Some(match max_blur {
                    Some(cur) => (cur.0.max(blur_size.0), cur.1.max(blur_size.1)),
                    None => blur_size,
                });
            }

            let fill_sigma = region.params.material[0];
            let needs_frost = fill_sigma > 0.0 && region.params.material[1] != 0.0;
            let frost_factor = if needs_frost {
                frost_downsample_factor(fill_sigma, crop_size)
            } else {
                1
            };
            if needs_frost && frost_factor > 1 {
                region.params.clip_meta[3] |= 4;
            }
            let frost_size = downsampled_size(crop_size, frost_factor);
            if needs_frost {
                max_frost = Some(match max_frost {
                    Some(cur) => (cur.0.max(frost_size.0), cur.1.max(frost_size.1)),
                    None => frost_size,
                });
            }

            prepared.push((
                item.id,
                region,
                needs_blur,
                blur_factor,
                blur_size,
                needs_frost,
                frost_factor,
                frost_size,
            ));
        }

        let live_ids: hashbrown::HashSet<u64> = prepared.iter().map(|entry| entry.0).collect();
        self.filters.retain(|id, _| live_ids.contains(id));
        let live_glass_ids: hashbrown::HashSet<u64> =
            prepared_glass.iter().map(|entry| entry.0).collect();
        self.glass_filters
            .retain(|id, _| live_glass_ids.contains(id));
        let live_prog_ids: hashbrown::HashSet<u64> =
            prepared_progressive.iter().map(|entry| entry.0).collect();
        self.progressive_filters
            .retain(|id, _| live_prog_ids.contains(id));

        if prepared.is_empty() && prepared_glass.is_empty() && prepared_progressive.is_empty() {
            self.frame = None;
            self.pool = None;
            self.pyramid = None;
            self.lens_content = None;
            self.luma_meter.borrow_mut().clear();
            return;
        }

        if has_direct_copy_source {
            self.frame = None;
        } else if self
            .frame
            .as_ref()
            .is_none_or(|f| f.size != viewport.physical_size)
        {
            let texture = self.texture(
                device,
                viewport.physical_size,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let view = texture.create_view(&Default::default());
            let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("backdrop blit params"),
                contents: bytemuck::bytes_of(&Params::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let blit_group = self.group(device, &view, &view, &view, &params);
            self.frame = Some(FrameTarget {
                size: viewport.physical_size,
                texture,
                view,
                blit_group,
            });
        }

        if prepared.is_empty() {
            self.pool = None;
        } else {
            self.ensure_legacy_pipelines(device);
            self.ensure_pool(device, max_snapshot, max_blur, max_frost);
        }

        if !prepared_glass.is_empty() {
            self.ensure_glass_pipelines(device);
        }
        if !prepared_progressive.is_empty() {
            self.ensure_progressive_pipelines(device);
        }
        if prepared_glass.is_empty() && prepared_progressive.is_empty() {
            self.pyramid = None;
        } else {
            self.ensure_pyramid(device, max_pyramid);
        }

        let needs_lens_content = prepared_glass.iter().any(|(_, r)| r.has_lens_content);
        if needs_lens_content {
            if self
                .lens_content
                .as_ref()
                .is_none_or(|c| c.size != viewport.physical_size)
            {
                self.lens_content = Some(self.sized_view(device, viewport.physical_size));
                self.lens_content_generation = self.next_generation();
            }
        } else {
            self.lens_content = None;
        }

        if !prepared.is_empty() {
            let pool = self.pool.as_ref().expect("pool exists for live filters");
            let snap_size = pool.snapshot_size;
            let h_pool_size = pool.shared_horizontal.as_ref().map(|h| h.size);
            let blur_pool_size = pool.blur_vertical.as_ref().map(|b| b.size);
            let frost_pool_size = pool.frost_vertical.as_ref().map(|f| f.size);
            let pool_gen = pool.generation;

            for (
                id,
                mut region,
                needs_blur,
                blur_factor,
                blur_size,
                needs_frost,
                frost_factor,
                frost_size,
            ) in prepared
            {
                let crop_size = (region.crop.width, region.crop.height);
                let snap_bounds = pool_bounds(crop_size, snap_size);
                region.params.pool_bounds = snap_bounds;
                region.params.blur_bounds = if needs_blur {
                    pool_bounds(blur_size, blur_pool_size.expect("blur pool exists"))
                } else {
                    snap_bounds
                };
                region.params.frost_bounds = if needs_frost {
                    pool_bounds(frost_size, frost_pool_size.expect("frost pool exists"))
                } else {
                    snap_bounds
                };
                region.params.blur_h_bounds = if needs_blur {
                    pool_bounds(blur_size, h_pool_size.expect("shared horizontal exists"))
                } else {
                    snap_bounds
                };
                region.params.frost_h_bounds = if needs_frost {
                    pool_bounds(frost_size, h_pool_size.expect("shared horizontal exists"))
                } else {
                    snap_bounds
                };
                let blur_sigma_texels = region.params.settings[0] / blur_factor as f32;
                let frost_sigma_texels = region.params.material[0] / frost_factor as f32;
                region.params.blur_params = [
                    blur_sigma_texels,
                    frost_sigma_texels,
                    blur_size.0 as f32,
                    blur_size.1 as f32,
                ];
                let (even_origin, _, _) = cached_output_geometry(region.destination);
                region.params.frost_dims = [
                    frost_size.0 as f32,
                    frost_size.1 as f32,
                    even_origin.0 as f32,
                    even_origin.1 as f32,
                ];
                let (blur_tap_count, blur_center_weight, blur_taps) = if needs_blur {
                    precompute_gaussian_taps(blur_sigma_texels)
                } else {
                    (0, 1.0, [[0.0; 4]; 24])
                };
                let (frost_tap_count, frost_center_weight, frost_taps) = if needs_frost {
                    precompute_gaussian_taps(frost_sigma_texels)
                } else {
                    (0, 1.0, [[0.0; 4]; 24])
                };
                region.params.tap_counts = [blur_tap_count, frost_tap_count, 0, 0];
                region.params.center_weights = [blur_center_weight, frost_center_weight, 0.0, 0.0];
                region.params.blur_taps = blur_taps;
                region.params.frost_taps = frost_taps;

                let prev_cached_flag = self
                    .filters
                    .get(&id)
                    .map_or(0, |f| f.region.params.clip_meta[3] & CACHED_OUTPUT_FLAG);
                let existing_unchanged = self.filters.get(&id).is_some_and(|f| {
                    f.pool_generation == pool_gen
                        && f.needs_blur == needs_blur
                        && f.blur_factor == blur_factor
                        && f.needs_frost == needs_frost
                        && f.frost_factor == frost_factor
                        && f.region.crop == region.crop
                        && f.region.destination == region.destination
                        && bytes_match_ignoring_cached(
                            &f.region.params,
                            f.region.params.clip_meta[3],
                            region.params,
                            |p| &mut p.clip_meta[3],
                        )
                });
                let crop_damaged = !existing_unchanged || is_crop_damaged(id, region.crop);

                let rebuild_groups = self.filters.get(&id).is_none_or(|f| {
                    f.pool_generation != pool_gen
                        || f.needs_blur != needs_blur
                        || f.blur_factor != blur_factor
                        || f.needs_frost != needs_frost
                        || f.frost_factor != frost_factor
                });
                if rebuild_groups {
                    let params = match self.filters.remove(&id) {
                        Some(existing) => existing.params,
                        None => device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("per-filter backdrop params"),
                            size: std::mem::size_of::<Params>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                    };
                    let snapshot_view = &pool.snapshot_view;
                    let shared_h_view = pool.shared_horizontal.as_ref().map(|h| &h.view);
                    let (blur_down_group, horizontal_group, vertical_group, composite_source) =
                        if needs_blur {
                            let blur_v =
                                &pool.blur_vertical.as_ref().expect("blur pool exists").view;
                            let h_view = shared_h_view.expect("shared horizontal exists");
                            let blur_down = blur_factor > 1;
                            let down_group = blur_down.then(|| {
                                self.group(
                                    device,
                                    snapshot_view,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )
                            });
                            let h_src = if blur_down { blur_v } else { snapshot_view };
                            (
                                down_group,
                                Some(self.group(
                                    device,
                                    h_src,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )),
                                Some(self.group(
                                    device,
                                    h_view,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )),
                                blur_v,
                            )
                        } else {
                            (None, None, None, snapshot_view)
                        };
                    let (frost_down_group, frost_h_group, frost_v_group, composite_fill) =
                        if needs_frost {
                            let frost_v = &pool
                                .frost_vertical
                                .as_ref()
                                .expect("frost pool exists")
                                .view;
                            let h_view = shared_h_view.expect("shared horizontal exists");
                            let frost_down = frost_factor > 1;
                            let down_group = frost_down.then(|| {
                                self.group(
                                    device,
                                    snapshot_view,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )
                            });
                            let h_src = if frost_down { frost_v } else { snapshot_view };
                            (
                                down_group,
                                Some(self.group(
                                    device,
                                    h_src,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )),
                                Some(self.group(
                                    device,
                                    h_view,
                                    snapshot_view,
                                    snapshot_view,
                                    &params,
                                )),
                                frost_v,
                            )
                        } else {
                            (None, None, None, snapshot_view)
                        };
                    let composite_group = self.group(
                        device,
                        composite_source,
                        snapshot_view,
                        composite_fill,
                        &params,
                    );
                    self.filters.insert(
                        id,
                        FilterEntry {
                            params,
                            pool_generation: pool_gen,
                            needs_blur,
                            blur_factor,
                            needs_frost,
                            frost_factor,
                            blur_size,
                            frost_size,
                            blur_down_group,
                            horizontal_group,
                            vertical_group,
                            frost_down_group,
                            frost_h_group,
                            frost_v_group,
                            composite_group,
                            cached_output: None,
                            cache_valid: std::cell::Cell::new(false),
                            region,
                        },
                    );
                } else {
                    let entry = self.filters.get_mut(&id).expect("filter exists");
                    entry.blur_size = blur_size;
                    entry.frost_size = frost_size;
                    entry.region = region;
                }
                let alloc_cached = if crop_damaged {
                    None
                } else {
                    let entry = &self.filters[&id];
                    if !entry.cache_valid.get() {
                        let dest = entry.region.destination;
                        let (_, _, cache_size) = cached_output_geometry(dest);
                        (dest.width > 0
                            && dest.height > 0
                            && entry
                                .cached_output
                                .as_ref()
                                .is_none_or(|c| c.size != cache_size))
                        .then(|| (cache_size, entry.params.clone()))
                    } else {
                        None
                    }
                };
                let newly_allocated_cache = alloc_cached.map(|(dest_size, params)| {
                    let texture = self.texture(
                        device,
                        dest_size,
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let view = texture.create_view(&Default::default());
                    let blit_group = self.group(device, &view, &view, &view, &params);
                    CachedFilterOutput {
                        size: dest_size,
                        view,
                        blit_group,
                    }
                });
                let entry = self.filters.get_mut(&id).expect("filter exists");
                if crop_damaged {
                    // Release cached output on animated/damaged backdrops so live scrolling pays zero extra VRAM.
                    entry.cached_output = None;
                    entry.cache_valid.set(false);
                } else if let Some(cached) = newly_allocated_cache {
                    entry.cached_output = Some(cached);
                }
                let new_cached_flag = if entry.cached_output.is_some() {
                    CACHED_OUTPUT_FLAG
                } else {
                    0
                };
                entry.region.params.clip_meta[3] =
                    (entry.region.params.clip_meta[3] & !CACHED_OUTPUT_FLAG) | new_cached_flag;
                let cached_flag_changed = prev_cached_flag != new_cached_flag;
                if !existing_unchanged || cached_flag_changed {
                    queue.write_buffer(&entry.params, 0, bytemuck::bytes_of(&entry.region.params));
                }
            }
        }

        if !prepared_glass.is_empty() {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live glass filters");
            let pyr_size = pyramid.size;
            let pyr_mips = pyramid.mip_count;
            let pyr_gen = pyramid.generation;
            let content_gen = self.lens_content_generation;

            for (id, mut region) in prepared_glass {
                let crop_size = (region.crop.width, region.crop.height);
                region.params.pool_bounds = pool_bounds(crop_size, pyr_size);
                let active_mips =
                    crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
                region.params.viewport_meta[1] = active_mips.saturating_sub(1) as f32;
                let expected_content_gen = if region.has_lens_content {
                    content_gen
                } else {
                    0
                };

                let prev_cached_flag = self
                    .glass_filters
                    .get(&id)
                    .map_or(0, |f| f.region.params.clip_meta[3] & CACHED_OUTPUT_FLAG);
                let existing_unchanged = self.glass_filters.get(&id).is_some_and(|f| {
                    f.pyramid_generation == pyr_gen
                        && f.lens_content_generation == expected_content_gen
                        && f.region.crop == region.crop
                        && f.region.destination == region.destination
                        && bytes_match_ignoring_cached(
                            &f.region.params,
                            f.region.params.clip_meta[3],
                            region.params,
                            |p| &mut p.clip_meta[3],
                        )
                });
                let crop_damaged = !existing_unchanged
                    || region.has_lens_content
                    || is_crop_damaged(id, region.crop);

                let rebuild_groups = self.glass_filters.get(&id).is_none_or(|f| {
                    f.pyramid_generation != pyr_gen
                        || f.lens_content_generation != expected_content_gen
                        || f.mip_steps.len() != active_mips.saturating_sub(1) as usize
                });

                if rebuild_groups {
                    let params = match self.glass_filters.remove(&id) {
                        Some(existing) => existing.params,
                        None => device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("per-glass optics params"),
                            size: std::mem::size_of::<GlassParams>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                    };
                    let pyramid = self
                        .pyramid
                        .as_ref()
                        .expect("pyramid exists for live glass filters");
                    let mut mip_steps = Vec::with_capacity(active_mips.saturating_sub(1) as usize);
                    for level in 1..active_mips {
                        let step_buf = device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("pyramid mip step params"),
                            size: std::mem::size_of::<MipDownsampleParams>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                        let step_group = self.mip_group(
                            device,
                            &pyramid.mip_views[(level - 1) as usize],
                            &step_buf,
                        );
                        mip_steps.push(MipDownsampleStep {
                            params: step_buf,
                            group: step_group,
                            dst_active_size: mip_size_at(crop_size, level),
                        });
                    }
                    let content_view = if region.has_lens_content {
                        &self
                            .lens_content
                            .as_ref()
                            .expect("lens content target exists")
                            .view
                    } else {
                        &pyramid.mip_views[0]
                    };
                    let composite_group = self.glass_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        content_view,
                        &params,
                    );
                    self.glass_filters.insert(
                        id,
                        GlassFilterEntry {
                            params,
                            pyramid_generation: pyr_gen,
                            lens_content_generation: expected_content_gen,
                            mip_steps,
                            composite_group,
                            cached_output: None,
                            cache_valid: std::cell::Cell::new(false),
                            region,
                        },
                    );
                } else {
                    let entry = self
                        .glass_filters
                        .get_mut(&id)
                        .expect("glass filter exists");
                    entry.region = region;
                }

                // Update per-level mip downsample params whenever the crop or pyramid changes.
                if !existing_unchanged {
                    let entry = self
                        .glass_filters
                        .get_mut(&id)
                        .expect("glass filter exists");
                    for (idx, step) in entry.mip_steps.iter_mut().enumerate() {
                        let dst_level = (idx + 1) as u32;
                        let src_level = idx as u32;
                        let src_active = mip_size_at(crop_size, src_level);
                        let src_tex = mip_size_at(pyr_size, src_level);
                        let dst_active = mip_size_at(crop_size, dst_level);
                        step.dst_active_size = dst_active;
                        let mip_params = MipDownsampleParams {
                            src_bounds: pool_bounds(src_active, src_tex),
                            texel_step: [
                                1.0 / src_tex.0.max(1) as f32,
                                1.0 / src_tex.1.max(1) as f32,
                                dst_active.0 as f32,
                                dst_active.1 as f32,
                            ],
                        };
                        queue.write_buffer(&step.params, 0, bytemuck::bytes_of(&mip_params));
                    }
                }

                let alloc_cached = if crop_damaged {
                    None
                } else {
                    let entry = &self.glass_filters[&id];
                    if !entry.cache_valid.get() {
                        let dest = entry.region.destination;
                        let (_, _, cache_size) = cached_output_geometry(dest);
                        (dest.width > 0
                            && dest.height > 0
                            && entry
                                .cached_output
                                .as_ref()
                                .is_none_or(|c| c.size != cache_size))
                        .then(|| (cache_size, entry.params.clone()))
                    } else {
                        None
                    }
                };
                let newly_allocated_cache = alloc_cached.map(|(dest_size, params)| {
                    let texture = self.texture(
                        device,
                        dest_size,
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let view = texture.create_view(&Default::default());
                    let blit_group = self.glass_group(device, &view, &view, &view, &params);
                    CachedFilterOutput {
                        size: dest_size,
                        view,
                        blit_group,
                    }
                });
                let entry = self
                    .glass_filters
                    .get_mut(&id)
                    .expect("glass filter exists");
                if crop_damaged {
                    entry.cached_output = None;
                    entry.cache_valid.set(false);
                } else if let Some(cached) = newly_allocated_cache {
                    entry.cached_output = Some(cached);
                }
                let new_cached_flag = if entry.cached_output.is_some() {
                    CACHED_OUTPUT_FLAG
                } else {
                    0
                };
                entry.region.params.clip_meta[3] =
                    (entry.region.params.clip_meta[3] & !CACHED_OUTPUT_FLAG) | new_cached_flag;
                let cached_flag_changed = prev_cached_flag != new_cached_flag;
                if !existing_unchanged || cached_flag_changed {
                    queue.write_buffer(&entry.params, 0, bytemuck::bytes_of(&entry.region.params));
                }
            }
        }

        if !prepared_progressive.is_empty() {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live progressive blur filters");
            let pyr_size = pyramid.size;
            let pyr_mips = pyramid.mip_count;
            let pyr_gen = pyramid.generation;

            for (id, mut region) in prepared_progressive {
                let crop_size = (region.crop.width, region.crop.height);
                region.params.pool_bounds = pool_bounds(crop_size, pyr_size);
                let active_mips =
                    crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
                region.params.viewport_meta[1] = active_mips.saturating_sub(1) as f32;

                let prev_cached_flag = self
                    .progressive_filters
                    .get(&id)
                    .map_or(0, |f| f.region.params.clip_meta[3] & CACHED_OUTPUT_FLAG);
                let existing_unchanged = self.progressive_filters.get(&id).is_some_and(|f| {
                    f.pyramid_generation == pyr_gen
                        && f.region.crop == region.crop
                        && f.region.destination == region.destination
                        && bytes_match_ignoring_cached(
                            &f.region.params,
                            f.region.params.clip_meta[3],
                            region.params,
                            |p| &mut p.clip_meta[3],
                        )
                });
                let crop_damaged = !existing_unchanged || is_crop_damaged(id, region.crop);

                let rebuild_groups = self.progressive_filters.get(&id).is_none_or(|f| {
                    f.pyramid_generation != pyr_gen
                        || f.mip_steps.len() != active_mips.saturating_sub(1) as usize
                });

                if rebuild_groups {
                    let params = match self.progressive_filters.remove(&id) {
                        Some(existing) => existing.params,
                        None => device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("per-progressive-blur params"),
                            size: std::mem::size_of::<ProgressiveBlurParams>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                    };
                    let pyramid = self
                        .pyramid
                        .as_ref()
                        .expect("pyramid exists for live progressive blur filters");
                    let mut mip_steps = Vec::with_capacity(active_mips.saturating_sub(1) as usize);
                    for level in 1..active_mips {
                        let step_buf = device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("progressive blur pyramid mip step params"),
                            size: std::mem::size_of::<MipDownsampleParams>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                        let step_group = self.mip_group(
                            device,
                            &pyramid.mip_views[(level - 1) as usize],
                            &step_buf,
                        );
                        mip_steps.push(MipDownsampleStep {
                            params: step_buf,
                            group: step_group,
                            dst_active_size: mip_size_at(crop_size, level),
                        });
                    }
                    let composite_group = self.progressive_blur_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        &params,
                    );
                    self.progressive_filters.insert(
                        id,
                        ProgressiveBlurEntry {
                            params,
                            pyramid_generation: pyr_gen,
                            mip_steps,
                            composite_group,
                            cached_output: None,
                            cache_valid: std::cell::Cell::new(false),
                            region,
                        },
                    );
                } else {
                    let entry = self
                        .progressive_filters
                        .get_mut(&id)
                        .expect("progressive blur filter exists");
                    entry.region = region;
                }

                if !existing_unchanged {
                    let entry = self
                        .progressive_filters
                        .get_mut(&id)
                        .expect("progressive blur filter exists");
                    for (idx, step) in entry.mip_steps.iter_mut().enumerate() {
                        let dst_level = (idx + 1) as u32;
                        let src_level = idx as u32;
                        let src_active = mip_size_at(crop_size, src_level);
                        let src_tex = mip_size_at(pyr_size, src_level);
                        let dst_active = mip_size_at(crop_size, dst_level);
                        step.dst_active_size = dst_active;
                        let mip_params = MipDownsampleParams {
                            src_bounds: pool_bounds(src_active, src_tex),
                            texel_step: [
                                1.0 / src_tex.0.max(1) as f32,
                                1.0 / src_tex.1.max(1) as f32,
                                dst_active.0 as f32,
                                dst_active.1 as f32,
                            ],
                        };
                        queue.write_buffer(&step.params, 0, bytemuck::bytes_of(&mip_params));
                    }
                }

                let alloc_cached = if crop_damaged {
                    None
                } else {
                    let entry = &self.progressive_filters[&id];
                    if !entry.cache_valid.get() {
                        let dest = entry.region.destination;
                        let (_, _, cache_size) = cached_output_geometry(dest);
                        (dest.width > 0
                            && dest.height > 0
                            && entry
                                .cached_output
                                .as_ref()
                                .is_none_or(|c| c.size != cache_size))
                        .then(|| (cache_size, entry.params.clone()))
                    } else {
                        None
                    }
                };
                let newly_allocated_cache = alloc_cached.map(|(dest_size, params)| {
                    let texture = self.texture(
                        device,
                        dest_size,
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let view = texture.create_view(&Default::default());
                    let blit_group = self.progressive_blur_group(device, &view, &view, &params);
                    CachedFilterOutput {
                        size: dest_size,
                        view,
                        blit_group,
                    }
                });
                let entry = self
                    .progressive_filters
                    .get_mut(&id)
                    .expect("progressive blur filter exists");
                if crop_damaged {
                    entry.cached_output = None;
                    entry.cache_valid.set(false);
                } else if let Some(cached) = newly_allocated_cache {
                    entry.cached_output = Some(cached);
                }
                let new_cached_flag = if entry.cached_output.is_some() {
                    CACHED_OUTPUT_FLAG
                } else {
                    0
                };
                entry.region.params.clip_meta[3] =
                    (entry.region.params.clip_meta[3] & !CACHED_OUTPUT_FLAG) | new_cached_flag;
                let cached_flag_changed = prev_cached_flag != new_cached_flag;
                if !existing_unchanged || cached_flag_changed {
                    queue.write_buffer(&entry.params, 0, bytemuck::bytes_of(&entry.region.params));
                }
            }
        }
    }

    pub(crate) fn view(&self) -> Option<&wgpu::TextureView> {
        self.frame.as_ref().map(|f| &f.view)
    }

    pub(crate) fn has_cached_output(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
            || self
                .glass_filters
                .get(&id)
                .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
            || self
                .progressive_filters
                .get(&id)
                .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn wants_cache_populate(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
            || self
                .glass_filters
                .get(&id)
                .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
            || self
                .progressive_filters
                .get(&id)
                .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn mark_cache_populated(&self, id: u64) {
        if let Some(entry) = self.filters.get(&id)
            && entry.cached_output.is_some()
        {
            entry.cache_valid.set(true);
        }
        if let Some(entry) = self.glass_filters.get(&id)
            && entry.cached_output.is_some()
        {
            entry.cache_valid.set(true);
        }
        if let Some(entry) = self.progressive_filters.get(&id)
            && entry.cached_output.is_some()
        {
            entry.cache_valid.set(true);
        }
    }

    pub(crate) fn encode_cached_in_pass<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        id: u64,
        viewport_size: (u32, u32),
    ) -> bool {
        if let Some(legacy) = &self.legacy
            && let Some(entry) = self.filters.get(&id)
            && let Some(cached) = &entry.cached_output
        {
            let scissor = entry.region.destination;
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pass.set_pipeline(&legacy.cached_blit);
            pass.set_bind_group(0, &cached.blit_group, &[]);
            pass.draw(0..3, 0..1);
            pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
            return true;
        }
        if let Some(glass) = &self.glass
            && let Some(entry) = self.glass_filters.get(&id)
            && let Some(cached) = &entry.cached_output
        {
            let scissor = entry.region.destination;
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pass.set_pipeline(&glass.cached_blit);
            pass.set_bind_group(0, &cached.blit_group, &[]);
            pass.draw(0..3, 0..1);
            pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
            return true;
        }
        if let Some(progressive) = &self.progressive
            && let Some(entry) = self.progressive_filters.get(&id)
            && let Some(cached) = &entry.cached_output
        {
            let scissor = entry.region.destination;
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pass.set_pipeline(&progressive.cached_blit);
            pass.set_bind_group(0, &cached.blit_group, &[]);
            pass.draw(0..3, 0..1);
            pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
            return true;
        }
        false
    }

    fn run_blur_and_frost(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        legacy: &LegacyBackdropPipelines,
        pool: &BackdropPool,
        entry: &FilterEntry,
        src_texture: &wgpu::Texture,
    ) {
        let crop = entry.region.crop;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: src_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: crop.x,
                    y: crop.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &pool.snapshot,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: crop.width,
                height: crop.height,
                depth_or_array_layers: 1,
            },
        );
        if entry.needs_blur
            && let (Some(h_view), Some(v_view)) = (&pool.shared_horizontal, &pool.blur_vertical)
        {
            let (bw, bh) = entry.blur_size;
            if entry.blur_factor > 1
                && let Some(group) = &entry.blur_down_group
            {
                let mut pass = begin_pass(
                    encoder,
                    &v_view.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, bw as f32, bh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, bw, bh);
                pass.set_pipeline(&legacy.downsample2_blur);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            for (view, pipeline, group) in [
                (&h_view.view, &legacy.horizontal, &entry.horizontal_group),
                (&v_view.view, &legacy.vertical, &entry.vertical_group),
            ] {
                if let Some(group) = group {
                    let mut pass =
                        begin_pass(encoder, view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                    pass.set_viewport(0.0, 0.0, bw as f32, bh as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, bw, bh);
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        if entry.needs_frost
            && let (Some(h_view), Some(v_view)) = (&pool.shared_horizontal, &pool.frost_vertical)
        {
            let (fw, fh) = entry.frost_size;
            if entry.frost_factor > 1
                && let Some(group) = &entry.frost_down_group
            {
                let down_pipeline = if entry.frost_factor == 4 {
                    &legacy.downsample4
                } else {
                    &legacy.downsample2_frost
                };
                let mut pass = begin_pass(
                    encoder,
                    &v_view.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, fw, fh);
                pass.set_pipeline(down_pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            for (view, pipeline, group) in [
                (&h_view.view, &legacy.fill_horizontal, &entry.frost_h_group),
                (&v_view.view, &legacy.fill_vertical, &entry.frost_v_group),
            ] {
                if let Some(group) = group {
                    let mut pass =
                        begin_pass(encoder, view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                    pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, fw, fh);
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
    }

    fn run_pyramid_downsample_crop(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pyramid: &PyramidPool,
        crop: ScissorRect,
        mip_steps: &[MipDownsampleStep],
        src_texture: &wgpu::Texture,
    ) {
        let Some(downsample_mip) = &self.downsample_mip else {
            return;
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: src_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: crop.x,
                    y: crop.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &pyramid.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: crop.width,
                height: crop.height,
                depth_or_array_layers: 1,
            },
        );
        for (idx, step) in mip_steps.iter().enumerate() {
            let dst_level = idx + 1;
            let (dw, dh) = step.dst_active_size;
            let mut pass = begin_pass(
                encoder,
                &pyramid.mip_views[dst_level],
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            pass.set_viewport(0.0, 0.0, dw as f32, dh as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, dw, dh);
            pass.set_pipeline(downsample_mip);
            pass.set_bind_group(0, &step.group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Captures and downsamples the backdrop Mipmap pyramid for a glass filter before
    /// foreground `uContent` items are drawn to the main target (preventing ghost labels).
    pub(crate) fn capture_glass_pyramid(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_texture: Option<&wgpu::Texture>,
    ) -> bool {
        let src_texture = match &self.frame {
            Some(frame) => &frame.texture,
            None => match target_texture {
                Some(texture) => texture,
                None => return false,
            },
        };
        let (Some(pyramid), Some(entry)) = (&self.pyramid, self.glass_filters.get(&id)) else {
            return false;
        };
        self.run_pyramid_downsample_crop(
            encoder,
            pyramid,
            entry.region.crop,
            &entry.mip_steps,
            src_texture,
        );
        true
    }

    /// Composites a glass filter whose backdrop Mipmap pyramid was already captured via
    /// [`Self::capture_glass_pyramid`] and whose foreground `uContent` was rasterized.
    pub(crate) fn composite_glass_with_prepared_pyramid(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_view: &wgpu::TextureView,
    ) {
        let dst_view = match &self.frame {
            Some(frame) => &frame.view,
            None => target_view,
        };
        let (Some(glass), Some(pyramid), Some(entry)) =
            (&self.glass, &self.pyramid, self.glass_filters.get(&id))
        else {
            return;
        };
        if entry.region.meter {
            let lowest_mip = entry.mip_steps.len() as u32;
            self.luma_meter.borrow_mut().record_copy(
                device,
                encoder,
                id,
                pyramid,
                lowest_mip,
                entry.region.crop,
                entry.region.shape_scissor,
            );
        }
        let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
        let scissor = entry.region.destination;
        pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        pass.set_pipeline(&glass.composite);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn filter(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_texture: Option<&wgpu::Texture>,
        target_view: &wgpu::TextureView,
    ) {
        let (src_texture, dst_view) = match &self.frame {
            Some(frame) => (&frame.texture, &frame.view),
            None => match target_texture {
                Some(texture) => (texture, target_view),
                None => return,
            },
        };
        if let (Some(glass), Some(pyramid), Some(entry)) =
            (&self.glass, &self.pyramid, self.glass_filters.get(&id))
        {
            self.run_pyramid_downsample_crop(
                encoder,
                pyramid,
                entry.region.crop,
                &entry.mip_steps,
                src_texture,
            );
            if entry.region.meter {
                let lowest_mip = entry.mip_steps.len() as u32;
                self.luma_meter.borrow_mut().record_copy(
                    device,
                    encoder,
                    id,
                    pyramid,
                    lowest_mip,
                    entry.region.crop,
                    entry.region.shape_scissor,
                );
            }
            if let Some(cached) = &entry.cached_output {
                let (_, (px, py), (cw, ch)) = cached_output_geometry(entry.region.destination);
                let mut pass = begin_pass(
                    encoder,
                    &cached.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
                pass.set_scissor_rect(
                    px,
                    py,
                    entry.region.destination.width,
                    entry.region.destination.height,
                );
                pass.set_pipeline(&glass.composite);
                pass.set_bind_group(0, &entry.composite_group, &[]);
                pass.draw(0..3, 0..1);
            } else {
                let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
                let scissor = entry.region.destination;
                pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
                pass.set_pipeline(&glass.composite);
                pass.set_bind_group(0, &entry.composite_group, &[]);
                pass.draw(0..3, 0..1);
            }
            return;
        }
        if let (Some(progressive), Some(pyramid), Some(entry)) = (
            &self.progressive,
            &self.pyramid,
            self.progressive_filters.get(&id),
        ) {
            self.run_pyramid_downsample_crop(
                encoder,
                pyramid,
                entry.region.crop,
                &entry.mip_steps,
                src_texture,
            );
            if let Some(cached) = &entry.cached_output {
                let (_, (px, py), (cw, ch)) = cached_output_geometry(entry.region.destination);
                let mut pass = begin_pass(
                    encoder,
                    &cached.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
                pass.set_scissor_rect(
                    px,
                    py,
                    entry.region.destination.width,
                    entry.region.destination.height,
                );
                pass.set_pipeline(&progressive.composite);
                pass.set_bind_group(0, &entry.composite_group, &[]);
                pass.draw(0..3, 0..1);
            } else {
                let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
                let scissor = entry.region.destination;
                pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
                pass.set_pipeline(&progressive.composite);
                pass.set_bind_group(0, &entry.composite_group, &[]);
                pass.draw(0..3, 0..1);
            }
            return;
        }
        let (Some(legacy), Some(pool), Some(entry)) =
            (&self.legacy, &self.pool, self.filters.get(&id))
        else {
            return;
        };
        self.run_blur_and_frost(encoder, legacy, pool, entry, src_texture);
        if let Some(cached) = &entry.cached_output {
            let (_, (px, py), (cw, ch)) = cached_output_geometry(entry.region.destination);
            let mut pass = begin_pass(
                encoder,
                &cached.view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
            pass.set_scissor_rect(
                px,
                py,
                entry.region.destination.width,
                entry.region.destination.height,
            );
            pass.set_pipeline(&legacy.composite);
            pass.set_bind_group(0, &entry.composite_group, &[]);
            pass.draw(0..3, 0..1);
        } else {
            let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
            let scissor = entry.region.destination;
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pass.set_pipeline(&legacy.composite);
            pass.set_bind_group(0, &entry.composite_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    pub(crate) fn present(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let Some(frame) = &self.frame else { return };
        let mut pass = begin_pass(
            encoder,
            target,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_pipeline(&self.blit);
        pass.set_bind_group(0, &frame.blit_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(crate) fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("widget scene/filter pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Rect, Size};

    #[test]
    fn precompute_gaussian_taps_normalizes_and_falls_back_beyond_limit() {
        let (count, center, taps) = precompute_gaussian_taps(8.0);
        assert!(count > 0 && count <= MAX_PRECOMPUTED_TAPS as u32);
        let mut total = center;
        for i in 0..count as usize {
            let slot = i / 2;
            let base = (i % 2) * 2;
            assert!(taps[slot][base] > 0.0);
            total += 2.0 * taps[slot][base + 1];
        }
        assert!(
            (total - 1.0).abs() < 1e-5,
            "gaussian weights must sum to 1, got {total}"
        );

        let (fallback_count, _, _) = precompute_gaussian_taps(40.0);
        assert_eq!(fallback_count, 0);
    }

    #[test]
    fn downsample_and_pool_helpers_follow_thresholds_and_bounds() {
        assert_eq!(blur_downsample_factor(5.9, (64, 64)), 1);
        assert_eq!(blur_downsample_factor(6.0, (31, 64)), 1);
        assert_eq!(blur_downsample_factor(6.0, (32, 32)), 2);

        assert_eq!(frost_downsample_factor(5.9, (128, 128)), 1);
        assert_eq!(frost_downsample_factor(6.0, (32, 32)), 2);
        assert_eq!(frost_downsample_factor(12.0, (63, 64)), 2);
        assert_eq!(frost_downsample_factor(12.0, (64, 64)), 4);

        assert_eq!(pool_bounds((50, 25), (100, 100)), [0.5, 0.25, 0.005, 0.005]);
        assert_eq!(pool_target_size(None, (64, 64)), Some((64, 64)));
        assert_eq!(pool_target_size(Some((100, 100)), (80, 80)), None);
        assert_eq!(
            pool_target_size(Some((100, 100)), (120, 80)),
            Some((120, 100))
        );
        assert_eq!(pool_target_size(Some((200, 200)), (50, 50)), Some((50, 50)));
    }

    #[test]
    fn material_support_uses_broader_sigma_and_never_expands_the_clip_destination() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::backdrop_material(
                Rect::from_min_size(Point::new(100.0, 100.0), Size::new(20.0, 10.0)),
                2.0,
                [2.0; 4],
                crate::EdgeRefraction::new(64.0, 4.0).unwrap(),
                crate::BackdropMaterial::new(
                    10.0,
                    -0.3,
                    crate::BackdropTone {
                        offset: 0.12,
                        slope: -0.34,
                        quadratic: 0.56,
                        saturation: 0.78,
                    },
                    crate::BackdropRim {
                        highlight: 0.3,
                        shade: 0.2,
                    },
                )
                .unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let r = Region::new(&item, &Viewport::new(400, 400, scale)).unwrap();
            assert_eq!(r.destination.x, (100.0 * scale) as u32);
            assert_eq!(r.crop.x, (66.0 * scale) as u32);
            assert_eq!(r.params.material, [10.0 * scale, -0.3, 0.3, 0.2]);
            assert_eq!(r.params.tone, [0.12, -0.34, 0.56, 0.78]);
            assert_eq!(r.params.settings, [2.0 * scale, scale, 5.0, 4.0]);
            assert_eq!(r.params.clip_meta[3], 1);
        }
    }

    #[test]
    fn capped_named_material_is_packed_at_the_renderer_boundary() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::backdrop_material(
                Rect::from_min_size(Point::new(200.0, 200.0), Size::new(200.0, 200.0)),
                64.0,
                [12.0; 4],
                crate::EdgeRefraction::new(f32::MAX, f32::MAX).unwrap(),
                crate::BackdropMaterial::new(
                    f32::MAX,
                    -f32::MAX,
                    crate::BackdropTone {
                        offset: -f32::MAX,
                        slope: f32::MAX,
                        quadratic: -f32::MAX,
                        saturation: f32::MAX,
                    },
                    crate::BackdropRim {
                        highlight: f32::MAX,
                        shade: f32::MAX,
                    },
                )
                .unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let r = Region::new(&item, &Viewport::new(1000, 1000, scale)).unwrap();
            assert_eq!(r.params.material, [64.0 * scale, -1.0, 1.0, 1.0]);
            assert_eq!(r.params.tone, [-2.0, 2.0, -2.0, 2.0]);
            assert_eq!(r.params.settings, [64.0 * scale, scale, 64.0, 32.0]);
            assert_eq!(r.params.clip_meta[3], 1);
        }
    }

    #[test]
    fn refraction_expands_sample_support_only_and_clamps_small_shape_band() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::backdrop_refract(
                Rect::from_min_size(Point::new(30.0, 30.0), Size::new(20.0, 10.0)),
                2.0,
                [2.0; 4],
                crate::EdgeRefraction::new(64.0, 4.0).unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let region = Region::new(&item, &Viewport::new(200, 200, scale)).unwrap();
            assert_eq!(region.destination.x, (30.0 * scale) as u32);
            assert_eq!(region.crop.x, (20.0 * scale) as u32);
            assert_eq!(region.params.settings, [2.0 * scale, scale, 5.0, 4.0]);
        }
    }

    #[test]
    fn bounds_sample_support_without_expanding_destination() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::backdrop_blur(
                Rect::from_min_size(Point::new(2.0, 4.0), Size::new(20.0, 10.0)),
                3.0,
                [2.0; 4],
            ),
        };
        let region = Region::new(&item, &Viewport::new(100, 80, 2.0)).unwrap();
        assert_eq!(
            (
                region.destination.x,
                region.destination.y,
                region.destination.width,
                region.destination.height
            ),
            (4, 8, 40, 20)
        );
        assert_eq!(
            (
                region.crop.x,
                region.crop.y,
                region.crop.width,
                region.crop.height
            ),
            (0, 0, 62, 46)
        );
        assert!(Region::new(&item, &Viewport::new(0, 80, 1.0)).is_none());
    }

    #[test]
    fn invalid_and_offscreen_regions_allocate_no_targets() {
        let viewport = Viewport::new(32, 32, 1.5);
        for (origin, size, sigma) in [
            (Point::ZERO, Size::ZERO, 2.0),
            (Point::new(-50.0, -50.0), Size::new(2.0, 2.0), 2.0),
            (Point::ZERO, Size::new(20.0, 20.0), f32::NAN),
            (Point::ZERO, Size::new(20.0, 20.0), -1.0),
            (Point::new(f32::NAN, 0.0), Size::new(20.0, 20.0), 2.0),
            (
                Point::new(-f32::MAX, 0.0),
                Size::new(f32::INFINITY, 20.0),
                2.0,
            ),
        ] {
            let item = SceneItem {
                id: 1,
                paint_order: 0,
                clips: vec![],
                transform: crate::scene::VisualTransform::IDENTITY,
                lens_capture: None,
                primitive: Primitive::backdrop_blur(
                    Rect::from_min_size(origin, size),
                    sigma,
                    [0.0; 4],
                ),
            };
            assert!(Region::new(&item, &viewport).is_none());
        }
    }

    #[test]
    fn glass_region_expands_destination_by_outset_and_crop_by_reach_across_scales() {
        let mut cache = crate::glass::GlassRecipeCache::new();
        let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(80.0, 64.0));
        let spec = crate::glass::GlassSpec::regular(true);
        let item = SceneItem {
            id: 42,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::glass(rect, [16.0; 4], spec),
        };
        for scale in [1.0f32, 1.5, 2.0] {
            let viewport = Viewport::new(600, 600, scale);
            let region = GlassRegion::new(&item, &viewport, &mut cache, None).unwrap();
            let shape_scissor =
                ExternalDrawContext::compute_scissor(rect, scale, viewport.physical_size);
            assert!(
                region.destination.x < shape_scissor.x && region.destination.y < shape_scissor.y,
                "destination must expand by outset at {scale}x"
            );
            assert!(
                region.destination.width > shape_scissor.width
                    && region.destination.height > shape_scissor.height,
                "destination size must include outset at {scale}x"
            );
            assert!(
                region.crop.x <= region.destination.x && region.crop.y <= region.destination.y,
                "crop must cover destination and reach at {scale}x"
            );
        }
    }

    mod gpu {
        use super::*;

        #[test]
        #[ignore]
        fn lazy_pipelines_and_prewarm_only_glass() {
            let (device, queue) = crate::test_gpu::device();
            let mut backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
            assert!(backdrop.downsample_mip.is_none());
            assert!(backdrop.legacy.is_none());
            assert!(backdrop.glass.is_none());
            assert!(backdrop.progressive.is_none());

            backdrop.prewarm_glass(&device);
            assert!(backdrop.downsample_mip.is_some());
            assert!(backdrop.glass.is_some());
            assert!(backdrop.legacy.is_none());
            assert!(backdrop.progressive.is_none());

            let mut lazy_backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
            let item = SceneItem {
                id: 7,
                paint_order: 0,
                clips: vec![],
                transform: crate::scene::VisualTransform::IDENTITY,
                lens_capture: None,
                primitive: Primitive::glass(
                    Rect::from_min_size(Point::new(16.0, 16.0), Size::new(80.0, 64.0)),
                    [12.0; 4],
                    crate::glass::GlassSpec::regular(true),
                ),
            };
            lazy_backdrop.prepare(
                &device,
                &queue,
                &Viewport::new(320, 240, 1.0),
                &[item],
                false,
                &HashMap::new(),
                |_, _| true,
            );
            assert!(lazy_backdrop.downsample_mip.is_some());
            assert!(lazy_backdrop.glass.is_some());
            assert!(lazy_backdrop.legacy.is_none());
            assert!(lazy_backdrop.progressive.is_none());
        }
    }
}
