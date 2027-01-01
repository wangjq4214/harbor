//! Integration tests for asynchronous local background luminance adaptation (`Auto Tone`):
//! eligibility, hysteresis, 0.3 s darkness convergence, `reduced_motion` snapping,
//! zero `Poll` frames once settled, and descendant `BuildCx::glass_tone()` rebuild stability.

use harbor_widget::prelude::*;
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::{ControlFlowEffect, GlassTone};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct ToneProbe {
    observed: Rc<RefCell<Vec<Option<GlassTone>>>>,
}

impl Component for ToneProbe {
    fn build(&self, cx: &mut BuildCx) -> View {
        let tone = cx.glass_tone();
        self.observed.borrow_mut().push(tone);
        TextLabel::new(match tone {
            Some(GlassTone::Dark) => "dark",
            Some(GlassTone::Light) => "light",
            None => "none",
        })
        .build(cx)
    }
}

#[test]
fn runtime_tracks_only_eligible_small_untinted_auto_surfaces() {
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(400, 400, 1.0));
    rt.set_root(
        Column::new()
            // Eligible: 88x60 dp, Auto, untinted
            .push_child(
                SizedBox::new(Size::new(88.0, 60.0)).unwrap().child(
                    BackdropFilter::glass(GlassStyle::regular().dark(true).auto_tone())
                        .child(SizedBox::new(Size::new(88.0, 60.0)).unwrap()),
                ),
            )
            // Ineligible: > 88 dp shortest side (100x100)
            .push_child(
                SizedBox::new(Size::new(100.0, 100.0)).unwrap().child(
                    BackdropFilter::glass(GlassStyle::regular().dark(true).auto_tone())
                        .child(SizedBox::new(Size::new(100.0, 100.0)).unwrap()),
                ),
            )
            // Ineligible: tinted
            .push_child(
                SizedBox::new(Size::new(48.0, 48.0)).unwrap().child(
                    BackdropFilter::glass(
                        GlassStyle::regular()
                            .dark(true)
                            .auto_tone()
                            .tint(Some(Color::from_srgb(0.2, 0.4, 0.9, 0.4))),
                    )
                    .child(SizedBox::new(Size::new(48.0, 48.0)).unwrap()),
                ),
            )
            // Ineligible: fixed Dark appearance
            .push_child(
                SizedBox::new(Size::new(48.0, 48.0)).unwrap().child(
                    BackdropFilter::glass(GlassStyle::regular().dark(true))
                        .child(SizedBox::new(Size::new(48.0, 48.0)).unwrap()),
                ),
            ),
    );
    rt.update(Instant::now());
    let metered = rt.metered_glass_surface_ids();
    assert_eq!(
        metered.len(),
        1,
        "only the small untinted Auto surface should be metered"
    );
}

