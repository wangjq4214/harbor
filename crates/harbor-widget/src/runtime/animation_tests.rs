use super::*;
use crate::SizedBox;
use crate::animation::{Curve, SpringSpec, TransitionSpec};
use crate::signal::Signal;
use crate::theme::Theme;
use crate::view::Component;
use crate::widgets::ThemeProvider;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone)]
struct AnimatedProbe {
    target: Signal<f32>,
    spec: TransitionSpec,
    immediate: Signal<bool>,
    samples: Rc<RefCell<Vec<(f32, bool)>>>,
}

impl Component for AnimatedProbe {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.target);
        cx.track(&self.immediate);
        let target = *self.target.read();
        let immediate = *self.immediate.read();
        let animated = cx.use_animated_f32_immediate(target, immediate, self.spec);
        self.samples
            .borrow_mut()
            .push((animated.value(), animated.is_animating()));
        SizedBox::width(animated.value().max(0.0))
            .expect("valid width")
            .into_child_view()
    }
}

#[derive(Clone)]
struct PresenceProbe {
    present: Signal<bool>,
    immediate: Signal<bool>,
    spec: TransitionSpec,
    samples: Rc<RefCell<Vec<(bool, f32, bool)>>>,
}

impl Component for PresenceProbe {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.present);
        cx.track(&self.immediate);
        let present = *self.present.read();
        let immediate = *self.immediate.read();
        let presence = cx.use_presence_immediate(present, immediate, self.spec);
        self.samples.borrow_mut().push((
            presence.is_mounted(),
            presence.progress(),
            presence.is_animating(),
        ));
        SizedBox::width(if presence.is_mounted() {
            200.0 * presence.progress()
        } else {
            0.0
        })
        .expect("valid presence width")
        .into_child_view()
    }
}

fn wrapped_with_theme(reduced_motion: bool, child: impl IntoChildView + 'static) -> View {
    let theme = Theme {
        reduced_motion,
        ..Theme::default()
    };
    ThemeProvider::new(theme)
        .expect("valid theme")
        .child(child)
        .into_child_view()
}

#[test]
fn tween_advances_nonlinearly_and_settles_without_idle_polling() {
    let target = Signal::new(0.0_f32);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(AnimatedProbe {
        target: target.clone(),
        spec: TransitionSpec::tween(Duration::from_millis(200), Curve::EaseOut),
        immediate,
        samples: Rc::clone(&samples),
    });
    let init = runtime.update(t0);
    assert_eq!(init.control_flow, None);
    assert_eq!(samples.borrow().last().copied(), Some((0.0, false)));

    // Trigger transition 0 -> 100
    target.set(100.0);
    let start = runtime.update(t0);
    assert_eq!(start.control_flow, Some(ControlFlowEffect::Poll));
    assert!(start.request_redraw);

    // At 50% duration (100ms), EaseOut should be well past linear midpoint 50.0.
    let mid = runtime.update(t0 + Duration::from_millis(100));
    assert_eq!(mid.control_flow, Some(ControlFlowEffect::Poll));
    assert!(mid.request_redraw);
    let (mid_val, mid_anim) = samples.borrow().last().copied().unwrap();
    assert!(mid_anim);
    assert!(mid_val > 80.0 && mid_val < 100.0, "got mid_val={mid_val}");

    // At 100% duration (200ms), value settles at 100.0 and emits Wait edge.
    let settle = runtime.update(t0 + Duration::from_millis(200));
    assert_eq!(settle.control_flow, Some(ControlFlowEffect::Wait));
    assert!(settle.request_redraw);
    assert_eq!(samples.borrow().last().copied(), Some((100.0, false)));

    // Subsequent idle turns emit no redraw and no Poll.
    let sample_count = samples.borrow().len();
    let idle = runtime.update(t0 + Duration::from_millis(250));
    assert_eq!(idle.control_flow, None);
    assert!(!idle.request_redraw);
    assert_eq!(samples.borrow().len(), sample_count);
}

