//! `Runtime::update(now)`-driven Liquid Glass motion controllers (`Flex`, `Drift`,
//! `Lens`, and `Morph`) with desktop mouse attenuation and `Theme.reduced_motion`
//! immediate snapping.
//!
//! Motion controllers adapted from Glass-HQ/liquid-glass (MIT).
//! Copyright (c) 2026 Glass HQ.

pub mod flex;
pub mod lens;
pub mod morph;

pub use flex::{
    DESKTOP_MOUSE_ATTENUATION, Drift, DriftConfig, DriftInput, DriftOutput, Flex, FlexConfig,
    FlexInput, FlexOutput, PointerKind,
};
pub use lens::{Lens, LensConfig, LensInput, LensOutput, lowered_recipe};
pub use morph::{Morph, MorphConfig, MorphInput, MorphOutput};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::ControlFlowEffect;
    use crate::glass::{GlassGlow, GlassMaterial, GlassRecipe};
    use crate::layout::{Point, Rect, Size};
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::VisualTransform;
    use crate::signal::Signal;
    use crate::theme::Theme;
    use crate::view::{BuildCx, Component};
    use crate::widgets::{SizedBox, ThemeProvider};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    #[test]
    fn flex_bounded_growth_lean_glow_and_mouse_attenuation() {
        let cfg = FlexConfig::default();
        let touch_in = FlexInput {
            pressed: true,
            hovered: true,
            pointer_position: Point::new(80.0, 40.0),
            drag_delta: Point::new(120.0, 0.0),
            origin: Point::new(50.0, 50.0),
            pointer_kind: PointerKind::Touch,
            release_impulse: None,
        };
        let mouse_in = FlexInput {
            pointer_kind: PointerKind::Mouse,
            ..touch_in
        };

        let (t_sx, t_sy, t_tx, t_ty, t_glow) = Flex::compute_targets(cfg, touch_in);
        let (m_sx, m_sy, m_tx, _m_ty, m_glow) = Flex::compute_targets(cfg, mouse_in);

        // Press + horizontal drag grows scale_x, leans +x, and activates glow.
        assert!(t_sx > 1.0 && t_sx <= 1.0 + cfg.max_scale_delta);
        assert!(t_sy >= 1.0 - cfg.max_scale_delta && t_sy <= 1.0 + cfg.max_scale_delta);
        assert!(t_sx > t_sy, "horizontal drag should stretch X more than Y");
        assert!(t_tx > 0.0 && t_tx < cfg.drag_lean_dp);
        assert_eq!(t_ty, 0.0);
        assert_eq!(t_glow, cfg.press_glow);

        // Desktop mouse receives exact 50% attenuation on press growth, stretch, and lean.
        assert!(((m_sx - 1.0) - 0.5 * (t_sx - 1.0)).abs() < 1e-5);
        assert!(((m_sy - 1.0) - 0.5 * (t_sy - 1.0)).abs() < 1e-5);
        assert!((m_tx - 0.5 * t_tx).abs() < 1e-5);
        assert_eq!(m_glow, cfg.press_glow);

        // Even extreme drag stays bounded by max_scale_delta and drag_lean_dp.
        let extreme = FlexInput {
            drag_delta: Point::new(100_000.0, 0.0),
            ..touch_in
        };
        let (e_sx, e_sy, e_tx, _, _) = Flex::compute_targets(cfg, extreme);
        assert!(e_sx <= 1.0 + cfg.max_scale_delta);
        assert!(e_sy >= 1.0 - cfg.max_scale_delta);
        assert!(e_tx < cfg.drag_lean_dp);

        // Runtime-driven press -> release cycle must settle to IDENTITY + Wait.
        let input_sig = Signal::new(FlexInput::default());
        let output = Rc::new(RefCell::new(None::<FlexOutput>));
        let in_c = input_sig.clone();
        let out_c = Rc::clone(&output);

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 200, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&in_c);
            let out = Flex::use_motion(cx, cfg, *in_c.read());
            *out_c.borrow_mut() = Some(out);
            SizedBox::new(Size::new(100.0, 50.0)).unwrap().build(cx)
        });

        let t0 = Instant::now();
        let eff0 = runtime.update(t0);
        assert_ne!(eff0.control_flow, Some(ControlFlowEffect::Poll));
        assert_eq!(
            output.borrow().unwrap().transform,
            VisualTransform::IDENTITY
        );
        assert_eq!(output.borrow().unwrap().glow, GlassGlow::NONE);

        // Press and drag with mouse.
        input_sig.set(mouse_in);
        let eff_press = runtime.update(t0);
        assert_eq!(eff_press.control_flow, Some(ControlFlowEffect::Poll));

        let mut t = t0;
        for _ in 0..30 {
            t += Duration::from_millis(16);
            runtime.update(t);
        }
        let pressed_out = output.borrow().unwrap();
        assert!(pressed_out.transform.scale_x > 1.01);
        assert!(pressed_out.transform.translate_x > 0.5);
        assert!(pressed_out.glow.intensity > 0.5);

        // Release and step until Wait.
        input_sig.set(FlexInput::default());
        runtime.update(t);
        let mut saw_wait = false;
        for _ in 0..180 {
            t += Duration::from_millis(16);
            let eff = runtime.update(t);
            if eff.control_flow == Some(ControlFlowEffect::Wait) {
                saw_wait = true;
                break;
            }
        }
        assert!(saw_wait, "Flex must settle to ControlFlowEffect::Wait");
        let rest_out = output.borrow().unwrap();
        assert_eq!(rest_out.transform, VisualTransform::IDENTITY);
        assert_eq!(rest_out.glow, GlassGlow::NONE);
    }

    #[test]
    fn drift_stretches_along_velocity_and_squashes_on_braking() {
        let cfg = DriftConfig::default();

        // Pure positive X velocity -> stretches X (> 1.0), squashes Y (< 1.0).
        let (sx_fast, sy_fast) = Drift::compute_target_scale(
            cfg,
            DriftInput {
                velocity: Point::new(800.0, 0.0),
                acceleration: Point::ZERO,
                origin: Point::ZERO,
                pointer_kind: PointerKind::Touch,
            },
        );
        assert!(sx_fast > 1.0 && sx_fast < 1.0 + cfg.max_stretch);
        assert!(sy_fast < 1.0 && sy_fast > 1.0 - cfg.max_stretch);

        // Mouse receives 50% attenuation relative to Touch at moderate velocity.
        let (sx_mouse, _) = Drift::compute_target_scale(
            cfg,
            DriftInput {
                velocity: Point::new(400.0, 0.0),
                acceleration: Point::ZERO,
                origin: Point::ZERO,
                pointer_kind: PointerKind::Mouse,
            },
        );
        let (sx_touch, _) = Drift::compute_target_scale(
            cfg,
            DriftInput {
                velocity: Point::new(400.0, 0.0),
                acceleration: Point::ZERO,
                origin: Point::ZERO,
                pointer_kind: PointerKind::Touch,
            },
        );
        assert!(sx_mouse > 1.0 && sx_mouse < sx_touch);

        // Strong braking (acceleration opposing velocity) -> squashes X (< 1.0) and expands Y (> 1.0).
        let (sx_brake, sy_brake) = Drift::compute_target_scale(
            cfg,
            DriftInput {
                velocity: Point::new(150.0, 0.0),
                acceleration: Point::new(-1600.0, 0.0),
                origin: Point::ZERO,
                pointer_kind: PointerKind::Touch,
            },
        );
        assert!(
            sx_brake < 1.0,
            "braking must squash motion axis, got sx={sx_brake}"
        );
        assert!(
            sy_brake > 1.0,
            "braking must expand perpendicular axis, got sy={sy_brake}"
        );
    }

    #[test]
    fn lens_interpolates_rest_to_lifted_recipes_and_ucontent() {
        let cfg = LensConfig {
            lifted_material: GlassMaterial::Lens,
            dark: true,
            rest_size: Size::new(90.0, 38.0),
            lifted_size: Size::new(106.0, 48.0),
            rest_radius: 16.0,
            lifted_radius: 24.0,
            ..LensConfig::default()
        };

        let (rest_sz, rest_r, rest_rec, rest_content) = Lens::evaluate_state(cfg, 0.0);
        let (mid_sz, mid_r, mid_rec, mid_content) = Lens::evaluate_state(cfg, 0.5);
        let (lift_sz, lift_r, lift_rec, lift_content) = Lens::evaluate_state(cfg, 1.0);

        assert_eq!(rest_sz, cfg.rest_size);
        assert_eq!(rest_r, cfg.rest_radius);
        assert!(rest_content.is_none(), "uContent must be inactive at rest");
        assert_eq!(rest_rec.refract_inner_strength, 0.0);

        assert!((mid_sz.width - 98.0).abs() < 1e-4);
        assert!((mid_r - 20.0).abs() < 1e-4);
        assert!(mid_content.is_some());
        assert!(mid_rec.refract_inner_strength > rest_rec.refract_inner_strength);
        assert!(mid_rec.refract_inner_strength < lift_rec.refract_inner_strength);

        assert_eq!(lift_sz, cfg.lifted_size);
        assert_eq!(lift_r, cfg.lifted_radius);
        let lc = lift_content.expect("uContent must be active when lifted");
        assert!((lc.content_scale - cfg.lens_content.content_scale).abs() < 1e-4);
        let expected_lifted = GlassRecipe::for_surface(GlassMaterial::Lens, 48.0, true);
        assert_eq!(lift_rec, expected_lifted);

        // Runtime-driven lift + slide settles back to Wait.
        let input_sig = Signal::new(LensInput {
            lifted: false,
            target_center: Point::new(50.0, 24.0),
            pointer_kind: PointerKind::Touch,
            acceleration: None,
        });
        let output = Rc::new(RefCell::new(None::<LensOutput>));
        let in_c = input_sig.clone();
        let out_c = Rc::clone(&output);

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 120, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&in_c);
            let out = Lens::use_motion(cx, cfg, *in_c.read());
            *out_c.borrow_mut() = Some(out);
            SizedBox::new(Size::new(300.0, 60.0)).unwrap().build(cx)
        });

        let t0 = Instant::now();
        runtime.update(t0);
        assert!(!output.borrow().unwrap().u_content_active);
        assert_eq!(
            output.borrow().unwrap().transform,
            VisualTransform::IDENTITY
        );

        // Lift and slide right -> triggers Poll, uContent, and Drift scale distortion.
        input_sig.set(LensInput {
            lifted: true,
            target_center: Point::new(260.0, 24.0),
            pointer_kind: PointerKind::Touch,
            acceleration: None,
        });
        let eff = runtime.update(t0);
        assert_eq!(eff.control_flow, Some(ControlFlowEffect::Poll));

        let mut t = t0;
        let mut saw_drift = false;
        let mut saw_wait = false;
        for _ in 0..240 {
            t += Duration::from_millis(16);
            let eff = runtime.update(t);
            let cur = output.borrow().unwrap();
            if cur.transform.scale_x > 1.005 {
                saw_drift = true;
            }
            if eff.control_flow == Some(ControlFlowEffect::Wait) {
                saw_wait = true;
                break;
            }
        }
        assert!(saw_drift, "moving Lens should trigger Drift stretch");
        assert!(saw_wait, "Lens must settle to ControlFlowEffect::Wait");
        let final_out = output.borrow().unwrap();
        assert!(final_out.u_content_active);
        assert!((final_out.center.x - 260.0).abs() < 1e-2);
        assert_eq!(final_out.transform, VisualTransform::IDENTITY);
    }

    #[test]
    fn morph_two_shape_transition_and_mid_flight_reversal() {
        let cfg = MorphConfig::default();
        let trigger = Rect::from_min_size(Point::new(20.0, 20.0), Size::new(120.0, 36.0));
        let menu = Rect::from_min_size(Point::new(20.0, 64.0), Size::new(220.0, 160.0));

        // Pure endpoint and midpoint checks.
        let closed = Morph::evaluate_geometry(
            cfg,
            MorphInput {
                open: false,
                trigger_rect: trigger,
                menu_rect: menu,
            },
            0.0,
            false,
        );
        assert!(!closed.mounted);
        assert_eq!(closed.soft, 0.0);
        assert_eq!(closed.melt, 0.0);
        assert_eq!(closed.menu_shape.rect, trigger);

        let mid = Morph::evaluate_geometry(
            cfg,
            MorphInput {
                open: true,
                trigger_rect: trigger,
                menu_rect: menu,
            },
            0.5,
            true,
        );
        assert!(mid.mounted);
        assert!((mid.soft - cfg.peak_soft).abs() < 1e-4);
        assert!((mid.melt - cfg.peak_melt).abs() < 1e-4);
        assert!(mid.content_clip.min.x >= mid.menu_shape.rect.min.x);
        assert!(mid.content_clip.max.x <= mid.menu_shape.rect.max.x);

        let opened = Morph::evaluate_geometry(
            cfg,
            MorphInput {
                open: true,
                trigger_rect: trigger,
                menu_rect: menu,
            },
            1.0,
            false,
        );
        assert!(opened.mounted);
        assert_eq!(opened.soft, 0.0);
        assert_eq!(opened.melt, 0.0);
        assert_eq!(opened.menu_shape.rect, menu);
        assert_eq!(opened.content_opacity, 1.0);

        // Runtime-driven open -> mid-flight close reversal -> exact Wait settlement.
        let open_sig = Signal::new(false);
        let output = Rc::new(RefCell::new(None::<MorphOutput>));
        let open_c = open_sig.clone();
        let out_c = Rc::clone(&output);

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&open_c);
            let out = Morph::use_motion(
                cx,
                cfg,
                MorphInput {
                    open: *open_c.read(),
                    trigger_rect: trigger,
                    menu_rect: menu,
                },
            );
            *out_c.borrow_mut() = Some(out);
            SizedBox::new(Size::new(300.0, 240.0)).unwrap().build(cx)
        });

        let t0 = Instant::now();
        runtime.update(t0);
        assert!(!output.borrow().unwrap().mounted);

        // Start opening.
        open_sig.set(true);
        let eff_open = runtime.update(t0);
        assert_eq!(eff_open.control_flow, Some(ControlFlowEffect::Poll));

        let mut t = t0;
        for _ in 0..8 {
            t += Duration::from_millis(16);
            runtime.update(t);
        }
        let mid_open = output.borrow().unwrap();
        assert!(mid_open.progress > 0.1 && mid_open.progress < 0.95);
        assert!(mid_open.soft > 0.0);

        // Reverse mid-flight: close while still opening!
        let progress_at_reverse = mid_open.progress;
        open_sig.set(false);
        let eff_rev = runtime.update(t);
        assert_eq!(eff_rev.control_flow, Some(ControlFlowEffect::Poll));
        // Must not jump immediately to 0.0 on reversal frame.
        assert!(
            (output.borrow().unwrap().progress - progress_at_reverse).abs() < 0.05,
            "mid-flight reversal must preserve continuity"
        );

        let mut saw_wait = false;
        for _ in 0..200 {
            t += Duration::from_millis(16);
            let eff = runtime.update(t);
            if eff.control_flow == Some(ControlFlowEffect::Wait) {
                saw_wait = true;
                break;
            }
        }
        assert!(saw_wait, "reversed Morph must settle to Wait");
        let final_out = output.borrow().unwrap();
        assert!(!final_out.mounted);
        assert_eq!(final_out.progress, 0.0);
        assert_eq!(final_out.soft, 0.0);

        // No leaked Poll after settlement.
        let eff_idle = runtime.update(t + Duration::from_millis(16));
        assert_ne!(eff_idle.control_flow, Some(ControlFlowEffect::Poll));
    }

    #[test]
    fn reduced_motion_snaps_all_four_controllers_with_zero_poll_frames() {
        let active_sig = Signal::new(false);
        let flex_out = Rc::new(RefCell::new(None::<FlexOutput>));
        let drift_out = Rc::new(RefCell::new(None::<DriftOutput>));
        let lens_out = Rc::new(RefCell::new(None::<LensOutput>));
        let morph_out = Rc::new(RefCell::new(None::<MorphOutput>));

        let a_c = active_sig.clone();
        let f_c = Rc::clone(&flex_out);
        let d_c = Rc::clone(&drift_out);
        let l_c = Rc::clone(&lens_out);
        let m_c = Rc::clone(&morph_out);

        let trigger = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(100.0, 36.0));
        let menu = Rect::from_min_size(Point::new(10.0, 52.0), Size::new(200.0, 140.0));

        #[derive(Clone)]
        struct AllControllers {
            active: Signal<bool>,
            flex_out: Rc<RefCell<Option<FlexOutput>>>,
            drift_out: Rc<RefCell<Option<DriftOutput>>>,
            lens_out: Rc<RefCell<Option<LensOutput>>>,
            morph_out: Rc<RefCell<Option<MorphOutput>>>,
            trigger: Rect,
            menu: Rect,
        }
        impl Component for AllControllers {
            fn build(&self, cx: &mut BuildCx) -> crate::view::View {
                cx.track(&self.active);
                let active = *self.active.read();

                *self.flex_out.borrow_mut() = Some(Flex::use_motion(
                    cx,
                    FlexConfig::default(),
                    FlexInput {
                        pressed: active,
                        hovered: active,
                        pointer_position: Point::new(40.0, 20.0),
                        drag_delta: if active {
                            Point::new(50.0, 0.0)
                        } else {
                            Point::ZERO
                        },
                        origin: Point::new(50.0, 25.0),
                        pointer_kind: PointerKind::Touch,
                        release_impulse: if active {
                            Some(Point::new(200.0, 0.0))
                        } else {
                            None
                        },
                    },
                ));

                *self.drift_out.borrow_mut() = Some(Drift::use_motion(
                    cx,
                    DriftConfig::default(),
                    DriftInput {
                        velocity: if active {
                            Point::new(600.0, 0.0)
                        } else {
                            Point::ZERO
                        },
                        acceleration: Point::ZERO,
                        origin: Point::new(50.0, 25.0),
                        pointer_kind: PointerKind::Touch,
                    },
                ));

                *self.lens_out.borrow_mut() = Some(Lens::use_motion(
                    cx,
                    LensConfig::default(),
                    LensInput {
                        lifted: active,
                        target_center: if active {
                            Point::new(240.0, 25.0)
                        } else {
                            Point::new(40.0, 25.0)
                        },
                        pointer_kind: PointerKind::Touch,
                        acceleration: None,
                    },
                ));

                *self.morph_out.borrow_mut() = Some(Morph::use_motion(
                    cx,
                    MorphConfig::default(),
                    MorphInput {
                        open: active,
                        trigger_rect: self.trigger,
                        menu_rect: self.menu,
                    },
                ));

                SizedBox::new(Size::new(300.0, 200.0)).unwrap().build(cx)
            }
        }

        let mut theme = Theme::default();
        theme.reduced_motion = true;
        let child = AllControllers {
            active: a_c,
            flex_out: f_c,
            drift_out: d_c,
            lens_out: l_c,
            morph_out: m_c,
            trigger,
            menu,
        };

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(400, 300, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            ThemeProvider::new(theme.clone())
                .unwrap()
                .child(child.clone())
                .build(cx)
        });

        let t0 = Instant::now();
        let eff0 = runtime.update(t0);
        assert_ne!(eff0.control_flow, Some(ControlFlowEffect::Poll));

        // Activate all four controllers under reduced_motion == true -> 0 Poll frames, instant snap.
        active_sig.set(true);
        let eff1 = runtime.update(t0 + Duration::from_millis(16));
        assert_ne!(
            eff1.control_flow,
            Some(ControlFlowEffect::Poll),
            "reduced_motion must emit 0 Poll frames"
        );

        let f = flex_out.borrow().unwrap();
        let d = drift_out.borrow().unwrap();
        let l = lens_out.borrow().unwrap();
        let m = morph_out.borrow().unwrap();
        assert!(!f.is_animating && f.transform.scale_x > 1.05 && f.glow.intensity == 1.0);
        assert!(!d.is_animating && d.transform.scale_x > 1.05);
        assert!(!l.is_animating && l.lift == 1.0 && l.u_content_active && l.center.x == 240.0);
        assert!(!m.is_animating && m.progress == 1.0 && m.mounted && m.menu_shape.rect == menu);

        // Deactivate all four -> 0 Poll frames, instant snap back to rest.
        active_sig.set(false);
        let eff2 = runtime.update(t0 + Duration::from_millis(32));
        assert_ne!(eff2.control_flow, Some(ControlFlowEffect::Poll));
        assert_eq!(
            flex_out.borrow().unwrap().transform,
            VisualTransform::IDENTITY
        );
        assert_eq!(
            drift_out.borrow().unwrap().transform,
            VisualTransform::IDENTITY
        );
        assert_eq!(lens_out.borrow().unwrap().lift, 0.0);
        assert!(!lens_out.borrow().unwrap().u_content_active);
        assert!(!morph_out.borrow().unwrap().mounted);
    }
}
