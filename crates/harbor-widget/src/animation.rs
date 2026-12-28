//! Platform-neutral non-linear easing curves, spring physics, and
//! runtime-driven declarative transition state.

pub mod morph;
pub use morph::{Morph, MorphConfig, MorphInput, MorphOutput, MorphShape};

use crate::fiber::FiberId;
use crate::signal::{Hook, RuntimeId, mark_dirty_for};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Normalized easing curve mapping progress `t` in `[0.0, 1.0]` to an
/// interpolated output value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// Constant velocity from `0.0` to `1.0`.
    Linear,
    /// Cubic deceleration toward `1.0`.
    EaseOut,
    /// Cubic acceleration followed by deceleration.
    EaseInOut,
    /// Parameterized CSS-style cubic bezier curve with control points
    /// `(x1, y1)` and `(x2, y2)`.
    CubicBezier { x1: f32, y1: f32, x2: f32, y2: f32 },
}

impl Curve {
    /// Snappy ease-out curve suited for transient overlays and flyouts.
    pub const SNAPPY_EASE_OUT: Self = Self::CubicBezier {
        x1: 0.22,
        y1: 1.0,
        x2: 0.36,
        y2: 1.0,
    };

    /// Creates a cubic bezier curve, clamping `x1` and `x2` into `[0.0, 1.0]`
    /// so the curve remains a monotonic function of time.
    pub const fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self::CubicBezier {
            x1: clamp_unit(x1),
            y1,
            x2: clamp_unit(x2),
            y2,
        }
    }

    /// Evaluates the curve at normalized progress `t`.
    ///
    /// Values `<= 0.0` return `0.0`; values `>= 1.0` return `1.0`.
    pub fn sample(self, t: f32) -> f32 {
        if !t.is_finite() || t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Self::Linear => t,
            Self::EaseOut => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv
            }
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let k = -2.0 * t + 2.0;
                    1.0 - (k * k * k) * 0.5
                }
            }
            Self::CubicBezier { x1, y1, x2, y2 } => sample_cubic_bezier(
                f64::from(clamp_unit(x1)),
                f64::from(y1),
                f64::from(clamp_unit(x2)),
                f64::from(y2),
                f64::from(t),
            ) as f32,
        }
    }
}

const fn clamp_unit(v: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

fn bezier_coord(p1: f64, p2: f64, u: f64) -> f64 {
    let inv = 1.0 - u;
    3.0 * inv * inv * u * p1 + 3.0 * inv * u * u * p2 + u * u * u
}

fn bezier_deriv(p1: f64, p2: f64, u: f64) -> f64 {
    let inv = 1.0 - u;
    3.0 * inv * inv * p1 + 6.0 * inv * u * (p2 - p1) + 3.0 * u * u * (1.0 - p2)
}

fn sample_cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    // Solve B_x(u) = x using Newton-Raphson with a guaranteed monotonic
    // bisection fallback.
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut u = x;
    for _ in 0..8 {
        let err = bezier_coord(x1, x2, u) - x;
        if err.abs() < 1e-7 {
            return bezier_coord(y1, y2, u);
        }
        if err < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
        let deriv = bezier_deriv(x1, x2, u);
        if deriv.abs() < 1e-7 {
            break;
        }
        let next = u - err / deriv;
        if next <= lo || next >= hi {
            u = 0.5 * (lo + hi);
        } else {
            u = next;
        }
    }
    for _ in 0..24 {
        u = 0.5 * (lo + hi);
        let err = bezier_coord(x1, x2, u) - x;
        if err.abs() < 1e-7 {
            break;
        }
        if err < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
    }
    bezier_coord(y1, y2, u)
}

/// Damped harmonic oscillator parameters for spring transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringSpec {
    /// Spring stiffness constant (`k > 0`).
    pub stiffness: f32,
    /// Viscous damping coefficient (`c >= 0`).
    pub damping: f32,
    /// Moving mass (`m > 0`).
    pub mass: f32,
    /// Displacement threshold below which the spring may settle.
    pub rest_delta: f32,
    /// Velocity threshold below which the spring may settle.
    pub rest_velocity: f32,
}

