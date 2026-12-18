use crate::layout::{BoxConstraints, Point, Rect, Size};
use crate::scene::primitive::{Color, Primitive};
use crate::text::{GlyphAdvanceTable, TextMetrics, WrappedLineRow, wrap_lines_to_width};
use crate::view::{BuildCx, Component, PrimitiveLeaf, View};
use crate::widgets::{ScrollController, VirtualList};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

const OUTER_VERTICAL_PADDING: f32 = 2.0;
const ROW_VERTICAL_PADDING: f32 = 2.0;
const GUTTER_LEFT_PADDING: f32 = 10.0;
const GUTTER_RIGHT_PADDING: f32 = 10.0;
const TEXT_LEFT_GAP: f32 = 10.0;
const SCROLLBAR_RESERVED: f32 = 14.0;
const DEFAULT_WRAP_COLUMNS: usize = 60;

type WrapCache = Rc<RefCell<Option<(u32, u32, Vec<WrappedLineRow>)>>>;

/// Scrollable, virtualized text view built on [`VirtualList`] with measured-advance
/// soft-wrapping, a right-aligned line-number gutter, optional gutter divider,
/// and alternating row tinting.
#[derive(Clone)]
pub struct LineNumberedTextView {
    lines: Arc<Vec<String>>,
    scroll: ScrollController,
    row_tint: Color,
    gutter_color: Color,
    text_color: Color,
    gutter_divider: Color,
    advances: Rc<RefCell<Option<GlyphAdvanceTable>>>,
    cache: WrapCache,
}

impl LineNumberedTextView {
    pub fn new(
        lines: Arc<Vec<String>>,
        scroll: ScrollController,
        text_color: Color,
        gutter_color: Color,
        gutter_divider: Color,
        row_tint: Color,
    ) -> Self {
        Self {
            lines,
            scroll,
            row_tint,
            gutter_color,
            text_color,
            gutter_divider,
            advances: Rc::new(RefCell::new(None)),
            cache: Rc::new(RefCell::new(None)),
        }
    }

    pub fn row_height(metrics: &TextMetrics) -> f32 {
        metrics.line_height + ROW_VERTICAL_PADDING * 2.0
    }

    fn fallback_width(metrics: &TextMetrics) -> f32 {
        if metrics.cell_width.is_finite() && metrics.cell_width > 0.0 {
            metrics.cell_width
        } else {
            1.0
        }
    }

    fn gutter_digits(&self) -> usize {
        let count = self.lines.len().max(1);
        ((count.ilog10() as usize) + 1).max(2)
    }

    fn digit_width(&self, metrics: &TextMetrics) -> f32 {
        self.advances.borrow().as_ref().map_or_else(
            || Self::fallback_width(metrics),
            GlyphAdvanceTable::max_digit_width,
        )
    }

    fn gutter_width(&self, metrics: &TextMetrics) -> f32 {
        GUTTER_LEFT_PADDING
            + self.gutter_digits() as f32 * self.digit_width(metrics)
            + GUTTER_RIGHT_PADDING
    }

    fn text_width(&self, text: &str, metrics: &TextMetrics) -> f32 {
        if let Some(table) = self.advances.borrow().as_ref() {
            table.text_width(text)
        } else {
            text.chars().count() as f32 * Self::fallback_width(metrics)
        }
    }

    fn available_text_width(&self, width: f32, metrics: &TextMetrics) -> f32 {
        if !width.is_finite() {
            return DEFAULT_WRAP_COLUMNS as f32 * Self::fallback_width(metrics);
        }
        (width - self.gutter_width(metrics) - TEXT_LEFT_GAP - SCROLLBAR_RESERVED).max(0.0)
    }

