use harbor_widget::input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent};
use harbor_widget::layout::{BoxConstraints, Point, Size};
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::{Color, ExternalScheduleDemand, ExternalScheduleFn};
use harbor_widget::{
    BuildCx, Column, Component, Curve, EventCtx, EventHandled, ExternalSurface, PointerListener,
    Signal, SizedBox, TransitionSpec, View,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct CountingChild {
    signal: Signal<usize>,
    builds: Rc<Cell<usize>>,
}

impl Component for CountingChild {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.signal);
        self.builds.set(self.builds.get() + 1);
        let _ = *self.signal.read();
        SizedBox::new(Size::new(40.0, 20.0)).unwrap().build(cx)
    }
}

#[derive(Clone)]
struct CountingSibling {
    builds: Rc<Cell<usize>>,
}

impl Component for CountingSibling {
    fn build(&self, cx: &mut BuildCx) -> View {
        self.builds.set(self.builds.get() + 1);
        SizedBox::new(Size::new(40.0, 20.0)).unwrap().build(cx)
    }
}

#[test]
fn localized_signal_rebuilds_only_subscribed_subtree() {
    let target_sig = Signal::new(0usize);
    let root_builds = Rc::new(Cell::new(0usize));
    let target_builds = Rc::new(Cell::new(0usize));
    let sibling_builds = Rc::new(Cell::new(0usize));

    let root_builds_c = root_builds.clone();
    let target_builds_c = target_builds.clone();
    let sibling_builds_c = sibling_builds.clone();
    let target_sig_c = target_sig.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 100, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        root_builds_c.set(root_builds_c.get() + 1);
        Column::new()
            .push_child(CountingChild {
                signal: target_sig_c.clone(),
                builds: target_builds_c.clone(),
            })
            .push_child(CountingSibling {
                builds: sibling_builds_c.clone(),
            })
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(root_builds.get(), 1);
    assert_eq!(target_builds.get(), 1);
    assert_eq!(sibling_builds.get(), 1);

    target_sig.set(1);
    runtime.update(Instant::now());
    assert_eq!(root_builds.get(), 1, "root must not rebuild");
    assert_eq!(target_builds.get(), 2, "dirty subtree must rebuild once");
    assert_eq!(sibling_builds.get(), 1, "clean sibling must not rebuild");
}

#[test]
fn top_down_dedup_builds_parent_and_child_only_once() {
    let parent_sig = Signal::new(0usize);
    let child_sig = Signal::new(0usize);
    let parent_builds = Rc::new(Cell::new(0usize));
    let child_builds = Rc::new(Cell::new(0usize));

    #[derive(Clone)]
    struct ParentComp {
        parent_sig: Signal<usize>,
        child_sig: Signal<usize>,
        parent_builds: Rc<Cell<usize>>,
        child_builds: Rc<Cell<usize>>,
    }
    impl Component for ParentComp {
        fn build(&self, cx: &mut BuildCx) -> View {
            cx.track(&self.parent_sig);
            self.parent_builds.set(self.parent_builds.get() + 1);
            let _ = *self.parent_sig.read();
            CountingChild {
                signal: self.child_sig.clone(),
                builds: self.child_builds.clone(),
            }
            .build(cx)
        }
    }

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 100, 1.0));
    runtime.set_root(ParentComp {
        parent_sig: parent_sig.clone(),
        child_sig: child_sig.clone(),
        parent_builds: parent_builds.clone(),
        child_builds: child_builds.clone(),
    });
    runtime.update(Instant::now());
    assert_eq!(parent_builds.get(), 1);
    assert_eq!(child_builds.get(), 1);

    parent_sig.set(1);
    child_sig.set(1);
    runtime.update(Instant::now());
    assert_eq!(parent_builds.get(), 2);
    assert_eq!(
        child_builds.get(),
        2,
        "child must not be rebuilt twice when ancestor also rebuilds"
    );
}