impl SpringSpec {
    /// Creates a unit-mass spring with default settlement thresholds.
    pub const fn new(stiffness: f32, damping: f32) -> Self {
        Self {
            stiffness,
            damping,
            mass: 1.0,
            rest_delta: 0.001,
            rest_velocity: 0.001,
        }
    }

    /// Creates a unit-mass spring from iOS `(response, damping_ratio)` timing.
    ///
    /// Uses the exact closed-form conversion:
    /// - `stiffness = (2π / response)²`
    /// - `damping = 4π * damping_ratio / response`
    ///
    /// Non-finite or non-positive `response` falls back to `0.3` (floored at `1e-3`).
    /// Non-finite `damping_ratio` falls back to `1.0`, and negative values are clamped to `0.0`.
    pub fn from_response_damping(response: f32, damping_ratio: f32) -> Self {
        let r = if response.is_finite() && response > 0.0 {
            response.max(1e-3)
        } else {
            0.3
        };
        let zeta = if damping_ratio.is_finite() {
            damping_ratio.max(0.0)
        } else {
            1.0
        };
        let omega0 = std::f32::consts::TAU / r;
        let stiffness = omega0 * omega0;
        let damping = 2.0 * zeta * omega0;
        Self::new(stiffness, damping)
    }

    /// Overrides the moving mass (clamped to `>= 1e-4` when finite, defaulting to `1.0`).
    pub fn with_mass(mut self, mass: f32) -> Self {
        self.mass = if mass.is_finite() && mass > 0.0 {
            mass.max(1e-4)
        } else {
            1.0
        };
        self
    }

    /// Overrides the displacement and velocity settlement thresholds.
    pub fn with_rest_thresholds(mut self, rest_delta: f32, rest_velocity: f32) -> Self {
        if rest_delta.is_finite() && rest_delta >= 0.0 {
            self.rest_delta = rest_delta;
        }
        if rest_velocity.is_finite() && rest_velocity >= 0.0 {
            self.rest_velocity = rest_velocity;
        }
        self
    }

    /// Creates a unit-mass critically damped spring (fastest approach with no
    /// overshoot).
    pub fn critically_damped(stiffness: f32) -> Self {
        let k = stiffness.max(1e-3);
        Self::new(k, 2.0 * k.sqrt())
    }

    /// A crisp, no-overshoot default spring suited for UI overlays.
    pub fn snappy() -> Self {
        Self::critically_damped(320.0)
    }

    /// Evaluates the closed-form damped harmonic oscillator starting at
    /// displacement `x0` and velocity `v0` after `dt_secs` seconds.
    ///
    /// Returns `(displacement, velocity)`.
    pub fn evaluate(self, x0: f32, v0: f32, dt_secs: f32) -> (f32, f32) {
        let dt = f64::from(dt_secs.max(0.0));
        if dt == 0.0 {
            return (x0, v0);
        }
        let m = f64::from(self.mass.max(1e-4));
        let k = f64::from(self.stiffness.max(1e-4));
        let c = f64::from(self.damping.max(0.0));
        let x0 = f64::from(x0);
        let v0 = f64::from(v0);

        let omega0 = (k / m).sqrt();
        let zeta = c / (2.0 * (k * m).sqrt());

        let (x, v) = if zeta < 1.0 - 1e-6 {
            // Underdamped
            let omega_d = omega0 * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega0 * dt).exp();
            let sin = (omega_d * dt).sin();
            let cos = (omega_d * dt).cos();
            let b = (v0 + zeta * omega0 * x0) / omega_d;
            let x = decay * (x0 * cos + b * sin);
            let v = decay
                * ((-zeta * omega0 * x0 + b * omega_d) * cos
                    + (-zeta * omega0 * b - x0 * omega_d) * sin);
            (x, v)
        } else if (zeta - 1.0).abs() <= 1e-6 {
            // Critically damped
            let decay = (-omega0 * dt).exp();
            let b = v0 + omega0 * x0;
            let x = decay * (x0 + b * dt);
            let v = decay * (b - omega0 * (x0 + b * dt));
            (x, v)
        } else {
            // Overdamped
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega0 * (zeta - root);
            let r2 = -omega0 * (zeta + root);
            let a = (v0 - r2 * x0) / (r1 - r2);
            let b = x0 - a;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            let x = a * e1 + b * e2;
            let v = a * r1 * e1 + b * r2 * e2;
            (x, v)
        };

