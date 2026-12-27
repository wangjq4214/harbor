//! `Morph` motion controller driving two-shape `GlassGroup` liquid menu open/close
//! transitions (`trigger` + `menu` shapes, Clark `soft` parameter, smooth-union
//! `melt`, and softened menu content cut geometry).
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
use crate::glass::GlassShape;
use crate::layout::{Point, Rect};
use crate::view::BuildCx;

/// Configuration for [`Morph`] two-shape liquid menu open/close transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphConfig {
    /// Spring used when opening (`0.0 -> 1.0`).
    pub open_spring: SpringSpec,
    /// Spring used when closing (`1.0 -> 0.0`).
    pub close_spring: SpringSpec,
    /// Peak Clark-formula `soft` radius (in logical dp) reached mid-transition.
    /// Tapers smoothly to `0.0` at both closed (`0.0`) and open (`1.0`) rest states.
    pub peak_soft: f32,
    /// Peak smooth-union `melt` radius (in logical dp) bridging trigger and menu
    /// during emergence/collapse.
    pub peak_melt: f32,
    /// Corner radii `[tl, tr, br, bl]` of the trigger shape (in logical dp).
    pub trigger_radii: [f32; 4],
    /// Corner radii `[tl, tr, br, bl]` of the fully open menu panel (in logical dp).
    pub menu_radii: [f32; 4],
}

impl Default for MorphConfig {
    fn default() -> Self {
        Self {
            open_spring: SpringSpec::from_response_damping(0.34, 0.82),
            close_spring: SpringSpec::from_response_damping(0.28, 0.90),
            peak_soft: 18.0,
            peak_melt: 22.0,
            trigger_radii: [14.0; 4],
            menu_radii: [18.0; 4],
        }
    }
}

/// Per-frame geometry and open/close target for [`Morph`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphInput {
    /// Whether the liquid menu should be open.
    pub open: bool,
    /// Layout bounds of the trigger button/pill in logical coordinates.
    pub trigger_rect: Rect,
    /// Target layout bounds of the expanded menu panel in logical coordinates.
    pub menu_rect: Rect,
}

/// Evaluated two-shape `GlassGroup` geometry and softened content cut for [`Morph`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphOutput {
    /// Clamped morph progress (`0.0` = collapsed into trigger, `1.0` = open menu).
    pub progress: f32,
    /// Whether the morphing menu subtree should remain mounted this frame
    /// (stays `true` while closing until settled, then unmounts cleanly).
    pub mounted: bool,
    /// Trigger glass shape (`shapes[0]`).
    pub trigger_shape: GlassShape,
    /// Interpolated menu glass shape (`shapes[1]`), flowing from `trigger_rect` to `menu_rect`.
    pub menu_shape: GlassShape,
    /// Convenience two-shape pair `[trigger_shape, menu_shape]` for `GlassGroup` / `Primitive::Glass`.
    pub shapes: [GlassShape; 2],
    /// Clark-formula `soft` parameter (in logical dp) for `GlassGroup::soft`.
    pub soft: f32,
    /// Smooth-union `melt` parameter (in logical dp) for `GlassGroup::melt`.
    pub melt: f32,
    /// Softened clip/cut rectangle constraining menu content to the morphing contour.
    pub content_clip: Rect,
    /// Corner radii matching `content_clip`.
    pub content_clip_radii: [f32; 4],
    /// Smooth content reveal opacity (`0.0..=1.0`) avoiding abrupt pops during emergence/collapse.
    pub content_opacity: f32,
    /// `true` while the morph spring is active (`ControlFlowEffect::Poll`).
    pub is_animating: bool,
}

/// Two-shape SDF liquid menu open/close controller driven by `Runtime::update(now)`.
pub struct Morph;

