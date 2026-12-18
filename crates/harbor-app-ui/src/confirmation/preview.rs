use std::sync::Arc;

#[cfg(test)]
use harbor_widget::layout::Point;
use harbor_widget::layout::{BoxConstraints, Rect, Size};
use harbor_widget::scene::primitive::{Color, Primitive};
#[cfg(test)]
use harbor_widget::text::wrap_lines_to_width;
use harbor_widget::text::{TextMetrics, WrappedLineRow};
use harbor_widget::view::{BuildCx, Component, PrimitiveLeaf, View};
use harbor_widget::{LineNumberedTextView, ScrollController};

/// One visual row inside the in-window confirmation preview.
#[cfg_attr(not(test), allow(dead_code))]
pub type PreviewRow = WrappedLineRow;

#[cfg(test)]
pub(crate) fn wrap_escaped_lines_to_width(
    escaped_lines: &[String],
    max_width: f32,
    char_width: impl FnMut(char) -> f32,
) -> Vec<PreviewRow> {
    wrap_lines_to_width(escaped_lines, max_width, char_width)
}

/// Scrollable confirmation preview content backed by [`LineNumberedTextView`].
#[derive(Clone)]
pub struct PreviewContent {
    inner: LineNumberedTextView,
}

impl PreviewContent {
    pub fn new(
        escaped_lines: Arc<Vec<String>>,
        scroll: ScrollController,
        text_color: Color,
        gutter_color: Color,
        gutter_divider: Color,
        row_tint: Color,
    ) -> Self {
        Self {
            inner: LineNumberedTextView::new(
                escaped_lines,
                scroll,
                text_color,
                gutter_color,
                gutter_divider,
                row_tint,
            ),
        }
    }

    pub fn row_height(metrics: &TextMetrics) -> f32 {
        LineNumberedTextView::row_height(metrics)
    }
}

impl Component for PreviewContent {
    fn build(&self, _cx: &mut BuildCx) -> View {
        View::leaf(self.clone())
    }
}

