//! Asynchronous local background luminance adaptation (`Auto Tone`) for Liquid Glass.
//!
//! Hysteresis thresholds (`[0.1, 0.3]` for light base scheme; `[0.7, 0.9]` for dark
//! base scheme) and `0.3 s` smooth `darkness` blending adapted from
//! Glass-HQ/liquid-glass (MIT).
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

pub use crate::glass_style::GlassTone;
use crate::scene::primitive::Color;
use std::time::Instant;

/// Maximum shortest side (in logical dp) eligible for local `Auto Tone` luminance metering.
pub const AUTO_TONE_MAX_SHORTEST_SIDE_DP: f32 = 88.0;

/// Duration (in seconds) of the smooth `darkness` transition when `Auto Tone` flips.
pub const AUTO_TONE_TRANSITION_SECS: f32 = 0.3;

/// Hysteresis thresholds `[dark_enter, light_enter]` when the base scheme is light.
pub const LIGHT_SCHEME_HYSTERESIS: (f32, f32) = (0.1, 0.3);

/// Hysteresis thresholds `[dark_enter, light_enter]` when the base scheme is dark.
pub const DARK_SCHEME_HYSTERESIS: (f32, f32) = (0.7, 0.9);

/// Convergence epsilon for `darkness` transition settlement.
const DARKNESS_EPSILON: f32 = 1e-4;

/// Controls whether a glass surface uses a fixed tone or adapts to local backdrop luminance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassAppearanceMode {
    /// Adapt tone asynchronously to local backdrop luminance when eligible
    /// (`shortest side <= 88 dp` and untinted), otherwise follow the base scheme.
    #[default]
    Auto,
    /// Fixed light glass appearance.
    Light,
    /// Fixed dark glass appearance.
    Dark,
}

/// Returns `true` when a glass surface is eligible for asynchronous local luminance metering:
/// `appearance == Auto`, `0 < shortest_side_dp <= 88.0`, and untinted (`tint` is `None` or zero alpha).
pub fn is_auto_tone_eligible(
    appearance: GlassAppearanceMode,
    shortest_side_dp: f32,
    tint: Option<Color>,
) -> bool {
    if appearance != GlassAppearanceMode::Auto {
        return false;
    }
    if !shortest_side_dp.is_finite()
        || shortest_side_dp <= 0.0
        || shortest_side_dp > AUTO_TONE_MAX_SHORTEST_SIDE_DP
    {
        return false;
    }
    tint.is_none_or(|c| !c.is_finite() || c.a <= 0.0)
}

/// Evaluates the next [`GlassTone`] given the current tone, base scheme (`base_dark`),
/// and measured local backdrop luminance (`0.0..=1.0`).
///
/// - When `base_dark == false` (light base scheme): enters `Dark` below `0.1`,
///   returns to `Light` above `0.3`.
/// - When `base_dark == true` (dark base scheme): enters `Light` above `0.9`,
///   returns to `Dark` below `0.7`.
pub fn evaluate_hysteresis(current: GlassTone, base_dark: bool, luma: f32) -> GlassTone {
    if !luma.is_finite() {
        return current;
    }
    let luma = luma.clamp(0.0, 1.0);
    let (low, high) = if base_dark {
        DARK_SCHEME_HYSTERESIS
    } else {
        LIGHT_SCHEME_HYSTERESIS
    };
    match current {
        GlassTone::Light if luma < low => GlassTone::Dark,
        GlassTone::Dark if luma > high => GlassTone::Light,
        _ => current,
    }
}

/// Computes premultiplied-alpha-weighted relative luminance (`0.2126 R + 0.7152 G + 0.0722 B`)
/// over a 4-byte-per-pixel texture readback region (`BGRA8` when `is_bgra == true`, otherwise `RGBA8`).
pub fn compute_premultiplied_luma(
    bytes: &[u8],
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    is_bgra: bool,
) -> Option<f32> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_stride = padded_bytes_per_row as usize;
    let row_bytes = (width as usize).checked_mul(4)?;
    if row_stride < row_bytes {
        return None;
    }
    let mut sum_luma = 0.0f64;
    let mut sum_alpha = 0.0f64;
    for y in 0..height as usize {
        let row_start = y.checked_mul(row_stride)?;
        let row_end = row_start.checked_add(row_bytes)?;
        if row_end > bytes.len() {
            return None;
        }
        let row = &bytes[row_start..row_end];
        for px in row.as_chunks::<4>().0 {
            let (r_u8, g_u8, b_u8, a_u8) = if is_bgra {
                (px[2], px[1], px[0], px[3])
            } else {
                (px[0], px[1], px[2], px[3])
            };
            let r = f64::from(r_u8) / 255.0;
            let g = f64::from(g_u8) / 255.0;
            let b = f64::from(b_u8) / 255.0;
            let a = f64::from(a_u8) / 255.0;
            // Channels are premultiplied by alpha, so 0.2126*R + 0.7152*G + 0.0722*B
            // equals alpha * straight_luma.
            sum_luma += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum_alpha += a;
        }
    }
    if sum_alpha <= 1e-4 {
        Some(0.0)
    } else {
        Some((sum_luma / sum_alpha).clamp(0.0, 1.0) as f32)
    }
}