#[test]
fn mid_flight_retargeting_reverses_smoothly_without_jumping() {
    let target = Signal::new(0.0_f32);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(AnimatedProbe {
        target: target.clone(),
        spec: TransitionSpec::tween(Duration::from_millis(200), Curve::Linear),
        immediate,
        samples: Rc::clone(&samples),
    });
    let _ = runtime.update(t0);

    target.set(100.0);
    let _ = runtime.update(t0);
    let _ = runtime.update(t0 + Duration::from_millis(100));
    let (at_flip, _) = samples.borrow().last().copied().unwrap();
    assert!((at_flip - 50.0).abs() < 1.0, "got at_flip={at_flip}");

    // Interrupt mid-flight and reverse back to 0.0.
    target.set(0.0);
    let flip = runtime.update(t0 + Duration::from_millis(100));
    assert_eq!(flip.control_flow, Some(ControlFlowEffect::Poll));
    let (immediately_after_flip, anim) = samples.borrow().last().copied().unwrap();
    assert!(anim);
    assert!((immediately_after_flip - at_flip).abs() < 1e-3);

    // Advance halfway through reversal (100ms later) -> around 25.0.
    let _ = runtime.update(t0 + Duration::from_millis(200));
    let (rev_mid, _) = samples.borrow().last().copied().unwrap();
    assert!((rev_mid - 25.0).abs() < 1.0, "got rev_mid={rev_mid}");

    // Finish reversal.
    let done = runtime.update(t0 + Duration::from_millis(300));
    assert_eq!(done.control_flow, Some(ControlFlowEffect::Wait));
    assert_eq!(samples.borrow().last().copied(), Some((0.0, false)));
}

#[test]
fn spring_transition_converges_and_settles() {
    let target = Signal::new(0.0_f32);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(AnimatedProbe {
        target: target.clone(),
        spec: TransitionSpec::spring(SpringSpec::snappy()),
        immediate,
        samples: Rc::clone(&samples),
    });
    let _ = runtime.update(t0);

    target.set(1.0);
    let start = runtime.update(t0);
    assert_eq!(start.control_flow, Some(ControlFlowEffect::Poll));

    let _ = runtime.update(t0 + Duration::from_millis(50));
    let (early, early_anim) = samples.borrow().last().copied().unwrap();
    assert!(early_anim);
    assert!(early > 0.0 && early < 1.0);

    let done = runtime.update(t0 + Duration::from_millis(1200));
    assert_eq!(done.control_flow, Some(ControlFlowEffect::Wait));
    assert_eq!(samples.borrow().last().copied(), Some((1.0, false)));
}

#[test]
fn presence_stays_mounted_during_exit_and_retargets_on_reenter() {
    let present = Signal::new(false);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(PresenceProbe {
        present: present.clone(),
        immediate,
        spec: TransitionSpec::tween(Duration::from_millis(200), Curve::Linear),
        samples: Rc::clone(&samples),
    });
    let _ = runtime.update(t0);
    assert_eq!(samples.borrow().last().copied(), Some((false, 0.0, false)));

    // Open and settle.
    present.set(true);
    let _ = runtime.update(t0);
    let _ = runtime.update(t0 + Duration::from_millis(200));
    assert_eq!(samples.borrow().last().copied(), Some((true, 1.0, false)));

    // Begin exit -> stays mounted while animating down.
    present.set(false);
    let t1 = t0 + Duration::from_millis(250);
    let _ = runtime.update(t1);
    let (mounted_start, prog_start, anim_start) = samples.borrow().last().copied().unwrap();
    assert!(mounted_start && anim_start);
    assert!((prog_start - 1.0).abs() < 1e-4);

    let _ = runtime.update(t1 + Duration::from_millis(100));
    let (mounted_mid, prog_mid, anim_mid) = samples.borrow().last().copied().unwrap();
    assert!(mounted_mid && anim_mid);
    assert!((prog_mid - 0.5).abs() < 0.02);

    // Re-enter mid-exit -> remains mounted and reverses smoothly upward.
    present.set(true);
    let t2 = t1 + Duration::from_millis(100);
    let _ = runtime.update(t2);
    let (mounted_rev, prog_rev, anim_rev) = samples.borrow().last().copied().unwrap();
    assert!(mounted_rev && anim_rev);
    assert!((prog_rev - prog_mid).abs() < 1e-3);

    let _ = runtime.update(t2 + Duration::from_millis(200));
    assert_eq!(samples.borrow().last().copied(), Some((true, 1.0, false)));

    // Exit completely -> unmounts on settle.
    present.set(false);
    let t3 = t2 + Duration::from_millis(250);
    let _ = runtime.update(t3);
    let settled = runtime.update(t3 + Duration::from_millis(200));
    assert_eq!(settled.control_flow, Some(ControlFlowEffect::Wait));
    assert_eq!(samples.borrow().last().copied(), Some((false, 0.0, false)));
}

