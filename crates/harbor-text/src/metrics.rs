/// Backend-neutral primary font measurements.
///
/// Carries the essential metrics derived from the primary face for terminal
/// cell sizing, without any font-parser-specific types.
#[derive(Clone, Copy, Debug)]
pub struct FontMetrics {
    /// Cell width in pixels (advance of 'M' glyph).
    pub cell_width: f32,
    /// Line height in pixels.
    pub line_height: f32,
    /// Ascent from baseline to top of line.
    pub ascent: f32,
    /// Descent from baseline to bottom of line (positive value).
    pub descent: f32,
    /// Extra spacing between lines.
    pub line_gap: f32,
}

/// Fixed measurements used to map window pixels to terminal cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub cell_width: f32,
    pub line_height: f32,
    pub ascent: f32,
    /// Distance from cell top to underline top edge (px).
    pub underline_position: f32,
    pub underline_thickness: f32,
    /// Distance from cell top to strikethrough center (px).
    pub strikethrough_position: f32,
    pub strikethrough_thickness: f32,
}

impl FontMetrics {
    /// Construct metrics after validating the dimensions used for layout.
    pub fn new(
        cell_width: f32,
        line_height: f32,
        ascent: f32,
        descent: f32,
        line_gap: f32,
    ) -> Option<Self> {
        let valid_positive = |value: f32| value.is_finite() && value > 0.0;
        let valid_non_negative = |value: f32| value.is_finite() && value >= 0.0;
        let valid_finite = |value: f32| value.is_finite();
        (valid_positive(cell_width)
            && valid_positive(line_height)
            && valid_positive(ascent)
            && valid_non_negative(descent)
            && valid_finite(line_gap))
        .then_some(Self {
            cell_width,
            line_height,
            ascent,
            descent,
            line_gap,
        })
    }
}

impl TextMetrics {
    /// Construct from backend-neutral font metrics.
    pub fn from_font_metrics(fm: FontMetrics) -> Self {
        let d = fm.descent;
        let underline_position = fm.line_height - d + 1.0;
        let strikethrough_position = (fm.line_height - d) * 0.45;

        Self {
            cell_width: fm.cell_width,
            line_height: fm.line_height,
            ascent: fm.ascent,
            underline_position,
            underline_thickness: 1.5,
            strikethrough_position,
            strikethrough_thickness: 1.5,
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_reject_invalid_dimensions_at_construction() {
        assert!(FontMetrics::new(0.0, 16.0, 14.0, 2.0, 0.0).is_none());
        assert!(FontMetrics::new(8.0, f32::NAN, 14.0, 2.0, 0.0).is_none());
        assert!(FontMetrics::new(8.0, 16.0, 14.0, 2.0, -1.0).is_some());
    }

    #[test]
    fn should_be_usable_with_from_font_metrics() {
        let fm = FontMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            descent: 4.0,
            line_gap: 2.0,
        };
        let tm = TextMetrics::from_font_metrics(fm);
        assert_eq!(tm.cell_width, 10.0);
        assert_eq!(tm.line_height, 20.0);
        assert_eq!(tm.ascent, 16.0);
        // underline_position = line_height - descent + 1.0 = 20.0 - 4.0 + 1.0 = 17.0
        assert_eq!(tm.underline_position, 17.0);
        // strikethrough_position = (line_height - descent) * 0.45 = 16.0 * 0.45 = 7.2
        assert_eq!(tm.strikethrough_position, 7.2);
    }
}
