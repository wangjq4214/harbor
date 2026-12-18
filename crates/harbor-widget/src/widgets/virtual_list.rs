use crate::layout::{BoxConstraints, LayoutConfigError, Point, Rect, Size};
use crate::scene::primitive::Primitive;
use crate::text::TextMetrics;
use crate::view::{BuildCx, Component, PrimitiveLeaf, View};
use crate::widgets::ScrollController;
use std::ops::Range;
use std::rc::Rc;

type HeightFn = Rc<dyn Fn(&TextMetrics) -> f32>;
type WidthFn = Rc<dyn Fn(BoxConstraints, &TextMetrics) -> f32>;
type PaintBeforeFn = Rc<dyn Fn(Rect, &TextMetrics) -> Vec<Primitive>>;
type PaintItemFn = Rc<dyn Fn(usize, Rect, &TextMetrics) -> Vec<Primitive>>;

#[derive(Clone)]
enum ItemHeight {
    Fixed(f32),
    Dynamic(HeightFn),
}

/// Uniform-height virtualized vertical list driven by [`ScrollController::metrics`].
///
/// Computes the visible `[start, end)` window in $O(1)$ time and emits
/// primitives only for visible items (plus `overscan`), without introducing any
/// clip layer of its own (the enclosing `ScrollView` owns clipping).
#[derive(Clone)]
pub struct VirtualList {
    item_count: usize,
    scroll: ScrollController,
    item_height: ItemHeight,
    overscan: usize,
    vertical_padding: f32,
    min_one_row: bool,
    content_width: Option<WidthFn>,
    paint_before_items: Option<PaintBeforeFn>,
    paint_item: PaintItemFn,
}

impl VirtualList {
    pub fn new(
        item_count: usize,
        scroll: ScrollController,
        item_height: f32,
        paint_item: impl Fn(usize, Rect, &TextMetrics) -> Vec<Primitive> + 'static,
    ) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("VirtualList.item_height", item_height)?;
        Ok(Self {
            item_count,
            scroll,
            item_height: ItemHeight::Fixed(item_height),
            overscan: 1,
            vertical_padding: 0.0,
            min_one_row: false,
            content_width: None,
            paint_before_items: None,
            paint_item: Rc::new(paint_item),
        })
    }

    pub fn with_metrics_height(
        item_count: usize,
        scroll: ScrollController,
        item_height: impl Fn(&TextMetrics) -> f32 + 'static,
        paint_item: impl Fn(usize, Rect, &TextMetrics) -> Vec<Primitive> + 'static,
    ) -> Self {
        Self {
            item_count,
            scroll,
            item_height: ItemHeight::Dynamic(Rc::new(item_height)),
            overscan: 1,
            vertical_padding: 0.0,
            min_one_row: false,
            content_width: None,
            paint_before_items: None,
            paint_item: Rc::new(paint_item),
        }
    }

    pub fn overscan(mut self, overscan: usize) -> Self {
        self.overscan = overscan;
        self
    }

    pub fn vertical_padding(mut self, padding: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("VirtualList.vertical_padding", padding)?;
        self.vertical_padding = padding;
        Ok(self)
    }

    pub fn min_one_row(mut self, min_one_row: bool) -> Self {
        self.min_one_row = min_one_row;
        self
    }

    pub fn content_width(
        mut self,
        width: impl Fn(BoxConstraints, &TextMetrics) -> f32 + 'static,
    ) -> Self {
        self.content_width = Some(Rc::new(width));
        self
    }

    pub fn paint_before_items(
        mut self,
        callback: impl Fn(Rect, &TextMetrics) -> Vec<Primitive> + 'static,
    ) -> Self {
        self.paint_before_items = Some(Rc::new(callback));
        self
    }

    pub fn resolved_item_height(&self, metrics: &TextMetrics) -> f32 {
        match &self.item_height {
            ItemHeight::Fixed(h) => *h,
            ItemHeight::Dynamic(f) => {
                let h = f(metrics);
                if h.is_finite() && h >= 0.0 { h } else { 0.0 }
            }
        }
    }

    pub fn visible_range(&self, metrics: &TextMetrics) -> Range<usize> {
        if self.item_count == 0 {
            return 0..0;
        }
        let row_h = self.resolved_item_height(metrics);
        let scroll_metrics = self.scroll.metrics();
        if scroll_metrics.viewport_extent() > 0.0 && row_h > 0.0 {
            let offset = scroll_metrics.offset();
            let vis_end = offset + scroll_metrics.viewport_extent();
            let raw_start = ((offset - self.vertical_padding) / row_h).floor().max(0.0) as usize;
            let start = raw_start.saturating_sub(self.overscan);
            let raw_end = ((vis_end - self.vertical_padding) / row_h).ceil().max(0.0) as usize + 1;
            let end = raw_end.saturating_add(self.overscan).min(self.item_count);
            start.min(self.item_count)..end
        } else {
            0..self.item_count
        }
    }
}