        (x as f32, v as f32)
    }
}

/// Hyperbolic rubber-band compression mapping an unbounded `offset` into
/// `(-range, range)` with unit slope at `0`.
///
/// Formula: `offset / (1 + |offset| / range)` (equivalently
/// `sign(offset) * (|offset| * range) / (|offset| + range)`).
/// Returns `0.0` when `offset` or `range` is non-finite or `range <= 0.0`.
pub fn soft(offset: f32, range: f32) -> f32 {
    if !offset.is_finite() || !range.is_finite() || range <= 0.0 {
        return 0.0;
    }
    let abs = offset.abs();
    if abs == 0.0 {
        return 0.0;
    }
    offset.signum() * ((abs * range) / (abs + range))
}

/// Rubber-band clamps `value` to `[min, max]`, applying [`soft`] asymptotic
/// resistance with characteristic distance `range` outside the bounds.
///
/// Inside `[min, max]` this is the exact identity; at `min` and `max` it is
/// `C¹`-continuous (slope `1.0`) and strictly monotonic everywhere.
pub fn band(value: f32, min: f32, max: f32, range: f32) -> f32 {
    if !value.is_finite() || !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    if value < lo {
        lo - soft(lo - value, range)
    } else if value > hi {
        hi + soft(value - hi, range)
    } else {
        value
    }
}

/// Configuration describing how an animated value transitions to a new target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransitionSpec {
    /// Fixed-duration transition shaped by an easing [`Curve`].
    Tween { duration: Duration, curve: Curve },
    /// Physics-driven damped harmonic oscillator transition.
    Spring(SpringSpec),
}

impl TransitionSpec {
    pub const fn tween(duration: Duration, curve: Curve) -> Self {
        Self::Tween { duration, curve }
    }

    pub const fn spring(spec: SpringSpec) -> Self {
        Self::Spring(spec)
    }

    /// Default snappy ease-out transition (`200ms`, [`Curve::SNAPPY_EASE_OUT`]).
    pub const fn snappy() -> Self {
        Self::Tween {
            duration: Duration::from_millis(200),
            curve: Curve::SNAPPY_EASE_OUT,
        }
    }
}

/// Snapshot of a runtime-driven animated `f32` value returned during build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedValue {
    value: f32,
    velocity: f32,
    target: f32,
    animating: bool,
}

impl AnimatedValue {
    pub const fn value(self) -> f32 {
        self.value
    }

    pub const fn velocity(self) -> f32 {
        self.velocity
    }

    pub const fn target(self) -> f32 {
        self.target
    }

    pub const fn is_animating(self) -> bool {
        self.animating
    }

    pub const fn is_settled(self) -> bool {
        !self.animating
    }
}

/// Snapshot of an enter/exit presence transition returned during build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presence {
    mounted: bool,
    progress: f32,
    target_present: bool,
    animating: bool,
}

impl Presence {
    /// Whether the transitioning subtree should stay mounted this frame.
    pub const fn is_mounted(self) -> bool {
        self.mounted
    }

    /// Clamped transition progress in `[0.0, 1.0]`.
    pub const fn progress(self) -> f32 {
        self.progress
    }

    pub const fn is_animating(self) -> bool {
        self.animating
    }

    pub const fn is_entering(self) -> bool {
        self.animating && self.target_present
    }

    pub const fn is_exiting(self) -> bool {
        self.animating && !self.target_present
    }
}

pub(crate) fn presence_from_animated(present: bool, animated: AnimatedValue) -> Presence {
    let progress = animated.value().clamp(0.0, 1.0);
    let mounted = present || animated.is_animating() || progress > 0.0;
    Presence {
        mounted,
        progress,
        target_present: present,
        animating: animated.is_animating(),
    }
}

// ── Internal Runtime Tracking ───────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
enum TrackPhase {
    Settled,
    PendingStart {
        from: f32,
        to: f32,
        velocity: f32,
    },
    Running {
        start: Instant,
        from: f32,
        to: f32,
        velocity: f32,
    },
}

pub(crate) struct AnimationTrack {
    value: f32,
    velocity: f32,
    target: f32,
    spec: TransitionSpec,
    phase: TrackPhase,
    fiber_id: Option<FiberId>,
    unmounted: bool,
}