impl Morph {
    /// Pure geometry evaluation of [`MorphOutput`] at a given spring `progress` (`0.0..=1.0`).
    pub fn evaluate_geometry(
        config: MorphConfig,
        input: MorphInput,
        progress: f32,
        is_animating: bool,
    ) -> MorphOutput {
        let p = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else if input.open {
            1.0
        } else {
            0.0
        };

        let trigger_shape = GlassShape::new(input.trigger_rect, config.trigger_radii);
        let menu_rect = lerp_rect(input.trigger_rect, input.menu_rect, p);
        let menu_radii = lerp_radii(config.trigger_radii, config.menu_radii, p);
        let menu_shape = GlassShape::new(menu_rect, menu_radii);

        // Smooth bell curve peaking at p = 0.5 and vanishing cleanly at rest endpoints (0 and 1).
        let bridge = 4.0 * p * (1.0 - p);
        let peak_soft = if config.peak_soft.is_finite() {
            config.peak_soft.clamp(0.0, 128.0)
        } else {
            0.0
        };
        let peak_melt = if config.peak_melt.is_finite() {
            config.peak_melt.clamp(0.0, 128.0)
        } else {
            0.0
        };
        let soft = peak_soft * bridge;
        let melt = peak_melt * bridge;

        // Softened content cut: inset slightly while Clark `soft` is active so menu
        // items stay inside the liquid contour without hard clipping pops.
        let cut_inset = (soft * 0.2).min(
            (menu_rect.size().width * 0.25)
                .min(menu_rect.size().height * 0.25)
                .max(0.0),
        );
        let content_clip = inset_rect(menu_rect, cut_inset);
        let content_clip_radii = [
            (menu_radii[0] - cut_inset).max(0.0),
            (menu_radii[1] - cut_inset).max(0.0),
            (menu_radii[2] - cut_inset).max(0.0),
            (menu_radii[3] - cut_inset).max(0.0),
        ];

        // Reveal content smoothly once the menu expands past the trigger footprint.
        let content_opacity = if p <= 0.0 {
            0.0
        } else if p >= 1.0 {
            1.0
        } else {
            ((p - 0.15) / 0.55).clamp(0.0, 1.0)
        };

        let mounted = input.open || is_animating || p > 1e-3;

        MorphOutput {
            progress: p,
            mounted,
            trigger_shape,
            menu_shape,
            shapes: [trigger_shape, menu_shape],
            soft,
            melt,
            content_clip,
            content_clip_radii,
            content_opacity,
            is_animating,
        }
    }

    /// Runtime-driven `BuildCx` hook for [`Morph`].
    ///
    /// Supports seamless mid-flight reversal (preserving live spring velocity)
    /// and snaps immediately with `0` `Poll` frames when `cx.theme().reduced_motion` is true.
    pub fn use_motion(cx: &mut BuildCx, config: MorphConfig, input: MorphInput) -> MorphOutput {
        let target = if input.open { 1.0 } else { 0.0 };
        let spring = if input.open {
            TransitionSpec::spring(config.open_spring)
        } else {
            TransitionSpec::spring(config.close_spring)
        };
        let anim = cx.use_animated_f32(target, spring);
        Self::evaluate_geometry(config, input, anim.value(), anim.is_animating())
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect {
        min: Point::new(lerp(a.min.x, b.min.x, t), lerp(a.min.y, b.min.y, t)),
        max: Point::new(lerp(a.max.x, b.max.x, t), lerp(a.max.y, b.max.y, t)),
    }
}

fn lerp_radii(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp(a[0], b[0], t).max(0.0),
        lerp(a[1], b[1], t).max(0.0),
        lerp(a[2], b[2], t).max(0.0),
        lerp(a[3], b[3], t).max(0.0),
    ]
}

fn inset_rect(r: Rect, inset: f32) -> Rect {
    let min_x = r.min.x + inset;
    let min_y = r.min.y + inset;
    let max_x = (r.max.x - inset).max(min_x);
    let max_y = (r.max.y - inset).max(min_y);
    Rect {
        min: Point::new(min_x, min_y),
        max: Point::new(max_x, max_y),
    }
}
