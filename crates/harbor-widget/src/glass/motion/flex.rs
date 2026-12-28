//! Tactile `Flex` (press growth, drag lean/stretch, pointer glow) and `Drift`
//! (velocity-coupled squash/stretch) motion controllers for Liquid Glass surfaces.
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

use crate::animation::{SpringSpec, TransitionSpec, soft};
use crate::glass::GlassGlow;
use crate::layout::Point;
use crate::scene::VisualTransform;
use crate::view::BuildCx;

/// Default desktop mouse attenuation multiplier (`0.5x` of direct touch give).
pub const DESKTOP_MOUSE_ATTENUATION: f32 = 0.5;

/// Input pointer modality controlling desktop attenuation of tactile glass give.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerKind {
    /// Desktop mouse / trackpad cursor (50% give by default).
    #[default]
    Mouse,
    /// Direct touch or stylus contact (100% give).
    #[cfg_attr(not(test), allow(dead_code))]
    Touch,
}

impl PointerKind {
    /// Returns the give multiplier (`mouse_attenuation` for [`Self::Mouse`], `1.0` for [`Self::Touch`]).
    pub fn attenuation(self, mouse_attenuation: f32) -> f32 {
        match self {
            Self::Mouse => {
                if mouse_attenuation.is_finite() {
                    mouse_attenuation.clamp(0.0, 1.0)
                } else {
                    DESKTOP_MOUSE_ATTENUATION
                }
            }
            Self::Touch => 1.0,
        }
    }
}

// ── Flex ────────────────────────────────────────────────────────────────────

/// Tuning parameters for [`Flex`] tactile press growth, drag lean/stretch, and glow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexConfig {
    /// Fractional scale growth on press at full (`1.0x`) give (e.g. `0.08` => `1.08x`).
    pub press_scale: f32,
    /// Peak directional scale stretch along the drag axis at full give.
    pub drag_stretch: f32,
    /// Peak rubber-banded translation lean (in logical dp) at full give.
    pub drag_lean_dp: f32,
    /// Characteristic drag distance (in logical dp) for [`soft`] rubber-band compression.
    pub drag_range_dp: f32,
    /// Hard safety clamp on `|scale - 1.0|` so scale always stays bounded and strictly positive.
    pub max_scale_delta: f32,
    /// Spring governing scale and translation return.
    pub spring: SpringSpec,
    /// Spring governing pointer glow intensity.
    pub glow_spring: SpringSpec,
    /// Peak glow intensity when pressed (`0.0..=1.0`).
    pub press_glow: f32,
    /// Subtle glow intensity when hovered (`0.0..=1.0`).
    pub hover_glow: f32,
    /// Attenuation factor applied when [`PointerKind::Mouse`] is active (default `0.5`).
    pub mouse_attenuation: f32,
}

impl Default for FlexConfig {
    fn default() -> Self {
        Self {
            press_scale: 0.08,
            drag_stretch: 0.10,
            drag_lean_dp: 10.0,
            drag_range_dp: 64.0,
            max_scale_delta: 0.24,
            spring: SpringSpec::from_response_damping(0.28, 0.72),
            glow_spring: SpringSpec::from_response_damping(0.24, 0.92),
            press_glow: 1.0,
            hover_glow: 0.42,
            mouse_attenuation: DESKTOP_MOUSE_ATTENUATION,
        }
    }
}

/// Per-frame interaction input for [`Flex`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexInput {
    pub pressed: bool,
    pub hovered: bool,
    /// Pointer position in logical window coordinates (drives [`GlassGlow`]).
    pub pointer_position: Point,
    /// Drag displacement from press origin in logical dp.
    pub drag_delta: Point,
    /// Transform origin in logical window coordinates (typically the widget center).
    pub origin: Point,
    /// Input modality (`Mouse` receives `0.5x` give; `Touch` receives `1.0x`).
    pub pointer_kind: PointerKind,
    /// Optional one-shot translation velocity impulse (dp/s) injected on release/flick.
    pub release_impulse: Option<Point>,
}

