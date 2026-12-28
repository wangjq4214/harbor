//! `Lens` motion controller interpolating between lowered/rest recipes and lifted
//! `Lens`/`Knob`/`Thumb` recipes, geometry, `uContent` activation, and `Drift`
//! velocity squash/stretch.
//!
//! Motion model adapted from Glass-HQ/liquid-glass (MIT).
//!
//! Copyright (c) 2026 Glass HQ
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use crate::animation::{SpringSpec, TransitionSpec};
use crate::glass::motion::flex::{Drift, DriftConfig, DriftInput, PointerKind};
use crate::glass::{GlassMaterial, GlassRecipe, GlassSpec, LensContentSpec, mix_recipes};
use crate::layout::{Point, Size};
use crate::scene::VisualTransform;
use crate::view::BuildCx;

/// Computes the lowered/rest optical recipe (`lowered` in upstream `recipe.ts`)
/// corresponding to a resting `Lens`, `Knob`, or `Thumb` control before lift.
///
/// Flattens refraction, outer shadow, and edge bleed while keeping a subtle,
/// crisp resting surface so `mix_recipes(&rest, &lifted, lift)` transitions
/// smoothly without abrupt pops.
pub fn lowered_recipe(material: GlassMaterial, shortest_side_dp: f32, dark: bool) -> GlassRecipe {
    let lifted = GlassRecipe::for_surface(material, shortest_side_dp, dark);
    GlassRecipe {
        blur_center: lifted.blur_center * 0.25,
        blur_edge: lifted.blur_edge * 0.25,
        blur_depth: lifted.blur_depth * 0.5,
        refract_inner_width: lifted.refract_inner_width * 0.2,
        refract_inner_strength: 0.0,
        refract_outer_width: lifted.refract_outer_width * 0.2,
        refract_outer_strength: 0.0,
        ovalization: lifted.ovalization * 0.2,
        bleed_amount: 0.0,
        bleed_width: lifted.bleed_width * 0.5,
        bleed_offset: lifted.bleed_offset * 0.5,
        tone_lift: lifted.tone_lift * 0.5,
        tone_gain: 1.0 + (lifted.tone_gain - 1.0) * 0.5,
        tone_saturation: 1.0 + (lifted.tone_saturation - 1.0) * 0.35,
        bleed_saturation: 1.0,
        rim_top_gain: lifted.rim_top_gain * 0.22,
        rim_bottom_gain: lifted.rim_bottom_gain * 0.2,
        rim_saturation: 1.0 + (lifted.rim_saturation - 1.0) * 0.3,
        rim_width: lifted.rim_width * 0.85,
        rim_diffuse: lifted.rim_diffuse * 0.25,
        hairline_opacity: lifted.hairline_opacity * 0.35,
        hairline_width: lifted.hairline_width,
        ring_opacity: lifted.ring_opacity * 0.25,
        ring_width: lifted.ring_width,
        shadow_opacity: lifted.shadow_opacity * 0.18,
        shadow_blur: lifted.shadow_blur * 0.35,
        shadow_offset_y: lifted.shadow_offset_y * 0.3,
        glow_lift: lifted.glow_lift * 0.5,
        glow_spot: lifted.glow_spot * 0.5,
        glow_radius: lifted.glow_radius,
        squircle_n: lifted.squircle_n,
    }
}

/// Configuration for [`Lens`] rest <-> lifted interpolation and coupled [`Drift`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensConfig {
    /// Target lifted optical material (`Lens`, `Knob`, or `Thumb`).
    pub lifted_material: GlassMaterial,
    /// Active dark/light scheme for resolving rest and lifted recipes.
    pub dark: bool,
    /// Resting size of the pill/thumb (in logical dp).
    pub rest_size: Size,
    /// Lifted size of the lens (in logical dp).
    pub lifted_size: Size,
    /// Resting corner radius (in logical dp).
    pub rest_radius: f32,
    /// Lifted corner radius (in logical dp).
    pub lifted_radius: f32,
    /// Spring governing lift progress (`0.0` rest <-> `1.0` lifted).
    pub lift_spring: SpringSpec,
    /// Spring governing lens center translation along its track.
    pub position_spring: SpringSpec,
    /// Target foreground `uContent` refraction and RGB fringe spec at full lift (`1.0`).
    pub lens_content: LensContentSpec,
    /// Coupled [`Drift`] configuration reacting to lens motion velocity/braking.
    pub drift: DriftConfig,
    /// Minimum lift threshold above which `uContent` foreground capture activates.
    pub content_activation_threshold: f32,
}

impl Default for LensConfig {
    fn default() -> Self {
        Self {
            lifted_material: GlassMaterial::Lens,
            dark: true,
            rest_size: Size::new(96.0, 40.0),
            lifted_size: Size::new(104.0, 46.0),
            rest_radius: 18.0,
            lifted_radius: 22.0,
            lift_spring: SpringSpec::from_response_damping(0.26, 0.78),
            position_spring: SpringSpec::from_response_damping(0.30, 0.82),
            lens_content: LensContentSpec::default(),
            drift: DriftConfig::default(),
            content_activation_threshold: 0.02,
        }
    }
}

/// Per-frame interaction input for [`Lens`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensInput {
    /// Whether the lens is currently lifted (pressed/dragging).
    pub lifted: bool,
    /// Target center position of the lens in logical coordinates.
    pub target_center: Point,
    /// Input modality (`Mouse` receives `0.5x` drift give; `Touch` receives `1.0x`).
    pub pointer_kind: PointerKind,
    /// Optional explicit acceleration (dp/s²) for [`Drift`] braking; when `None`,
    /// derived analytically from the position spring's instantaneous restoring force.
    pub acceleration: Option<Point>,
}