impl AnimationTrack {
    pub(crate) fn new(initial: f32, spec: TransitionSpec, fiber_id: Option<FiberId>) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            spec,
            phase: TrackPhase::Settled,
            fiber_id,
            unmounted: false,
        }
    }

    pub(crate) fn set_target(
        &mut self,
        target: f32,
        spec: TransitionSpec,
        snap: bool,
        fiber_id: Option<FiberId>,
    ) {
        self.fiber_id = fiber_id;
        self.unmounted = false;
        self.spec = spec;

        if snap {
            self.value = target;
            self.velocity = 0.0;
            self.target = target;
            self.phase = TrackPhase::Settled;
            return;
        }

        if (self.target - target).abs() > f32::EPSILON {
            self.target = target;
            if ((self.value - target).abs() <= f32::EPSILON && self.velocity.abs() <= 1e-4)
                || matches!(
                    self.spec,
                    TransitionSpec::Tween { duration, .. } if duration.is_zero()
                )
            {
                self.value = target;
                self.velocity = 0.0;
                self.phase = TrackPhase::Settled;
            } else {
                self.phase = TrackPhase::PendingStart {
                    from: self.value,
                    to: target,
                    velocity: self.velocity,
                };
            }
        }
    }

    pub(crate) fn inject_impulse(&mut self, delta_velocity: f32, snap: bool) {
        if snap {
            self.value = self.target;
            self.velocity = 0.0;
            self.phase = TrackPhase::Settled;
            return;
        }
        if !delta_velocity.is_finite() || delta_velocity.abs() <= 1e-6 {
            return;
        }
        self.velocity += delta_velocity;
        if let TransitionSpec::Spring(spec) = self.spec
            && (self.value - self.target).abs() <= spec.rest_delta
            && self.velocity.abs() <= spec.rest_velocity
        {
            return;
        }
        self.phase = TrackPhase::PendingStart {
            from: self.value,
            to: self.target,
            velocity: self.velocity,
        };
    }

    pub(crate) fn snapshot(&self) -> AnimatedValue {
        AnimatedValue {
            value: self.value,
            velocity: self.velocity,
            target: self.target,
            animating: !matches!(self.phase, TrackPhase::Settled),
        }
    }

    fn anchor_if_pending(&mut self, now: Instant) -> bool {
        if self.unmounted {
            self.phase = TrackPhase::Settled;
            return false;
        }
        if let TrackPhase::PendingStart { from, to, velocity } = self.phase {
            if matches!(
                self.spec,
                TransitionSpec::Tween { duration, .. } if duration.is_zero()
            ) {
                self.value = to;
                self.velocity = 0.0;
                self.phase = TrackPhase::Settled;
                return false;
            }
            self.phase = TrackPhase::Running {
                start: now,
                from,
                to,
                velocity,
            };
        }
        matches!(self.phase, TrackPhase::Running { .. })
    }

    fn advance(&mut self, now: Instant) -> (bool, Option<FiberId>) {
        if self.unmounted {
            self.phase = TrackPhase::Settled;
            return (false, None);
        }
        let TrackPhase::Running {
            start,
            from,
            to,
            velocity,
        } = self.phase
        else {
            return (false, None);
        };

        let elapsed = now.saturating_duration_since(start);
        let prev = self.value;
        let mut settled = false;

        match self.spec {
            TransitionSpec::Tween { duration, curve } => {
                if duration.is_zero() || elapsed >= duration {
                    self.value = to;
                    self.velocity = 0.0;
                    settled = true;
                } else {
                    let dur_secs = duration.as_secs_f32();
                    let t = (elapsed.as_secs_f32() / dur_secs).clamp(0.0, 1.0);
                    let delta = to - from;
                    self.value = from + delta * curve.sample(t);
                    let eps = 1e-3_f32;
                    let t0 = (t - eps).max(0.0);
                    let t1 = (t + eps).min(1.0);
                    let span = t1 - t0;
                    self.velocity = if span > 0.0 {
                        delta * (curve.sample(t1) - curve.sample(t0)) / (span * dur_secs)
                    } else {
                        0.0
                    };
                }
            }
            TransitionSpec::Spring(spec) => {
                let x0 = from - to;
                let (x, v) = spec.evaluate(x0, velocity, elapsed.as_secs_f32());
                if x.abs() <= spec.rest_delta && v.abs() <= spec.rest_velocity {
                    self.value = to;
                    self.velocity = 0.0;
                    settled = true;
                } else {
                    self.value = to + x;
                    self.velocity = v;
                }
            }
        }

        if settled {
            self.phase = TrackPhase::Settled;
        }
        let changed = settled || (self.value - prev).abs() > f32::EPSILON;
        (changed, self.fiber_id)
    }
}