/// Format-aware premultiplied luminance helper used by [`crate::renderer::BackdropRenderer`].
///
/// When `is_srgb` is `true`, RGB channels are linearized from sRGB before dividing by alpha
/// and converted back to perceptual sRGB luminance, avoiding the mid-alpha overestimate from
/// treating sRGB-encoded premultiplied samples as linear.
pub(crate) fn compute_premultiplied_luma_for_format(
    bytes: &[u8],
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    is_bgra: bool,
    is_srgb: bool,
) -> Option<f32> {
    if !is_srgb {
        return compute_premultiplied_luma(bytes, width, height, padded_bytes_per_row, is_bgra);
    }
    if width == 0 || height == 0 {
        return None;
    }
    let row_stride = padded_bytes_per_row as usize;
    let row_bytes = (width as usize).checked_mul(4)?;
    if row_stride < row_bytes {
        return None;
    }
    let srgb_to_lin = |c: f64| -> f64 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lin_to_srgb = |c: f64| -> f64 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    };
    let mut sum_luma = 0.0f64;
    let mut sum_alpha = 0.0f64;
    for y in 0..height as usize {
        let row_start = y.checked_mul(row_stride)?;
        let row_end = row_start.checked_add(row_bytes)?;
        if row_end > bytes.len() {
            return None;
        }
        let row = &bytes[row_start..row_end];
        for px in row.as_chunks::<4>().0 {
            let (r_u8, g_u8, b_u8, a_u8) = if is_bgra {
                (px[2], px[1], px[0], px[3])
            } else {
                (px[0], px[1], px[2], px[3])
            };
            let a = f64::from(a_u8) / 255.0;
            if a <= 1e-4 {
                continue;
            }
            let r = srgb_to_lin(f64::from(r_u8) / 255.0);
            let g = srgb_to_lin(f64::from(g_u8) / 255.0);
            let b = srgb_to_lin(f64::from(b_u8) / 255.0);
            // sRGB render targets store encode_srgb(straight_linear * alpha), so after
            // srgb_to_lin the channels are already linear premultiplied by alpha.
            sum_luma += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum_alpha += a;
        }
    }
    if sum_alpha <= 1e-4 {
        Some(0.0)
    } else {
        Some(lin_to_srgb(sum_luma / sum_alpha).clamp(0.0, 1.0) as f32)
    }
}

/// Per-surface hysteresis and `0.3 s` `darkness` transition state machine.
#[derive(Clone, Debug)]
pub struct AutoToneState {
    base_dark: bool,
    tone: GlassTone,
    darkness: f32,
    last_luma: Option<f32>,
    last_tick: Option<Instant>,
}

impl AutoToneState {
    /// Creates a settled `AutoToneState` initialized to the given base scheme.
    pub fn new(base_dark: bool) -> Self {
        let tone = GlassTone::from_dark(base_dark);
        Self {
            base_dark,
            tone,
            darkness: tone.darkness(),
            last_luma: None,
            last_tick: None,
        }
    }

    /// Current resolved discrete tone exposed to descendants.
    pub const fn tone(&self) -> GlassTone {
        self.tone
    }

    /// Current interpolated darkness factor (`0.0` = Light, `1.0` = Dark).
    pub const fn darkness(&self) -> f32 {
        self.darkness
    }

    /// Target darkness corresponding to [`Self::tone`].
    pub const fn target_darkness(&self) -> f32 {
        self.tone.darkness()
    }

    /// Returns `true` while `darkness` has not yet converged to `target_darkness()`.
    pub fn is_transitioning(&self) -> bool {
        (self.darkness - self.target_darkness()).abs() > DARKNESS_EPSILON
    }

    /// Updates the base scheme (e.g. when the application switches Dark/Light mode).
    /// Returns `true` if the resolved [`GlassTone`] flipped.
    pub fn set_base_dark(&mut self, base_dark: bool, reduced_motion: bool) -> bool {
        if self.base_dark == base_dark {
            return false;
        }
        self.base_dark = base_dark;
        let next_tone = match self.last_luma {
            Some(luma) => evaluate_hysteresis(GlassTone::from_dark(base_dark), base_dark, luma),
            None => GlassTone::from_dark(base_dark),
        };
        self.set_tone(next_tone, reduced_motion)
    }