impl Component for VirtualList {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::leaf(self.clone())
    }
}

impl PrimitiveLeaf for VirtualList {
    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        let width = self.content_width.as_ref().map_or_else(
            || {
                if constraints.max.width.is_finite() {
                    constraints.max.width
                } else {
                    0.0
                }
            },
            |f| f(constraints, metrics),
        );
        let rows = if self.min_one_row {
            self.item_count.max(1)
        } else {
            self.item_count
        };
        let row_h = self.resolved_item_height(metrics);
        let height = rows as f32 * row_h + self.vertical_padding * 2.0;
        constraints.constrain(Size::new(width, height))
    }

    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        let size = rect.size();
        if !size.is_valid() || size.width <= 0.0 || size.height <= 0.0 {
            return Vec::new();
        }
        let row_h = self.resolved_item_height(metrics);
        let range = self.visible_range(metrics);
        let mut prims = Vec::with_capacity(range.len().saturating_mul(2) + 1);
        if let Some(before) = &self.paint_before_items {
            prims.extend(before(rect, metrics));
        }
        for index in range {
            let row_y = rect.min.y + self.vertical_padding + index as f32 * row_h;
            let row_rect =
                Rect::from_min_size(Point::new(rect.min.x, row_y), Size::new(size.width, row_h));
            prims.extend((self.paint_item)(index, row_rect, metrics));
        }
        prims
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Color;
    use crate::widgets::ScrollView;
    use std::cell::RefCell;
    use std::time::Instant;

    #[test]
    fn virtual_list_slices_large_dataset_to_visible_window_and_updates_on_scroll() {
        let painted_indices: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
        let log = painted_indices.clone();
        let scroll = ScrollController::new();
        let scroll_for_list = scroll.clone();

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 100, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let log = log.clone();
            let list = VirtualList::new(
                10_000,
                scroll_for_list.clone(),
                20.0,
                move |idx, rect, _| {
                    log.borrow_mut().push(idx);
                    vec![Primitive::Quad {
                        rect,
                        color: Color::WHITE,
                        corner_radius: 0.0,
                    }]
                },
            )
            .unwrap()
            .overscan(1);
            crate::view! {
                ScrollView::new().controller(scroll_for_list.clone()) => {
                    list;
                }
            }
        });

        runtime.update(Instant::now());
        let first_pass = painted_indices.borrow().clone();
        // Viewport is 100dp with 20dp rows -> 5 visible rows + overscan -> far fewer than 10,000.
        assert!(
            first_pass.len() <= 10,
            "got {} painted rows",
            first_pass.len()
        );
        assert_eq!(first_pass.first().copied(), Some(0));

        painted_indices.borrow_mut().clear();
        assert!(scroll.jump_to(2000.0));
        runtime.update(Instant::now());
        let scrolled = painted_indices.borrow().clone();
        assert!(scrolled.len() <= 10);
        assert!(scrolled.contains(&100));
        assert!(!scrolled.contains(&0));
    }
}