/// Fiber hook holding a runtime-driven [`AnimationTrack`].
#[derive(Clone)]
pub(crate) struct AnimationHandle {
    pub(crate) track: Rc<RefCell<AnimationTrack>>,
}

impl AnimationHandle {
    pub(crate) fn new(initial: f32, spec: TransitionSpec, fiber_id: Option<FiberId>) -> Self {
        Self {
            track: Rc::new(RefCell::new(AnimationTrack::new(initial, spec, fiber_id))),
        }
    }
}

impl Hook for AnimationHandle {
    fn unsubscribe_all(&self, _id: FiberId) {
        let mut track = self.track.borrow_mut();
        track.unmounted = true;
        track.phase = TrackPhase::Settled;
        track.fiber_id = None;
    }

    fn as_any_ref(&self) -> &dyn std::any::Any {
        self
    }
}

/// Runtime-owned collection of mounted animation tracks, indexed by owning fiber.
#[derive(Default)]
pub(crate) struct AnimationRegistry {
    by_fiber: hashbrown::HashMap<FiberId, Vec<Rc<RefCell<AnimationTrack>>>>,
    had_active: bool,
}

impl AnimationRegistry {
    pub(crate) fn replace_fiber(&mut self, id: FiberId, tracks: Vec<Rc<RefCell<AnimationTrack>>>) {
        if tracks.is_empty() {
            self.by_fiber.remove(&id);
        } else {
            self.by_fiber.insert(id, tracks);
        }
    }

    pub(crate) fn remove_fiber(&mut self, id: FiberId) {
        self.by_fiber.remove(&id);
    }

    pub(crate) fn clear(&mut self) {
        self.by_fiber.clear();
        self.had_active = false;
    }

    /// Advances all running tracks to `now` and marks affected fibers dirty.
    pub(crate) fn advance(&mut self, runtime_id: RuntimeId, now: Instant) -> bool {
        let mut any_changed = false;
        for track in self.by_fiber.values().flatten() {
            let (changed, fiber_id) = track.borrow_mut().advance(now);
            if changed {
                any_changed = true;
                if let Some(fid) = fiber_id {
                    mark_dirty_for(runtime_id, fid);
                }
            }
        }
        any_changed
    }

    /// Anchors newly started tracks to `now` and reports whether any track is
    /// still active.
    pub(crate) fn anchor_and_check_active(&mut self, now: Instant) -> bool {
        let mut any_active = false;
        for track in self.by_fiber.values().flatten() {
            any_active |= track.borrow_mut().anchor_if_pending(now);
        }
        any_active
    }

    /// Updates active history and returns `true` on the frame transitioning
    /// from active to settled so the host scheduler clears `Poll`.
    pub(crate) fn update_control_flow_state(&mut self, active: bool) -> bool {
        let settled_edge = self.had_active && !active;
        self.had_active = active;
        settled_edge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_respect_endpoints_and_nonlinear_curvature() {
        for curve in [
            Curve::Linear,
            Curve::EaseOut,
            Curve::EaseInOut,
            Curve::SNAPPY_EASE_OUT,
            Curve::cubic_bezier(0.4, 0.0, 0.2, 1.0),
        ] {
            assert_eq!(curve.sample(-0.5), 0.0);
            assert_eq!(curve.sample(0.0), 0.0);
            assert_eq!(curve.sample(1.0), 1.0);
            assert_eq!(curve.sample(1.5), 1.0);
        }

        assert!((Curve::Linear.sample(0.5) - 0.5).abs() < 1e-6);
        assert!(Curve::EaseOut.sample(0.5) > 0.8);
        assert!(Curve::SNAPPY_EASE_OUT.sample(0.25) > 0.5);
        assert!(Curve::EaseInOut.sample(0.25) < 0.25);
        assert!(Curve::EaseInOut.sample(0.75) > 0.75);
    }

    #[test]
    fn cubic_bezier_clamps_x_control_points_and_matches_linear() {
        let linear = Curve::cubic_bezier(0.0, 0.0, 1.0, 1.0);
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            assert!((linear.sample(t) - t).abs() < 1e-4);
        }
        let clamped = Curve::cubic_bezier(-2.0, 0.5, 3.0, 0.5);
        assert_eq!(
            clamped,
            Curve::CubicBezier {
                x1: 0.0,
                y1: 0.5,
                x2: 1.0,
                y2: 0.5,
            }
        );
    }