impl Default for FlexInput {
    fn default() -> Self {
        Self {
            pressed: false,
            hovered: false,
            pointer_position: Point::ZERO,
            drag_delta: Point::ZERO,
            origin: Point::ZERO,
            pointer_kind: PointerKind::default(),
            release_impulse: None,
        }
    }
}

/// Evaluated [`Flex`] visual output for the current frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexOutput {
    /// Layout-neutral 2D visual transform (`VisualTransform::IDENTITY` when settled at rest).
    pub transform: VisualTransform,
    /// Pointer-tracking specular glow (`GlassGlow::NONE` when settled and idle).
    pub glow: GlassGlow,
    /// Current animated press progress (`0.0..=1.0`).
    pub press_progress: f32,
    /// `true` while any internal spring is still active (`ControlFlowEffect::Poll`).
    pub is_animating: bool,
}

/// Tactile press-growth, drag-lean/stretch, and pointer-glow controller driven
/// by `Runtime::update(now)`.
pub struct Flex;

impl Flex {
    /// Computes the target `(scale_x, scale_y, translate_x, translate_y, glow_intensity)`
    /// for a given [`FlexConfig`] and [`FlexInput`].
    pub fn compute_targets(config: FlexConfig, input: FlexInput) -> (f32, f32, f32, f32, f32) {
        let att = input.pointer_kind.attenuation(config.mouse_attenuation);
        let max_delta = if config.max_scale_delta.is_finite() {
            config.max_scale_delta.clamp(0.0, 0.5)
        } else {
            0.24
        };
        let range = if config.drag_range_dp.is_finite() && config.drag_range_dp > 0.0 {
            config.drag_range_dp
        } else {
            64.0
        };

        let (sx, sy, tx, ty) = if input.pressed {
            let press_growth = config.press_scale.max(0.0) * att;
            let dx = if input.drag_delta.x.is_finite() {
                input.drag_delta.x
            } else {
                0.0
            };
            let dy = if input.drag_delta.y.is_finite() {
                input.drag_delta.y
            } else {
                0.0
            };

            let soft_x = soft(dx, range);
            let soft_y = soft(dy, range);
            let norm_x = soft_x / range;
            let norm_y = soft_y / range;

            let lean_x = norm_x * config.drag_lean_dp.max(0.0) * att;
            let lean_y = norm_y * config.drag_lean_dp.max(0.0) * att;

            // Directional stretch along the dominant drag axis with volume-preserving
            // perpendicular squash.
            let stretch_gain = config.drag_stretch.max(0.0) * att;
            let stretch_x = (norm_x.abs() - 0.5 * norm_y.abs()) * stretch_gain;
            let stretch_y = (norm_y.abs() - 0.5 * norm_x.abs()) * stretch_gain;

            let sx = (1.0 + press_growth + stretch_x).clamp(1.0 - max_delta, 1.0 + max_delta);
            let sy = (1.0 + press_growth + stretch_y).clamp(1.0 - max_delta, 1.0 + max_delta);
            (sx, sy, lean_x, lean_y)
        } else {
            (1.0, 1.0, 0.0, 0.0)
        };

        let glow = if input.pressed {
            config.press_glow.clamp(0.0, 1.0)
        } else if input.hovered {
            config.hover_glow.clamp(0.0, 1.0)
        } else {
            0.0
        };

        (sx, sy, tx, ty, glow)
    }