    /// Feeds a newly read backdrop luminance (`0.0..=1.0`) into the hysteresis filter.
    /// Returns `true` if [`Self::tone`] flipped.
    pub fn apply_luma(&mut self, luma: f32, reduced_motion: bool) -> bool {
        if !luma.is_finite() {
            return false;
        }
        let luma = luma.clamp(0.0, 1.0);
        self.last_luma = Some(luma);
        let next_tone = evaluate_hysteresis(self.tone, self.base_dark, luma);
        self.set_tone(next_tone, reduced_motion)
    }

    /// Forces the resolved tone to a specific value (used when a surface becomes ineligible
    /// or switches to a fixed appearance mode). Returns `true` if `tone` changed.
    pub fn force_tone(&mut self, tone: GlassTone, reduced_motion: bool) -> bool {
        self.set_tone(tone, reduced_motion)
    }

    fn set_tone(&mut self, next_tone: GlassTone, reduced_motion: bool) -> bool {
        if next_tone == self.tone {
            if reduced_motion && self.is_transitioning() {
                self.darkness = self.target_darkness();
                self.last_tick = None;
            }
            return false;
        }
        self.tone = next_tone;
        if reduced_motion {
            self.darkness = self.target_darkness();
            self.last_tick = None;
        }
        true
    }

