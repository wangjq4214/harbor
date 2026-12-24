use harbor_widget::ext::{BoxConstraints, TextMetrics};
use harbor_widget::layout::{Point, Rect, Size};
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::{
    Align, Alignment2D, BuildCx, Column, Component, LayoutObserver, Portal, Signal, SizedBox, View,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone)]
struct DirtyLeaf {
    sig: Signal<f32>,
    measures: Rc<Cell<usize>>,
}

impl Component for DirtyLeaf {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.sig);
        let h = *self.sig.read();
        View::leaf(CountingLeafLeaf {
            width: 40.0,
            height: h,
            measures: self.measures.clone(),
        })
    }
}

// Wrapper using PrimitiveLeaf to stay strictly within the public API facade.
#[derive(Clone)]
struct CountingLeafLeaf {
    width: f32,
    height: f32,
    measures: Rc<Cell<usize>>,
}

impl harbor_widget::ext::PrimitiveLeaf for CountingLeafLeaf {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        self.measures.set(self.measures.get() + 1);
        constraints.constrain(Size::new(self.width, self.height))
    }

    fn paint_primitives(
        &self,
        _rect: Rect,
        _metrics: &TextMetrics,
    ) -> Vec<harbor_widget::ext::Primitive> {
        Vec::new()
    }
}

#[test]
fn clean_sibling_subtree_reuses_cached_layout_on_localized_rebuild() {
    let dirty_sig = Signal::new(20.0_f32);
    let dirty_measures = Rc::new(Cell::new(0usize));
    let clean_measures = Rc::new(Cell::new(0usize));
    let dirty_sig_c = dirty_sig.clone();
    let dirty_m = dirty_measures.clone();
    let clean_m = clean_measures.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 100, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        Column::new()
            .push_child(DirtyLeaf {
                sig: dirty_sig_c.clone(),
                measures: dirty_m.clone(),
            })
            .push_child(View::leaf(CountingLeafLeaf {
                width: 40.0,
                height: 20.0,
                measures: clean_m.clone(),
            }))
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(dirty_measures.get(), 1);
    assert_eq!(clean_measures.get(), 1);

    dirty_sig.set(30.0);
    runtime.update(Instant::now());
    assert_eq!(dirty_measures.get(), 2, "dirty leaf must re-measure");
    assert_eq!(
        clean_measures.get(),
        1,
        "clean sibling must hit cached layout without re-measuring"
    );
}

#[test]
fn viewport_resize_skips_rebuild_remeasures_portal_and_deduplicates_layout_observer() {
    let builds = Rc::new(Cell::new(0usize));
    let builds_c = builds.clone();
    let observed_rects = Rc::new(std::cell::RefCell::new(Vec::<Rect>::new()));
    let observed_c = observed_rects.clone();
    let portal_rects = Rc::new(std::cell::RefCell::new(Vec::<Rect>::new()));
    let portal_c = portal_rects.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(300, 200, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        builds_c.set(builds_c.get() + 1);
        let obs = observed_c.clone();
        let p_obs = portal_c.clone();
        Column::new()
            .push_child(
                LayoutObserver::new(move |rect| obs.borrow_mut().push(rect))
                    .child(SizedBox::new(Size::new(50.0, 40.0)).unwrap()),
            )
            .push_child(
                Portal::new().child(
                    LayoutObserver::new(move |rect| p_obs.borrow_mut().push(rect))
                        .child(Align::new(Alignment2D::CENTER)),
                ),
            )
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(builds.get(), 1);
    assert_eq!(observed_rects.borrow().len(), 1);
    assert_eq!(
        portal_rects.borrow().last().unwrap().size(),
        Size::new(300.0, 200.0)
    );

    // Resize: skips rebuild, re-measures portal against new root extent, deduplicates unchanged child.
    assert!(runtime.set_viewport(Viewport::new(420, 260, 1.0)));
    runtime.update(Instant::now());
    assert_eq!(builds.get(), 1, "resize must not rebuild components");
    assert_eq!(
        observed_rects.borrow().len(),
        1,
        "unchanged fixed child rect must not re-fire LayoutObserver"
    );
    assert_eq!(
        portal_rects.borrow().last().unwrap().size(),
        Size::new(420.0, 260.0),
        "portal overlay must measure against root extent"
    );

    // Same viewport again: no-op.
    assert!(!runtime.set_viewport(Viewport::new(420, 260, 1.0)));
    runtime.update(Instant::now());
    assert_eq!(portal_rects.borrow().len(), 2);
}

#[test]
fn layout_observer_receives_shifted_origin_without_remeasuring_clean_child() {
    let dirty_sig = Signal::new(20.0_f32);
    let clean_measures = Rc::new(Cell::new(0usize));
    let observed = Rc::new(std::cell::RefCell::new(Vec::<Rect>::new()));
    let dirty_sig_c = dirty_sig.clone();
    let clean_m = clean_measures.clone();
    let obs = observed.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 200, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        let obs = obs.clone();
        Column::new()
            .push_child(DirtyLeaf {
                sig: dirty_sig_c.clone(),
                measures: Rc::new(Cell::new(0)),
            })
            .push_child(
                LayoutObserver::new(move |rect| obs.borrow_mut().push(rect)).child(View::leaf(
                    CountingLeafLeaf {
                        width: 40.0,
                        height: 20.0,
                        measures: clean_m.clone(),
                    },
                )),
            )
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(observed.borrow().last().unwrap().min, Point::new(0.0, 20.0));
    assert_eq!(clean_measures.get(), 1);

    dirty_sig.set(50.0);
    runtime.update(Instant::now());
    assert_eq!(observed.borrow().last().unwrap().min, Point::new(0.0, 50.0));
    assert_eq!(
        clean_measures.get(),
        1,
        "clean shifted child must still hit layout cache"
    );
}
