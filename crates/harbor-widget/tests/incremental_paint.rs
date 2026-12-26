use harbor_widget::ext::{BoxConstraints, Primitive, TextMetrics};
use harbor_widget::layout::{Point, Rect, Size};
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::{SceneGraph, SceneItem};
use harbor_widget::{BuildCx, Color, Column, Component, Signal, View};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone)]
struct CountingPaintLeaf {
    color: Color,
    paints: Rc<Cell<usize>>,
}

impl harbor_widget::ext::PrimitiveLeaf for CountingPaintLeaf {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        constraints.constrain(Size::new(40.0, 20.0))
    }

    fn paint_primitives(&self, rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        self.paints.set(self.paints.get() + 1);
        vec![Primitive::quad(rect, self.color, 0.0)]
    }
}

#[derive(Clone)]
struct VariableCountBranch {
    count: Signal<usize>,
}

impl Component for VariableCountBranch {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.count);
        let n = *self.count.read();
        let mut col = Column::new();
        for _ in 0..n {
            col = col.push_child(View::leaf(CountingPaintLeaf {
                color: Color::GREEN,
                paints: Rc::new(Cell::new(0)),
            }));
        }
        col.build(cx)
    }
}

#[test]
fn clean_sibling_reuses_paint_cache_with_rebased_paint_order_and_stable_ids() {
    let count = Signal::new(1usize);
    let clean_paints = Rc::new(Cell::new(0usize));
    let count_c = count.clone();
    let clean_p = clean_paints.clone();

    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(200, 200, 1.0));
    runtime.set_root(move |cx: &mut BuildCx| {
        Column::new()
            .push_child(VariableCountBranch {
                count: count_c.clone(),
            })
            .push_child(View::leaf(CountingPaintLeaf {
                color: Color::BLUE,
                paints: clean_p.clone(),
            }))
            .build(cx)
    });
    runtime.update(Instant::now());
    assert_eq!(clean_paints.get(), 1);
    let initial = harbor_widget::__bench::paint_only(&mut runtime);
    let clean_id = initial.last().unwrap().id;
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].paint_order, 0);
    assert_eq!(initial[1].paint_order, 1);

    // Growing the preceding sibling shifts paint_order of the clean leaf and its origin.
    count.set(3);
    runtime.update(Instant::now());
    let after = harbor_widget::__bench::paint_only(&mut runtime);
    assert_eq!(after.len(), 4);
    for (idx, item) in after.iter().enumerate() {
        assert_eq!(item.paint_order, idx as u32);
    }
    assert_eq!(
        after.last().unwrap().id,
        clean_id,
        "clean sibling must preserve its stable scene item ID"
    );
    // Clean paint pass with no changes reuses cache without calling paint_primitives again.
    let paints_after_shift = clean_paints.get();
    let _ = harbor_widget::__bench::paint_only(&mut runtime);
    assert_eq!(
        clean_paints.get(),
        paints_after_shift,
        "clean paint pass must reuse cached paint output"
    );
}

#[test]
fn scene_graph_diff_fast_path_and_coalesce_large_delta() {
    let items: Vec<SceneItem> = (0..500u64)
        .map(|i| SceneItem {
            id: i + 1,
            primitive: Primitive::quad(
                Rect::from_min_size(Point::new(i as f32, 0.0), Size::new(10.0, 10.0)),
                Color::WHITE,
                0.0,
            ),
            clips: Vec::new(),
            paint_order: i as u32,
            transform: harbor_widget::VisualTransform::IDENTITY,
            lens_capture: None,
        })
        .collect();

    let mut graph = SceneGraph::new();
    let d1 = graph.diff(items.clone());
    assert_eq!(d1.added.len(), 500);
    assert!(graph.diff(items.clone()).is_empty());

    let mut modified_items = items.clone();
    modified_items[250].paint_order = 999;
    let d2 = graph.diff(modified_items);
    assert!(d2.added.is_empty());
    assert!(d2.removed.is_empty());
    assert_eq!(d2.modified.len(), 1);
    assert_eq!(d2.modified[0].id, 251);

    let coalesced = harbor_widget::__bench::scene_coalesce(d1, d2);
    assert_eq!(coalesced.added.len(), 500);
    assert!(coalesced.modified.is_empty());
    assert!(coalesced.removed.is_empty());
    assert_eq!(coalesced.added[250].paint_order, 999);
}