impl Default for LensInput {
    fn default() -> Self {
        Self {
            lifted: false,
            target_center: Point::ZERO,
            pointer_kind: PointerKind::default(),
            acceleration: None,
        }
    }
}

/// Evaluated [`Lens`] optical, geometric, and kinematic state for the current frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensOutput {
    /// Clamped lift factor (`0.0` = lowered/rest, `1.0` = lifted).
    pub lift: f32,
    /// Current spring-animated lens center in logical coordinates.
    pub center: Point,
    /// Current lens velocity in logical dp/s.
    pub velocity: Point,
    /// Interpolated lens size in logical dp.
    pub size: Size,
    /// Interpolated corner radius in logical dp.
    pub corner_radius: f32,
    /// Linearly interpolated optical recipe between lowered/rest and lifted material.
    pub recipe: GlassRecipe,
    /// Active `uContent` foreground refraction/fringe spec when lifted; `None` at rest.
    pub lens_content: Option<LensContentSpec>,
    /// `true` when `uContent` foreground capture should be active this frame.
    pub u_content_active: bool,
    /// Coupled [`Drift`] 2D visual scale transform (`VisualTransform::IDENTITY` at rest).
    pub transform: VisualTransform,
    /// `true` while lift, position, or drift springs are active (`ControlFlowEffect::Poll`).
    pub is_animating: bool,
}

impl LensOutput {
    /// Builds a ready-to-render [`GlassSpec`] using the interpolated recipe and
    /// active `uContent` foreground capture spec.
    pub fn glass_spec(&self, material: GlassMaterial, dark: bool) -> GlassSpec {
        let mut spec = GlassSpec::new(material, dark).lens_content(self.lens_content);
        spec.recipe_override = Some(self.recipe);
        spec
    }
}

/// Rest <-> lifted recipe/geometry/uContent controller with coupled [`Drift`].
pub struct Lens;

impl Lens {
    /// Pure helper evaluating interpolated `(size, corner_radius, recipe, lens_content)`
    /// at a given `lift` in `[0.0, 1.0]`.
    pub fn evaluate_state(
        config: LensConfig,
        lift: f32,
    ) -> (Size, f32, GlassRecipe, Option<LensContentSpec>) {
        let t = if lift.is_finite() {
            lift.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let width = lerp(config.rest_size.width, config.lifted_size.width, t).max(0.0);
        let height = lerp(config.rest_size.height, config.lifted_size.height, t).max(0.0);
        let size = Size::new(width, height);
        let corner_radius = lerp(config.rest_radius, config.lifted_radius, t).max(0.0);

        let shortest = width.min(height);
        let rest_recipe = lowered_recipe(config.lifted_material, shortest, config.dark);
        let lifted_recipe = GlassRecipe::for_surface(config.lifted_material, shortest, config.dark);
        let recipe = mix_recipes(&rest_recipe, &lifted_recipe, t);

        let threshold = if config.content_activation_threshold.is_finite() {
            config.content_activation_threshold.clamp(0.0, 1.0)
        } else {
            0.02
        };
        let lens_content = if t > threshold {
            let scaled = LensContentSpec {
                content_refract: config.lens_content.content_refract * t,
                content_scale: 1.0 + (config.lens_content.content_scale - 1.0) * t,
                fringe: config.lens_content.fringe * t,
                fringe_width: config.lens_content.fringe_width,
            };
            scaled.validate().ok()
        } else {
            None
        };

        (size, corner_radius, recipe, lens_content)
    }

    /// Runtime-driven `BuildCx` hook for [`Lens`].
    ///
    /// Registers lift, position, and coupled [`Drift`] springs with `Runtime::update(now)`
    /// and snaps immediately with `0` `Poll` frames when `cx.theme().reduced_motion` is true.
    pub fn use_motion(cx: &mut BuildCx, config: LensConfig, input: LensInput) -> LensOutput {
        let lift_target = if input.lifted { 1.0 } else { 0.0 };
        let lift_spec = TransitionSpec::spring(config.lift_spring);
        let pos_spec = TransitionSpec::spring(config.position_spring);

        let lift_anim = cx.use_animated_f32(lift_target, lift_spec);
        let cx_anim = cx.use_animated_f32(sanitize_finite(input.target_center.x), pos_spec);
        let cy_anim = cx.use_animated_f32(sanitize_finite(input.target_center.y), pos_spec);

        let center = Point::new(cx_anim.value(), cy_anim.value());
        let velocity = Point::new(cx_anim.velocity(), cy_anim.velocity());

        // Derive instantaneous spring acceleration for automatic braking squash when not supplied.
        let acceleration = input.acceleration.unwrap_or_else(|| {
            let m = config.position_spring.mass.max(1e-4);
            let k = config.position_spring.stiffness.max(0.0);
            let c = config.position_spring.damping.max(0.0);
            let ax = (-k * (center.x - cx_anim.target()) - c * velocity.x) / m;
            let ay = (-k * (center.y - cy_anim.target()) - c * velocity.y) / m;
            Point::new(ax, ay)
        });

        let drift_out = Drift::use_motion(
            cx,
            config.drift,
            DriftInput {
                velocity,
                acceleration,
                origin: center,
                pointer_kind: input.pointer_kind,
            },
        );

        let lift = lift_anim.value().clamp(0.0, 1.0);
        let (size, corner_radius, recipe, lens_content) = Self::evaluate_state(config, lift);
        let u_content_active = lens_content.is_some();
        let is_animating = lift_anim.is_animating()
            || cx_anim.is_animating()
            || cy_anim.is_animating()
            || drift_out.is_animating;

        LensOutput {
            lift,
            center,
            velocity,
            size,
            corner_radius,
            recipe,
            lens_content,
            u_content_active,
            transform: drift_out.transform,
            is_animating,
        }
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}
