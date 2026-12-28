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
pub(super) struct GlassParams {
    pub(super) crop: [f32; 4],
    pub(super) viewport_meta: [f32; 4], // scale, max_lod, dest_even_x, dest_even_y
    pub(super) pool_bounds: [f32; 4],   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    pub(super) clip_rect0: [f32; 4],
    pub(super) clip_radii0: [f32; 4],
    pub(super) clip_rect1: [f32; 4],
    pub(super) clip_radii1: [f32; 4],
    pub(super) clip_meta: [u32; 4], // clip_count, mode0, mode1, flags (1=dark, 2=sRGB, 4=lens_content, 16=cached_output)
    pub(super) blur_refract: [f32; 4],
    pub(super) refract_rays: [f32; 4],
    pub(super) bleed_params: [f32; 4],
    pub(super) rim_params: [f32; 4],
    pub(super) rim_extra: [f32; 4],
    pub(super) shadow_params: [f32; 4],
    pub(super) glow_params: [f32; 4],
    pub(super) glow_levels: [f32; 4],
    pub(super) lens_params: [f32; 4],
    pub(super) content_viewport: [f32; 4],
    pub(super) tone_row0: [f32; 4],
    pub(super) tone_row1: [f32; 4],
    pub(super) tone_row2: [f32; 4],
    pub(super) bleed_row0: [f32; 4],
    pub(super) bleed_row1: [f32; 4],
    pub(super) bleed_row2: [f32; 4],
    pub(super) tint_row0: [f32; 4],
    pub(super) tint_row1: [f32; 4],
    pub(super) tint_row2: [f32; 4],
    pub(super) group_meta: [f32; 4], // shape_count (1..=8), melt, soft, 0
    pub(super) shapes: [[f32; 4]; 8],
    pub(super) shape_radii: [[f32; 4]; 8],
}

pub(super) struct GlassRegion {
    pub(super) crop: ScissorRect,
    pub(super) destination: ScissorRect,
    pub(super) shape_scissor: ScissorRect,
    pub(super) meter: bool,
    pub(super) has_lens_content: bool,
    pub(super) params: GlassParams,
}

impl GlassRegion {
    pub(super) fn new(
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
                } => (
                    *rect,
                    *corner_radii,
                    shapes.as_slice(),
                    *melt,
                    *soft,
                    spec.inner(),
                ),
                _ => return None,
            };
        if !viewport.is_drawable()
            || !viewport.scale_factor.is_finite()
            || viewport.scale_factor <= 0.0
        {
            return None;
        }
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

        let expanded_rect = out.expand_rect(union_rect);
        let destination = clip_destination(
            ExternalDrawContext::compute_scissor(expanded_rect, scale, viewport.physical_size),
            &item.clips,
            scale,
            viewport.physical_size,
        )?;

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

        Some(Self {
            crop,
            destination,
            shape_scissor,
            meter,
            has_lens_content,
            params: GlassParams {
                crop: [x as f32, y as f32, crop.width as f32, crop.height as f32],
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
                content_viewport: [vp_w, vp_h, 0.5 / vp_w, 0.5 / vp_h],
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

pub(super) struct GlassFilterEntry {
    pub(super) params: wgpu::Buffer,
    pub(super) pyramid_generation: u64,
    pub(super) lens_content_generation: u64,
    pub(super) mip_steps: Vec<MipDownsampleStep>,
    pub(super) composite_group: wgpu::BindGroup,
    pub(super) cached_output: Option<CachedFilterOutput>,
    pub(super) cache_valid: std::cell::Cell<bool>,
    pub(super) region: GlassRegion,
}

impl FilterEntryAccess for GlassFilterEntry {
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