    #[test]
    fn springs_converge_across_all_damping_regimes() {
        let regimes = [
            SpringSpec::new(200.0, 10.0),         // underdamped
            SpringSpec::critically_damped(320.0), // critically damped
            SpringSpec::new(150.0, 60.0),         // overdamped
        ];
        for spec in regimes {
            let (x0, v0) = spec.evaluate(-1.0, 0.0, 0.0);
            assert_eq!((x0, v0), (-1.0, 0.0));
            let (x_mid, _) = spec.evaluate(-1.0, 0.0, 0.1);
            assert!(x_mid > -1.0);
            let (x_end, v_end) = spec.evaluate(-1.0, 0.0, 3.0);
            assert!(x_end.abs() < 1e-2, "expected convergence, got x={x_end}");
            assert!(v_end.abs() < 1e-2, "expected convergence, got v={v_end}");
        }
        // Critically damped spring must not overshoot past 0.
        let critical = SpringSpec::snappy();
        for step in 1..=60 {
            let (x, _) = critical.evaluate(-1.0, 0.0, step as f32 / 60.0);
            assert!(x <= 1e-4, "unexpected overshoot x={x} at step={step}");
        }
    }

    #[test]
    fn spring_from_response_damping_matches_ios_closed_form() {
        let response = 0.35_f32;
        let damping_ratio = 0.82_f32;
        let spec = SpringSpec::from_response_damping(response, damping_ratio);
        let expected_stiffness = (std::f32::consts::TAU / response).powi(2);
        let expected_damping = 4.0 * std::f32::consts::PI * damping_ratio / response;
        assert!((spec.stiffness - expected_stiffness).abs() < 1e-3);
        assert!((spec.damping - expected_damping).abs() < 1e-3);
        assert_eq!(spec.mass, 1.0);

        // Critical damping ratio == 1.0 should not overshoot.
        let critical = SpringSpec::from_response_damping(0.3, 1.0);
        for step in 1..=60 {
            let (x, _) = critical.evaluate(-1.0, 0.0, step as f32 / 60.0);
            assert!(x <= 1e-4, "critical iOS spring overshot: x={x}");
        }

        // Underdamped ratio < 1.0 should overshoot slightly before settling.
        let bouncy = SpringSpec::from_response_damping(0.3, 0.5);
        let mut saw_overshoot = false;
        for step in 1..=90 {
            let (x, _) = bouncy.evaluate(-1.0, 0.0, step as f32 / 60.0);
            if x > 0.01 {
                saw_overshoot = true;
                break;
            }
        }
        assert!(saw_overshoot, "underdamped iOS spring should overshoot");

        // Non-finite / non-positive inputs sanitize safely.
        let fallback = SpringSpec::from_response_damping(f32::NAN, f32::NAN);
        assert!(fallback.stiffness.is_finite() && fallback.stiffness > 0.0);
        assert!(fallback.damping.is_finite() && fallback.damping >= 0.0);
    }