    fn rows_for_width(
        &self,
        max_text_width: f32,
        metrics: &TextMetrics,
    ) -> std::cell::Ref<'_, Vec<WrappedLineRow>> {
        let max_width = if max_text_width.is_finite() {
            max_text_width.max(0.0)
        } else {
            f32::INFINITY
        };
        let fallback = Self::fallback_width(metrics);
        let width_bits = max_width.to_bits();
        let fallback_bits = fallback.to_bits();
        {
            let mut cache = self.cache.borrow_mut();
            let needs_update = cache.as_ref().is_none_or(|(cached_w, cached_fb, _)| {
                *cached_w != width_bits || *cached_fb != fallback_bits
            });
            if needs_update {
                let advances = self.advances.borrow();
                let rows = match advances.as_ref() {
                    Some(table) => {
                        wrap_lines_to_width(&self.lines, max_width, |ch| table.width_of(ch))
                    }
                    None => wrap_lines_to_width(&self.lines, max_width, |_| fallback),
                };
                *cache = Some((width_bits, fallback_bits, rows));
            }
        }
        std::cell::Ref::map(self.cache.borrow(), |entry| {
            &entry.as_ref().expect("populated wrap cache").2
        })
    }

    fn build_virtual_list(&self, row_count: usize, width: f32) -> VirtualList {
        let this = self.clone();
        let before_self = self.clone();
        let gutter_divider = self.gutter_divider;
        let row_tint = self.row_tint;
        let gutter_color = self.gutter_color;
        let text_color = self.text_color;
        VirtualList::with_metrics_height(
            row_count,
            self.scroll.clone(),
            Self::row_height,
            move |index, row_rect, metrics| {
                let max_text_width = this.available_text_width(row_rect.size().width, metrics);
                let rows = this.rows_for_width(max_text_width, metrics);
                let Some(row) = rows.get(index) else {
                    return Vec::new();
                };
                let gutter_w = this.gutter_width(metrics);
                let text_x = row_rect.min.x + gutter_w + TEXT_LEFT_GAP;
                let mut prims = Vec::with_capacity(3);
                if index % 2 == 1 && row_tint.a > 0.0 {
                    prims.push(Primitive::Quad {
                        rect: row_rect,
                        color: row_tint,
                        corner_radius: 0.0,
                    });
                }
                if let Some(line_number) = row.line_number {
                    let label = line_number.to_string();
                    let label_width = this.text_width(&label, metrics);
                    let num_x = (row_rect.min.x + gutter_w - GUTTER_RIGHT_PADDING - label_width)
                        .max(row_rect.min.x + 2.0);
                    prims.push(Primitive::Text {
                        text: Arc::from(label),
                        origin: Point::new(num_x, row_rect.min.y + ROW_VERTICAL_PADDING),
                        color: gutter_color,
                    });
                }
                if !row.text.is_empty() {
                    prims.push(Primitive::Text {
                        text: Arc::from(row.text.as_str()),
                        origin: Point::new(text_x, row_rect.min.y + ROW_VERTICAL_PADDING),
                        color: text_color,
                    });
                }
                prims
            },
        )
        .overscan(0)
        .vertical_padding(OUTER_VERTICAL_PADDING)
        .expect("valid outer vertical padding")
        .min_one_row(true)
        .content_width(move |_, _| width)
        .paint_before_items(move |rect, metrics| {
            if gutter_divider.a <= 0.0 {
                return Vec::new();
            }
            let gutter_w = before_self.gutter_width(metrics);
            vec![Primitive::Quad {
                rect: Rect::from_min_size(
                    Point::new(rect.min.x + gutter_w, rect.min.y),
                    Size::new(1.0, rect.size().height),
                ),
                color: gutter_divider,
                corner_radius: 0.0,
            }]
        })
    }
}

impl Component for LineNumberedTextView {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::leaf(self.clone())
    }
}

impl PrimitiveLeaf for LineNumberedTextView {
    fn prepare_text_geometry(&self, metrics: &TextMetrics, advance: &mut dyn FnMut(char) -> f32) {
        *self.advances.borrow_mut() = Some(GlyphAdvanceTable::measure(
            &self.lines,
            metrics.cell_width,
            advance,
        ));
        *self.cache.borrow_mut() = None;
    }

    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        let max_text_width = self.available_text_width(constraints.max.width, metrics);
        let rows = self.rows_for_width(max_text_width, metrics);
        let width = if constraints.max.width.is_finite() {
            constraints.max.width
        } else {
            let max_line_width = rows
                .iter()
                .map(|row| self.text_width(&row.text, metrics))
                .fold(0.0f32, f32::max);
            self.gutter_width(metrics) + TEXT_LEFT_GAP + max_line_width + SCROLLBAR_RESERVED
        };
        let list = self.build_virtual_list(rows.len(), width);
        list.intrinsic_size(constraints, metrics)
    }

    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        let size = rect.size();
        if !size.is_valid() || size.width <= 0.0 || size.height <= 0.0 {
            return Vec::new();
        }
        let max_text_width = self.available_text_width(size.width, metrics);
        let rows_len = self.rows_for_width(max_text_width, metrics).len();
        let list = self.build_virtual_list(rows_len, size.width);
        list.paint_primitives(rect, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DEFAULT_TEXT_METRICS;

    #[test]
    fn line_numbered_text_view_wraps_caches_and_paints_gutter_and_divider() {
        let lines = Arc::new(vec!["first".to_owned(), "abcdefghij1234567890".to_owned()]);
        let view = LineNumberedTextView::new(
            lines,
            ScrollController::new(),
            Color::WHITE,
            Color::BLUE,
            Color::RED,
            Color::GREEN,
        );
        let metrics = DEFAULT_TEXT_METRICS;
        let size = view.intrinsic_size(BoxConstraints::loose(Size::new(164.0, 500.0)), &metrics);
        let prims = view.paint_primitives(Rect::from_min_size(Point::ZERO, size), &metrics);

        let gutter_nums: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, color, .. } if *color == Color::BLUE => Some(text.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(gutter_nums, vec!["1", "2"]);
        assert!(prims.iter().any(|p| matches!(
            p,
            Primitive::Quad { color, .. } if *color == Color::RED
        )));

        // Re-prepare with wider glyphs: cache must invalidate and wrap into more rows.
        view.prepare_text_geometry(&metrics, &mut |ch| match ch {
            '0'..='9' => 12.0,
            _ => 12.0,
        });
        let updated = view.intrinsic_size(BoxConstraints::loose(Size::new(164.0, 500.0)), &metrics);
        assert!(updated.height > size.height);
    }
}