#[test]
fn tone_flip_rebuilds_descendant_once_transitions_darkness_over_0_3s_and_stops_polling() {
    let observed = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(200, 200, 1.0));
    rt.set_root(SizedBox::new(Size::new(120.0, 64.0)).unwrap().child(
        BackdropFilter::glass(GlassStyle::regular().dark(true).auto_tone()).child(View::deferred(
            ToneProbe {
                observed: Rc::clone(&observed),
            },
        )),
    ));

    let t0 = Instant::now();
    let e0 = rt.update(t0);
    assert_ne!(
        e0.control_flow,
        Some(ControlFlowEffect::Poll),
        "idle settled Auto surface must not poll"
    );
    assert_eq!(*observed.borrow(), vec![Some(GlassTone::Dark)]);

    let surface_id = rt.metered_glass_surface_ids()[0];

    // Jitter inside dark-scheme deadband [0.7, 0.9] must not flip or rebuild descendant.
    for luma in [0.70, 0.80, 0.90] {
        let eff = rt.apply_luminance_reading(surface_id, luma);
        assert!(!eff.request_redraw);
        let u = rt.update(t0 + Duration::from_millis(16));
        assert_ne!(u.control_flow, Some(ControlFlowEffect::Poll));
    }
    assert_eq!(
        observed.borrow().len(),
        1,
        "boundary jitter must not trigger descendant rebuilds"
    );

    // Crossing above 0.9 flips to Light, starts 0.3s transition, and rebuilds descendant ONCE.
    let flip_eff = rt.apply_luminance_reading(surface_id, 0.95);
    assert!(flip_eff.request_redraw);
    assert_eq!(flip_eff.control_flow, Some(ControlFlowEffect::Poll));

    let u1 = rt.update(t0 + Duration::from_millis(20));
    assert_eq!(u1.control_flow, Some(ControlFlowEffect::Poll));
    assert_eq!(
        *observed.borrow(),
        vec![Some(GlassTone::Dark), Some(GlassTone::Light)],
        "descendant must rebuild exactly once with the new GlassTone"
    );

    // Halfway through 0.3s transition: still polling, zero extra descendant rebuilds.
    let u_mid = rt.update(t0 + Duration::from_millis(170));
    assert!(u_mid.request_redraw);
    assert_eq!(u_mid.control_flow, Some(ControlFlowEffect::Poll));
    let (tone_mid, darkness_mid) = rt.auto_tone_state(surface_id).unwrap();
    assert_eq!(tone_mid, GlassTone::Light);
    assert!(
        (darkness_mid - 0.5).abs() < 0.05,
        "expected ~0.5 darkness at 150ms, got {darkness_mid}"
    );
    assert_eq!(
        observed.borrow().len(),
        2,
        "darkness ticks must not trigger extra descendant rebuilds"
    );

    // At >= 0.3s after anchor, darkness settles at 0.0 and emits Wait.
    let u_done = rt.update(t0 + Duration::from_millis(330));
    assert!(u_done.request_redraw);
    assert_eq!(u_done.control_flow, Some(ControlFlowEffect::Wait));
    assert_eq!(
        rt.auto_tone_state(surface_id),
        Some((GlassTone::Light, 0.0))
    );

    // Subsequent updates emit zero Poll frames and zero rebuilds.
    for step in 1..=5 {
        let u_idle = rt.update(t0 + Duration::from_millis(330 + step * 50));
        assert!(!u_idle.request_redraw);
        assert_ne!(u_idle.control_flow, Some(ControlFlowEffect::Poll));
    }
    assert_eq!(
        observed.borrow().len(),
        2,
        "settled surface must never loop rebuilds"
    );
}

#[test]
fn reduced_motion_snaps_darkness_immediately_with_zero_poll_frames() {
    let observed = Rc::new(RefCell::new(Vec::new()));
    let theme = Theme {
        reduced_motion: true,
        ..Default::default()
    };

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(200, 200, 1.0));
    rt.set_root(ThemeProvider::new(theme).unwrap().child(
        SizedBox::new(Size::new(120.0, 64.0)).unwrap().child(
            BackdropFilter::glass(GlassStyle::regular().dark(false).auto_tone()).child(
                View::deferred(ToneProbe {
                    observed: Rc::clone(&observed),
                }),
            ),
        ),
    ));

    let t0 = Instant::now();
    rt.update(t0);
    assert_eq!(*observed.borrow(), vec![Some(GlassTone::Light)]);
    let surface_id = rt.metered_glass_surface_ids()[0];

    // Light base scheme: luma < 0.1 flips to Dark and snaps darkness immediately to 1.0.
    let flip = rt.apply_luminance_reading(surface_id, 0.05);
    assert!(flip.request_redraw);
    assert_ne!(
        flip.control_flow,
        Some(ControlFlowEffect::Poll),
        "reduced_motion must not request Poll"
    );
    assert_eq!(rt.auto_tone_state(surface_id), Some((GlassTone::Dark, 1.0)));

    let u = rt.update(t0 + Duration::from_millis(16));
    assert_ne!(u.control_flow, Some(ControlFlowEffect::Poll));
    assert_eq!(
        *observed.borrow(),
        vec![Some(GlassTone::Light), Some(GlassTone::Dark)]
    );
}