    #[test]
    fn rubber_band_soft_and_band_monotonicity_and_bounds() {
        let range = 64.0_f32;
        assert_eq!(soft(0.0, range), 0.0);
        assert_eq!(soft(f32::NAN, range), 0.0);
        assert_eq!(soft(10.0, 0.0), 0.0);

        // Odd symmetry, strict monotonicity, and asymptotic bound (-range, range).
        let samples = [
            -1000.0_f32,
            -200.0,
            -64.0,
            -10.0,
            -0.5,
            0.0,
            0.5,
            10.0,
            64.0,
            200.0,
            1000.0,
        ];
        let mut prev = f32::NEG_INFINITY;
        for &x in &samples {
            let y = soft(x, range);
            assert!(y > -range && y < range, "soft({x})={y} exceeded range");
            assert!(y > prev, "soft not strictly monotonic at x={x}");
            assert!((soft(-x, range) + y).abs() < 1e-5, "soft not odd at x={x}");
            prev = y;
        }
        // Unit slope at origin: soft(eps, range) / eps ~ 1.0.
        let eps = 1e-3_f32;
        assert!(((soft(eps, range) / eps) - 1.0).abs() < 1e-3);

        // band: exact identity inside [min, max], strictly monotonic and bounded outside.
        let (min, max) = (10.0_f32, 90.0_f32);
        assert_eq!(band(10.0, min, max, range), 10.0);
        assert_eq!(band(50.0, min, max, range), 50.0);
        assert_eq!(band(90.0, min, max, range), 90.0);

        let mut prev_b = f32::NEG_INFINITY;
        for i in -200..=300 {
            let v = i as f32 * 2.0;
            let b = band(v, min, max, range);
            assert!(b > prev_b, "band not strictly monotonic at v={v}");
            assert!(b > min - range && b < max + range);
            prev_b = b;
        }
    }

    #[test]
    fn impulse_velocity_preservation_and_exact_wait_settlement() {
        use crate::effects::ControlFlowEffect;
        use crate::layout::Size;
        use crate::renderer::Viewport;
        use crate::runtime::Runtime;
        use crate::signal::Signal;
        use crate::view::{BuildCx, Component};
        use crate::widgets::SizedBox;
        use std::cell::Cell;
        use std::rc::Rc;

        let target_sig = Signal::new(0.0_f32);
        let impulse_sig = Signal::new(0.0_f32);
        let last_val = Rc::new(Cell::new(0.0_f32));
        let last_vel = Rc::new(Cell::new(0.0_f32));

        let t_c = target_sig.clone();
        let i_c = impulse_sig.clone();
        let v_c = Rc::clone(&last_val);
        let vel_c = Rc::clone(&last_vel);

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&t_c);
            cx.track(&i_c);
            let target = *t_c.read();
            let impulse = *i_c.read();
            let anim = cx.use_animated_f32_with_impulse(
                target,
                impulse,
                TransitionSpec::spring(SpringSpec::from_response_damping(0.25, 0.85)),
            );
            v_c.set(anim.value());
            vel_c.set(anim.velocity());
            SizedBox::new(Size::new(10.0, 10.0)).unwrap().build(cx)
        });

        let t0 = Instant::now();
        let eff0 = runtime.update(t0);
        assert_ne!(eff0.control_flow, Some(ControlFlowEffect::Poll));
        assert_eq!(last_val.get(), 0.0);

        // Inject a positive velocity impulse on a settled spring -> enters Poll and moves > 0.
        impulse_sig.set(120.0);
        let eff1 = runtime.update(t0);
        assert_eq!(eff1.control_flow, Some(ControlFlowEffect::Poll));
        // Clear one-shot impulse so subsequent rebuilds don't re-inject it.
        impulse_sig.set(0.0);

        let eff2 = runtime.update(t0 + Duration::from_millis(32));
        assert_eq!(eff2.control_flow, Some(ControlFlowEffect::Poll));
        assert!(
            last_val.get() > 0.5,
            "impulse must displace spring positively, got {}",
            last_val.get()
        );

        // Step until settled -> must transition cleanly to ControlFlowEffect::Wait at target 0.0.
        let mut saw_wait = false;
        let mut t = t0 + Duration::from_millis(32);
        for _ in 0..180 {
            t += Duration::from_millis(16);
            let eff = runtime.update(t);
            if eff.control_flow == Some(ControlFlowEffect::Wait) {
                saw_wait = true;
                break;
            }
        }
        assert!(saw_wait, "spring must settle to ControlFlowEffect::Wait");
        assert!((last_val.get() - 0.0).abs() < 1e-4);
        assert!((last_vel.get() - 0.0).abs() < 1e-4);

        // Subsequent idle update must NOT re-enter Poll.
        let eff_idle = runtime.update(t + Duration::from_millis(16));
        assert_ne!(eff_idle.control_flow, Some(ControlFlowEffect::Poll));
    }
}