impl PrimitiveLeaf for PreviewContent {
    fn prepare_text_geometry(&self, metrics: &TextMetrics, advance: &mut dyn FnMut(char) -> f32) {
        self.inner.prepare_text_geometry(metrics, advance);
    }

    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        self.inner.intrinsic_size(constraints, metrics)
    }

    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        self.inner.paint_primitives(rect, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_terminal::safe_preview_line;
    use harbor_widget::runtime::DEFAULT_TEXT_METRICS;

    #[test]
    fn preview_content_paints_gutter_divider_alternating_row_tint_and_line_numbers() {
        let escaped: Arc<Vec<String>> = Arc::new(
            ["first", "abcdefghij1234567890", "third"]
                .into_iter()
                .map(safe_preview_line)
                .collect(),
        );
        let scroll = ScrollController::new();
        let tint = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.04,
        };
        let gutter = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.55,
        };
        let divider = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.12,
        };
        let content = PreviewContent::new(escaped, scroll, Color::WHITE, gutter, divider, tint);
        let metrics = DEFAULT_TEXT_METRICS;
        // Gutter = 10 + 2*10 + 10 = 40; text_left = 50; scrollbar = 14 -> 10 cols at width = 164.
        let size = content.intrinsic_size(BoxConstraints::loose(Size::new(164.0, 500.0)), &metrics);
        let rect = Rect::from_min_size(Point::ZERO, size);
        let prims = content.paint_primitives(rect, &metrics);

        let row_tints: Vec<_> = prims
            .iter()
            .filter(|p| matches!(p, Primitive::Quad { color, .. } if *color == tint))
            .collect();
        // 4 visual rows (0: "first", 1: "abcdefghij", 2: "1234567890" [cont], 3: "third")
        // Odd visual rows are indices 1 and 3 -> 2 alternating row tints.
        assert_eq!(row_tints.len(), 2);

        let gutter_nums: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, color, .. } if *color == gutter => Some(text.as_ref()),
                _ => None,
            })
            .collect();
        // Continuation row (visual row 2) has no line number; line 3 stays "3".
        assert_eq!(gutter_nums, vec!["1", "2", "3"]);

        let body_texts: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, color, .. } if *color == Color::WHITE => {
                    Some(text.as_ref())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            body_texts,
            vec!["first", "abcdefghij", "1234567890", "third"]
        );
    }

    #[test]
    fn preview_content_wraps_proportional_ascii_and_cjk_by_measured_width() {
        let escaped: Arc<Vec<String>> = Arc::new(
            ["x".repeat(100), "你".repeat(50)]
                .into_iter()
                .map(|line| safe_preview_line(&line))
                .collect(),
        );
        let content = PreviewContent::new(
            escaped,
            ScrollController::new(),
            Color::WHITE,
            Color::WHITE,
            Color::WHITE,
            Color::TRANSPARENT,
        );
        let metrics = TextMetrics {
            cell_width: 11.0,
            ..DEFAULT_TEXT_METRICS
        };
        content.prepare_text_geometry(&metrics, &mut |ch| match ch {
            '0'..='9' => 6.5,
            'x' => 5.5,
            '你' => 12.0,
            _ => 11.0,
        });

        // Gutter = 10 + 2*6.5 + 10 = 33; text_left_gap = 10; scrollbar = 14 -> available = 493.0.
        let size = content.intrinsic_size(BoxConstraints::loose(Size::new(550.0, 500.0)), &metrics);
        let prims = content.paint_primitives(Rect::from_min_size(Point::ZERO, size), &metrics);
        let body_texts: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, origin, .. } if origin.x > 40.0 => Some(text.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(
            body_texts,
            vec![
                "x".repeat(89),
                "x".repeat(11),
                "你".repeat(41),
                "你".repeat(9),
            ]
        );
    }

    #[test]
    fn wrap_escaped_lines_to_width_keeps_combining_marks_and_oversized_glyphs() {
        let lines = ["a\u{0301}b".to_owned(), "Wx".to_owned()];
        let combining = wrap_escaped_lines_to_width(&lines[..1], 10.0, |ch| match ch {
            '\u{0301}' => 0.0,
            _ => 10.0,
        });
        assert_eq!(
            combining,
            vec![
                PreviewRow {
                    line_number: Some(1),
                    text: "a\u{0301}".into(),
                },
                PreviewRow {
                    line_number: None,
                    text: "b".into(),
                },
            ]
        );

        let oversized = wrap_escaped_lines_to_width(&lines[1..], 10.0, |ch| match ch {
            'W' => 15.0,
            _ => 5.0,
        });
        assert_eq!(
            oversized,
            vec![
                PreviewRow {
                    line_number: Some(1),
                    text: "W".into(),
                },
                PreviewRow {
                    line_number: None,
                    text: "x".into(),
                },
            ]
        );
    }

    #[test]
    fn prepare_text_geometry_invalidates_wrap_cache_and_aligns_gutter_with_digit_width() {
        let escaped: Arc<Vec<String>> = Arc::new(
            (1..=10)
                .map(|i| {
                    if i == 1 {
                        "x".repeat(20)
                    } else {
                        format!("line {i}")
                    }
                })
                .collect(),
        );
        let gutter = Color {
            r: 0.7,
            g: 0.8,
            b: 0.9,
            a: 1.0,
        };
        let divider = Color {
            r: 0.2,
            g: 0.2,
            b: 0.2,
            a: 1.0,
        };
        let content = PreviewContent::new(
            escaped,
            ScrollController::new(),
            Color::WHITE,
            gutter,
            divider,
            Color::TRANSPARENT,
        );
        let metrics = TextMetrics {
            cell_width: 11.0,
            ..DEFAULT_TEXT_METRICS
        };

        // First pass: digit width = 6.5 -> gutter_w = 33.0; available = 164 - 33 - 10 - 14 = 107.0.
        content.prepare_text_geometry(&metrics, &mut |ch| match ch {
            '0'..='9' => 6.5,
            'x' => 5.5,
            _ => 6.0,
        });
        let size = content.intrinsic_size(BoxConstraints::loose(Size::new(164.0, 500.0)), &metrics);
        let prims = content.paint_primitives(Rect::from_min_size(Point::ZERO, size), &metrics);

        let divider_x = prims
            .iter()
            .find_map(|p| match p {
                Primitive::Quad { rect, color, .. } if *color == divider => Some(rect.min.x),
                _ => None,
            })
            .unwrap();
        assert_eq!(divider_x, 33.0);

        let gutter_origins: Vec<(&str, f32)> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text {
                    text,
                    origin,
                    color,
                } if *color == gutter => Some((text.as_ref(), origin.x)),
                _ => None,
            })
            .collect();
        assert_eq!(gutter_origins[0], ("1", 33.0 - 10.0 - 6.5));
        assert_eq!(gutter_origins[9], ("10", 33.0 - 10.0 - 13.0));

        let first_pass_x_rows: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, color, .. }
                    if *color == Color::WHITE && text.starts_with('x') =>
                {
                    Some(text.as_ref())
                }
                _ => None,
            })
            .collect();
        assert_eq!(first_pass_x_rows, vec!["x".repeat(19), "x".to_owned()]);

        // Re-prepare with wider glyphs: cache must invalidate and wrap into 2 rows of 9/9/2.
        content.prepare_text_geometry(&metrics, &mut |ch| match ch {
            '0'..='9' => 8.0,
            'x' => 11.0,
            _ => 8.0,
        });
        let size = content.intrinsic_size(BoxConstraints::loose(Size::new(164.0, 500.0)), &metrics);
        let prims = content.paint_primitives(Rect::from_min_size(Point::ZERO, size), &metrics);
        let second_pass_x_rows: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, color, .. }
                    if *color == Color::WHITE && text.starts_with('x') =>
                {
                    Some(text.as_ref())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            second_pass_x_rows,
            vec!["x".repeat(9), "x".repeat(9), "x".repeat(2)]
        );
    }
}