#[test]
fn sibling_external_schedule_and_animation_survive_partial_rebuild_and_unmount_cleans_up() {
    let toggle_sig = Signal::new(0usize);
    let mounted_sig = Signal::new(true);
    let sibling_polls = Arc::new(AtomicUsize::new(0));
    let branch_polls = Arc::new(AtomicUsize::new(0));

    let sibling_polls_c = Arc::clone(&sibling_polls);
    let sibling_schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| {
        sibling_polls_c.fetch_add(1, Ordering::Relaxed);
        ExternalScheduleDemand {
            deadline: None,
            redraw_now: false,
            ordinary_present_eligible: true,
        }
    });
    let branch_polls_c = Arc::clone(&branch_polls);
    let branch_schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| {
        branch_polls_c.fetch_add(1, Ordering::Relaxed);
        ExternalScheduleDemand {
            deadline: None,
            redraw_now: false,
            ordinary_present_eligible: true,
        }
    });

    #[derive(Clone)]
    struct AnimatedBranch {
        mounted: Signal<bool>,
        schedule: Arc<ExternalScheduleFn>,
    }
    impl Component for AnimatedBranch {
        fn build(&self, cx: &mut BuildCx) -> View {
            cx.track(&self.mounted);
            if !*self.mounted.read() {
                return SizedBox::new(Size::new(10.0, 10.0)).unwrap().build(cx);
            }
            let _anim = cx.use_animated_f32(
                1.0,
                TransitionSpec::tween(Duration::from_millis(200), Curve::Linear),
            );
            ExternalSurface::new(77)
                .schedule_with(Arc::clone(&self.schedule))
                .build(cx)
        }
    }

    #[derive(Clone)]
    struct SiblingExternal {
        schedule: Arc<ExternalScheduleFn>,
    }
    impl Component for SiblingExternal {
        fn build(&self, cx: &mut BuildCx) -> View {
            ExternalSurface::new(88)
                .schedule_with(Arc::clone(&self.schedule))
                .build(cx)
        }
    }

    let toggle_c = toggle_sig.clone();
    let mounted_c = mounted_sig.clone();
    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 100, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        Column::new()
            .push_child(CountingChild {
                signal: toggle_c.clone(),
                builds: Rc::new(Cell::new(0)),
            })
            .push_child(SiblingExternal {
                schedule: Arc::clone(&sibling_schedule),
            })
            .push_child(AnimatedBranch {
                mounted: mounted_c.clone(),
                schedule: Arc::clone(&branch_schedule),
            })
            .build(cx)
    });
    runtime.update(Instant::now());
    let sib_after_mount = sibling_polls.load(Ordering::Relaxed);
    let branch_after_mount = branch_polls.load(Ordering::Relaxed);
    assert!(sib_after_mount >= 1);
    assert!(branch_after_mount >= 1);

    // Partial rebuild of unrelated CountingChild keeps both externals registered.
    toggle_sig.set(1);
    runtime.update(Instant::now());
    assert!(sibling_polls.load(Ordering::Relaxed) > sib_after_mount);
    assert!(branch_polls.load(Ordering::Relaxed) > branch_after_mount);

    // Unmounting AnimatedBranch's external removes only branch 77; sibling 88 stays.
    mounted_sig.set(false);
    runtime.update(Instant::now());
    let sib_before_idle = sibling_polls.load(Ordering::Relaxed);
    let branch_before_idle = branch_polls.load(Ordering::Relaxed);
    runtime.update(Instant::now());
    assert!(sibling_polls.load(Ordering::Relaxed) > sib_before_idle);
    assert_eq!(
        branch_polls.load(Ordering::Relaxed),
        branch_before_idle,
        "unmounted branch external schedule must be removed"
    );
}

#[test]
fn paint_only_event_bypasses_component_rebuild() {
    let builds = Rc::new(Cell::new(0usize));
    let builds_c = builds.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 100, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        builds_c.set(builds_c.get() + 1);
        PointerListener::new()
            .on_pointer(|_, ctx: &mut EventCtx, _| {
                ctx.invalidate_paint();
                EventHandled::Handled
            })
            .child(
                SizedBox::new(Size::new(100.0, 50.0))
                    .unwrap()
                    .background(Color::BLUE)
                    .unwrap(),
            )
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(builds.get(), 1);

    let effects = runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(10.0, 10.0),
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    assert!(effects.request_redraw);
    let update_effects = runtime.update(Instant::now());
    assert!(update_effects.request_redraw);
    assert_eq!(builds.get(), 1, "paint-only event must not rebuild root");
    let _ = BoxConstraints::loose(Size::new(200.0, 100.0));
}