    /// Runtime-driven `BuildCx` hook for [`Flex`].
    ///
    /// Registers spring tracks with `Runtime::update(now)` (`Poll` -> `Wait`) and
    /// snaps immediately to targets with `0` `Poll` frames when `cx.theme().reduced_motion` is true.
    pub fn use_motion(cx: &mut BuildCx, config: FlexConfig, input: FlexInput) -> FlexOutput {
        let (target_sx, target_sy, target_tx, target_ty, target_glow) =
            Self::compute_targets(config, input);
        let spring = TransitionSpec::spring(config.spring);
        let glow_spring = TransitionSpec::spring(config.glow_spring);
        let (imp_x, imp_y) = input
            .release_impulse
            .map(|p| (p.x, p.y))
            .unwrap_or((0.0, 0.0));

        let sx = cx.use_animated_f32(target_sx, spring);
        let sy = cx.use_animated_f32(target_sy, spring);
        let tx = cx.use_animated_f32_with_impulse(target_tx, imp_x, spring);
        let ty = cx.use_animated_f32_with_impulse(target_ty, imp_y, spring);
        let glow = cx.use_animated_f32(target_glow, glow_spring);
        let press = cx.use_animated_f32(if input.pressed { 1.0 } else { 0.0 }, spring);

        let is_animating = sx.is_animating()
            || sy.is_animating()
            || tx.is_animating()
            || ty.is_animating()
            || glow.is_animating()
            || press.is_animating();

        let max_delta = if config.max_scale_delta.is_finite() {
            config.max_scale_delta.clamp(0.0, 0.5)
        } else {
            0.24
        };
        let clamped_sx = sx.value().clamp(1.0 - max_delta, 1.0 + max_delta);
        let clamped_sy = sy.value().clamp(1.0 - max_delta, 1.0 + max_delta);

        let transform = if !is_animating
            && (clamped_sx - 1.0).abs() <= 1e-4
            && (clamped_sy - 1.0).abs() <= 1e-4
            && tx.value().abs() <= 1e-4
            && ty.value().abs() <= 1e-4
        {
            VisualTransform::IDENTITY
        } else {
            VisualTransform::new(
                sanitize_point(input.origin),
                clamped_sx,
                clamped_sy,
                sanitize_finite(tx.value()),
                sanitize_finite(ty.value()),
            )
            .unwrap_or(VisualTransform::IDENTITY)
        };

        let glow_val = glow.value().clamp(0.0, 1.0);
        let glass_glow = if glow_val <= 1e-4 {
            GlassGlow::NONE
        } else {
            GlassGlow::new(sanitize_point(input.pointer_position), glow_val)
                .unwrap_or(GlassGlow::NONE)
        };

        FlexOutput {
            transform,
            glow: glass_glow,
            press_progress: press.value().clamp(0.0, 1.0),
            is_animating,
        }
    }
}

// ── Drift ───────────────────────────────────────────────────────────────────

/// Tuning parameters for [`Drift`] velocity-coupled squash and stretch on moving lenses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriftConfig {
    /// Scale stretch sensitivity per logical dp/s of velocity.
    pub stretch_gain: f32,
    /// Braking squash sensitivity when deceleration opposes velocity.
    pub brake_squash_gain: f32,
    /// Asymptotic rubber-band ceiling on scale distortion (`|scale - 1.0| < max_stretch`).
    pub max_stretch: f32,
    /// Spring governing smooth recovery back to `(1.0, 1.0)`.
    pub spring: SpringSpec,
    /// Attenuation factor applied for [`PointerKind::Mouse`] (default `0.5`).
    pub mouse_attenuation: f32,
}

impl Default for DriftConfig {
    fn default() -> Self {
        Self {
            stretch_gain: 0.00032,
            brake_squash_gain: 0.00022,
            max_stretch: 0.16,
            spring: SpringSpec::from_response_damping(0.24, 0.78),
            mouse_attenuation: DESKTOP_MOUSE_ATTENUATION,
        }
    }
}

/// Per-frame kinematic input for [`Drift`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriftInput {
    /// Current velocity of the moving lens in logical dp/s.
    pub velocity: Point,
    /// Optional acceleration in logical dp/s²; when opposing `velocity` (`v * a < 0`),
    /// produces braking squash along the motion axis.
    pub acceleration: Point,
    /// Transform origin in logical window coordinates (typically the lens center).
    pub origin: Point,
    /// Input modality (`Mouse` receives `0.5x` give; `Touch` receives `1.0x`).
    pub pointer_kind: PointerKind,
}

impl Default for DriftInput {
    fn default() -> Self {
        Self {
            velocity: Point::ZERO,
            acceleration: Point::ZERO,
            origin: Point::ZERO,
            pointer_kind: PointerKind::default(),
        }
    }
}