#[test]
fn reduced_motion_snaps_immediately_without_poll() {
    let target = Signal::new(0.0_f32);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(wrapped_with_theme(
        true,
        AnimatedProbe {
            target: target.clone(),
            spec: TransitionSpec::tween(Duration::from_millis(200), Curve::EaseOut),
            immediate,
            samples: Rc::clone(&samples),
        },
    ));
    let _ = runtime.update(t0);

    target.set(100.0);
    let effects = runtime.update(t0);
    assert_ne!(effects.control_flow, Some(ControlFlowEffect::Poll));
    assert_eq!(samples.borrow().last().copied(), Some((100.0, false)));
}

#[test]
fn immediate_flag_snaps_presence_to_unmounted_in_zero_frames() {
    let present = Signal::new(true);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let t0 = Instant::now();

    runtime.set_root(PresenceProbe {
        present: present.clone(),
        immediate: immediate.clone(),
        spec: TransitionSpec::tween(Duration::from_millis(200), Curve::EaseOut),
        samples: Rc::clone(&samples),
    });
    let _ = runtime.update(t0);
    assert_eq!(samples.borrow().last().copied(), Some((true, 1.0, false)));

    immediate.set(true);
    present.set(false);
    let effects = runtime.update(t0 + Duration::from_millis(10));
    assert_ne!(effects.control_flow, Some(ControlFlowEffect::Poll));
    assert_eq!(samples.borrow().last().copied(), Some((false, 0.0, false)));
}

#[cfg(feature = "winit")]
#[test]
fn frame_scheduler_enters_poll_during_animation_and_returns_to_wait_on_settle() {
    let target = Signal::new(0.0_f32);
    let immediate = Signal::new(false);
    let samples = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let mut scheduler = crate::winit::FrameScheduler::default();
    let t0 = Instant::now();

    runtime.set_root(AnimatedProbe {
        target: target.clone(),
        spec: TransitionSpec::tween(Duration::from_millis(100), Curve::EaseOut),
        immediate,
        samples,
    });
    let _ = scheduler.schedule(runtime.update(t0));
    assert_eq!(
        scheduler.about_to_wait(t0, None).control_flow,
        Some(ControlFlowEffect::Wait)
    );

    target.set(50.0);
    let _ = scheduler.frame_started(runtime.update(t0));
    assert_eq!(
        scheduler.frame_completed(t0).control_flow,
        Some(ControlFlowEffect::Poll)
    );

    let _ = scheduler.frame_started(runtime.update(t0 + Duration::from_millis(100)));
    assert_eq!(
        scheduler
            .frame_completed(t0 + Duration::from_millis(100))
            .control_flow,
        Some(ControlFlowEffect::Wait)
    );
}

#[test]
fn animation_settle_preserves_active_wait_until_schedule() {
    use crate::ExternalSurface;
    use crate::scene::primitive::ExternalScheduleDemand;

    #[derive(Clone)]
    struct CombinedProbe {
        target: Signal<f32>,
        deadline: Instant,
    }

    impl Component for CombinedProbe {
        fn build(&self, cx: &mut BuildCx) -> View {
            cx.track(&self.target);
            let target = *self.target.read();
            let _value = cx.use_animated_f32(
                target,
                TransitionSpec::tween(Duration::from_millis(100), Curve::EaseOut),
            );
            let deadline = self.deadline;
            ExternalSurface::new(42u64)
                .schedule_with(std::sync::Arc::new(move |_, now| ExternalScheduleDemand {
                    redraw_now: false,
                    deadline: (deadline > now).then_some(deadline),
                    ordinary_present_eligible: true,
                }))
                .build(cx)
        }
    }

    let target = Signal::new(0.0_f32);
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_millis(500);
    let mut runtime = Runtime::new();
    runtime.set_root(CombinedProbe {
        target: target.clone(),
        deadline,
    });
    assert_eq!(
        runtime.update(t0).control_flow,
        Some(ControlFlowEffect::WaitUntil(deadline))
    );

    target.set(1.0);
    assert_eq!(
        runtime.update(t0).control_flow,
        Some(ControlFlowEffect::Poll)
    );

    // Settling the animation must not clobber the active WaitUntil deadline.
    assert_eq!(
        runtime.update(t0 + Duration::from_millis(100)).control_flow,
        Some(ControlFlowEffect::WaitUntil(deadline))
    );
}