    /// Advances `darkness` toward `target_darkness()` at `dt / 0.3` (or snaps immediately
    /// under `reduced_motion`). Returns `true` when `darkness` changed.
    pub fn tick(&mut self, now: Instant, reduced_motion: bool) -> bool {
        let target = self.target_darkness();
        let diff = target - self.darkness;
        if diff.abs() <= DARKNESS_EPSILON {
            let changed = self.darkness != target;
            self.darkness = target;
            self.last_tick = None;
            return changed;
        }
        if reduced_motion {
            self.darkness = target;
            self.last_tick = None;
            return true;
        }
        let dt = match self.last_tick {
            Some(prev) => now.saturating_duration_since(prev).as_secs_f32(),
            None => 0.0,
        };
        self.last_tick = Some(now);
        if dt <= 0.0 {
            return false;
        }
        let step = dt / AUTO_TONE_TRANSITION_SECS;
        if diff.abs() <= step {
            self.darkness = target;
            self.last_tick = None;
        } else {
            self.darkness = (self.darkness + diff.signum() * step).clamp(0.0, 1.0);
        }
        if (self.darkness - target).abs() <= DARKNESS_EPSILON {
            self.darkness = target;
            self.last_tick = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn eligibility_requires_auto_small_and_untinted() {
        assert!(is_auto_tone_eligible(GlassAppearanceMode::Auto, 44.0, None));
        assert!(is_auto_tone_eligible(GlassAppearanceMode::Auto, 88.0, None));
        assert!(is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            88.0,
            Some(Color::TRANSPARENT)
        ));

        // > 88 dp is ineligible
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            88.01,
            None
        ));
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            160.0,
            None
        ));

        // Non-positive or non-finite side is ineligible
        assert!(!is_auto_tone_eligible(GlassAppearanceMode::Auto, 0.0, None));
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            -10.0,
            None
        ));
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            f32::NAN,
            None
        ));

        // Fixed Light/Dark modes are ineligible
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Light,
            44.0,
            None
        ));
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Dark,
            44.0,
            None
        ));

        // Tinted surfaces are ineligible
        assert!(!is_auto_tone_eligible(
            GlassAppearanceMode::Auto,
            44.0,
            Some(Color::from_srgb(0.2, 0.5, 0.9, 0.35))
        ));
    }

    #[test]
    fn hysteresis_light_scheme_thresholds_resist_boundary_jitter() {
        let mut state = AutoToneState::new(false);
        assert_eq!(state.tone(), GlassTone::Light);

        // Jitter inside [0.1, 0.3] stays Light.
        for luma in [0.5, 0.3, 0.2, 0.15, 0.1] {
            assert!(!state.apply_luma(luma, false));
            assert_eq!(state.tone(), GlassTone::Light);
        }

        // Dropping strictly below 0.1 flips to Dark.
        assert!(state.apply_luma(0.09, false));
        assert_eq!(state.tone(), GlassTone::Dark);

        // Jitter back up through [0.1, 0.3] stays Dark (no chatter).
        for luma in [0.05, 0.1, 0.15, 0.25, 0.3] {
            assert!(!state.apply_luma(luma, false));
            assert_eq!(state.tone(), GlassTone::Dark);
        }

        // Rising strictly above 0.3 flips back to Light.
        assert!(state.apply_luma(0.31, false));
        assert_eq!(state.tone(), GlassTone::Light);
    }

    #[test]
    fn hysteresis_dark_scheme_thresholds_resist_boundary_jitter() {
        let mut state = AutoToneState::new(true);
        assert_eq!(state.tone(), GlassTone::Dark);

        // Jitter inside [0.7, 0.9] stays Dark.
        for luma in [0.2, 0.7, 0.8, 0.85, 0.9] {
            assert!(!state.apply_luma(luma, false));
            assert_eq!(state.tone(), GlassTone::Dark);
        }

        // Rising strictly above 0.9 flips to Light.
        assert!(state.apply_luma(0.91, false));
        assert_eq!(state.tone(), GlassTone::Light);

        // Jitter back down through [0.7, 0.9] stays Light.
        for luma in [0.95, 0.9, 0.85, 0.75, 0.7] {
            assert!(!state.apply_luma(luma, false));
            assert_eq!(state.tone(), GlassTone::Light);
        }

        // Dropping strictly below 0.7 flips back to Dark.
        assert!(state.apply_luma(0.69, false));
        assert_eq!(state.tone(), GlassTone::Dark);
    }

    #[test]
    fn darkness_converges_over_0_3_seconds_and_stops_transitioning() {
        let mut state = AutoToneState::new(true);
        assert!(!state.is_transitioning());
        assert_eq!(state.darkness(), 1.0);

        assert!(state.apply_luma(0.95, false));
        assert_eq!(state.tone(), GlassTone::Light);
        assert!(state.is_transitioning());
        assert_eq!(state.darkness(), 1.0);

        let t0 = Instant::now();
        // First tick anchors the clock without jumping.
        assert!(!state.tick(t0, false));
        assert!(state.is_transitioning());

        // At 0.15 s (halfway), darkness should be ~0.5.
        assert!(state.tick(t0 + Duration::from_millis(150), false));
        assert!((state.darkness() - 0.5).abs() < 1e-3);
        assert!(state.is_transitioning());

        // At 0.30 s, darkness settles at 0.0 and stops transitioning.
        assert!(state.tick(t0 + Duration::from_millis(300), false));
        assert_eq!(state.darkness(), 0.0);
        assert!(!state.is_transitioning());

        // Subsequent ticks are no-ops.
        assert!(!state.tick(t0 + Duration::from_millis(450), false));
        assert!(!state.is_transitioning());
    }

    #[test]
    fn reduced_motion_snaps_immediately_without_transition() {
        let mut state = AutoToneState::new(true);
        assert!(state.apply_luma(0.95, true));
        assert_eq!(state.tone(), GlassTone::Light);
        assert_eq!(state.darkness(), 0.0);
        assert!(!state.is_transitioning());

        assert!(state.apply_luma(0.1, true));
        assert_eq!(state.tone(), GlassTone::Dark);
        assert_eq!(state.darkness(), 1.0);
        assert!(!state.is_transitioning());
    }

    #[test]
    fn premultiplied_luma_weights_by_alpha_and_handles_bgra_and_rgba() {
        // 1x1 opaque pure green in BGRA: [B=0, G=255, R=0, A=255] -> 0.7152
        let bgra_green = [0u8, 255, 0, 255];
        let luma = compute_premultiplied_luma(&bgra_green, 1, 1, 4, true).unwrap();
        assert!((luma - 0.7152).abs() < 1e-3);

        // 1x1 opaque pure red in RGBA: [R=255, G=0, B=0, A=255] -> 0.2126
        let rgba_red = [255u8, 0, 0, 255];
        let luma = compute_premultiplied_luma(&rgba_red, 1, 1, 4, false).unwrap();
        assert!((luma - 0.2126).abs() < 1e-3);

        // 2x1: one transparent pixel + one 50% premultiplied white pixel -> luma == 1.0
        let half_white = [0u8, 0, 0, 0, 128, 128, 128, 128];
        let luma = compute_premultiplied_luma(&half_white, 2, 1, 8, true).unwrap();
        assert!((luma - 1.0).abs() < 1e-2);
    }

    #[test]
    fn premultiplied_luma_for_srgb_linearizes_without_double_alpha_multiply() {
        // On an sRGB target, 50% alpha over white stores encode_srgb(0.5) ≈ 188 in RGB, 128 in A.
        let px = [188u8, 188, 188, 128];
        let luma = compute_premultiplied_luma_for_format(&px, 1, 1, 4, true, true).unwrap();
        assert!(
            (luma - 1.0).abs() < 0.03,
            "sRGB premul 50% white should unpremultiply near 1.0, got {luma}"
        );
        // Same bytes treated as linear unorm exceed alpha and clamp to 1.0.
        let mid_gray = [128u8, 128, 128, 255];
        let luma_srgb =
            compute_premultiplied_luma_for_format(&mid_gray, 1, 1, 4, true, true).unwrap();
        assert!((luma_srgb - 0.5).abs() < 0.02, "got {luma_srgb}");
    }
}