/// Evaluated [`Drift`] visual distortion for the current frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriftOutput {
    /// Layout-neutral 2D scale transform (`VisualTransform::IDENTITY` when settled at rest).
    pub transform: VisualTransform,
    /// `true` while the drift spring is still settling.
    pub is_animating: bool,
}

/// Velocity-coupled squash/stretch controller for moving glass lenses.
pub struct Drift;

impl Drift {
    /// Computes target `(scale_x, scale_y)` from live velocity and optional braking acceleration.
    ///
    /// - Positive motion along an axis stretches that axis (`> 1.0`) and squashes the
    ///   perpendicular axis (`< 1.0`).
    /// - Braking (`velocity * acceleration < 0`) reverses the sign along the braking axis
    ///   (compressing along motion and expanding perpendicularly).
    pub fn compute_target_scale(config: DriftConfig, input: DriftInput) -> (f32, f32) {
        let att = input.pointer_kind.attenuation(config.mouse_attenuation);
        let max_s = if config.max_stretch.is_finite() {
            config.max_stretch.clamp(0.0, 0.4)
        } else {
            0.16
        };
        if max_s <= 0.0 || att <= 0.0 {
            return (1.0, 1.0);
        }

        let vx = sanitize_finite(input.velocity.x);
        let vy = sanitize_finite(input.velocity.y);
        let ax = sanitize_finite(input.acceleration.x);
        let ay = sanitize_finite(input.acceleration.y);

        let stretch_gain = config.stretch_gain.max(0.0) * att;
        let brake_gain = config.brake_squash_gain.max(0.0) * att;

        let axis_strain = |v: f32, a: f32| -> f32 {
            let stretch = v.abs() * stretch_gain;
            let braking = if v * a < 0.0 {
                a.abs() * brake_gain
            } else {
                0.0
            };
            soft(stretch - braking, max_s)
        };

        let ex = axis_strain(vx, ax);
        let ey = axis_strain(vy, ay);

        // Volume-preserving cross-coupling: stretching X squashes Y by ~0.5x and vice versa.
        let dx = (ex - 0.5 * ey).clamp(-max_s, max_s);
        let dy = (ey - 0.5 * ex).clamp(-max_s, max_s);

        ((1.0 + dx).max(0.5), (1.0 + dy).max(0.5))
    }

    /// Runtime-driven `BuildCx` hook for [`Drift`].
    ///
    /// Snaps immediately to target scale with `0` `Poll` frames when `cx.theme().reduced_motion` is true.
    pub fn use_motion(cx: &mut BuildCx, config: DriftConfig, input: DriftInput) -> DriftOutput {
        let (target_sx, target_sy) = Self::compute_target_scale(config, input);
        let spring = TransitionSpec::spring(config.spring);

        let sx = cx.use_animated_f32(target_sx, spring);
        let sy = cx.use_animated_f32(target_sy, spring);
        let is_animating = sx.is_animating() || sy.is_animating();

        let max_s = if config.max_stretch.is_finite() {
            config.max_stretch.clamp(0.0, 0.4)
        } else {
            0.16
        };
        let clamped_sx = sx.value().clamp(1.0 - max_s, 1.0 + max_s);
        let clamped_sy = sy.value().clamp(1.0 - max_s, 1.0 + max_s);

        let transform = if !is_animating
            && (clamped_sx - 1.0).abs() <= 1e-4
            && (clamped_sy - 1.0).abs() <= 1e-4
        {
            VisualTransform::IDENTITY
        } else {
            VisualTransform::new(
                sanitize_point(input.origin),
                clamped_sx,
                clamped_sy,
                0.0,
                0.0,
            )
            .unwrap_or(VisualTransform::IDENTITY)
        };

        DriftOutput {
            transform,
            is_animating,
        }
    }
}

#[inline]
fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn sanitize_point(p: Point) -> Point {
    Point::new(sanitize_finite(p.x), sanitize_finite(p.y))
}
