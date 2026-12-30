//! Renderer-independent sticky prompt header geometry and theme colors.

use crate::layout::RenderViewport;
#[cfg(feature = "render-pipeline")]
use harbor_config::Palette;

/// Returns `[left, top, right, bottom]` in physical surface pixels for a sticky
/// prompt header covering `row_count` terminal rows at the top of `viewport`.
pub(crate) fn sticky_header_rect(row_count: usize, viewport: &RenderViewport) -> Option<[f32; 4]> {
    if row_count == 0
        || viewport.allocation_size.0 == 0
        || viewport.allocation_size.1 == 0
        || !viewport.line_height.is_finite()
        || viewport.line_height <= 0.0
        || !viewport.padding.is_finite()
        || !viewport.allocation_origin.0.is_finite()
        || !viewport.allocation_origin.1.is_finite()
    {
        return None;
    }
    let left = viewport.allocation_origin.0;
    let top = viewport.allocation_origin.1;
    let right = left + viewport.allocation_size.0 as f32;
    let raw_bottom = top + viewport.padding + row_count as f32 * viewport.line_height;
    let bottom = raw_bottom
        .round()
        .min(top + viewport.allocation_size.1 as f32);
    if !right.is_finite() || !bottom.is_finite() || right <= left || bottom <= top {
        return None;
    }
    Some([left, top, right, bottom])
}

/// Returns true when a physical surface `point` falls inside the sticky prompt header.
pub(crate) fn hit_test_sticky_header(
    row_count: usize,
    viewport: &RenderViewport,
    point: (f32, f32),
) -> bool {
    let Some([left, top, right, bottom]) = sticky_header_rect(row_count, viewport) else {
        return false;
    };
    point.0.is_finite()
        && point.1.is_finite()
        && point.0 >= left
        && point.0 < right
        && point.1 >= top
        && point.1 < bottom
}

/// Returns a clipped `RenderViewport` whose allocation height fits the sticky prompt header.
#[cfg(feature = "render-pipeline")]
pub(crate) fn sticky_header_viewport(
    row_count: usize,
    viewport: &RenderViewport,
) -> Option<RenderViewport> {
    let [_, top, _, bottom] = sticky_header_rect(row_count, viewport)?;
    let height = (bottom - top).round().max(1.0) as u32;
    let mut clipped = *viewport;
    clipped.allocation_size.1 = height;
    Some(clipped)
}

/// Opaque terminal backing fill derived strictly from the active terminal theme palette.
#[cfg(feature = "render-pipeline")]
pub(crate) fn sticky_backing_tint(palette: Palette) -> [f32; 4] {
    let [r, g, b, _] = palette.background.components();
    [r, g, b, 1.0]
}

/// Subtle 1px bottom separator color blending terminal background (76%) and foreground (24%).
#[cfg(feature = "render-pipeline")]
pub(crate) fn sticky_separator_color(palette: Palette) -> [f32; 4] {
    let bg = palette.background.components();
    let fg = palette.foreground.components();
    [
        bg[0] * 0.76 + fg[0] * 0.24,
        bg[1] * 0.76 + fg[1] * 0.24,
        bg[2] * 0.76 + fg[2] * 0.24,
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "render-pipeline")]
    use harbor_config::Rgba;

    fn sample_viewport() -> RenderViewport {
        RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 8.0,
            scale_factor: 1.0,
            allocation_origin: (12.0, 6.0),
            allocation_size: (400, 300),
            surface_size: (800, 600),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
        }
    }

    #[test]
    fn sticky_rect_hit_test_and_clipped_viewport() {
        let vp = sample_viewport();
        assert_eq!(sticky_header_rect(0, &vp), None);
        assert_eq!(sticky_header_rect(1, &vp), Some([12.0, 6.0, 412.0, 34.0]));
        assert_eq!(sticky_header_rect(2, &vp), Some([12.0, 6.0, 412.0, 54.0]));

        assert!(hit_test_sticky_header(2, &vp, (12.0, 6.0)));
        assert!(hit_test_sticky_header(2, &vp, (411.9, 53.9)));
        assert!(!hit_test_sticky_header(2, &vp, (11.9, 20.0)));
        assert!(!hit_test_sticky_header(2, &vp, (412.0, 20.0)));
        assert!(!hit_test_sticky_header(2, &vp, (100.0, 54.0)));
        assert!(!hit_test_sticky_header(2, &vp, (f32::NAN, 10.0)));

        #[cfg(feature = "render-pipeline")]
        {
            let clipped = sticky_header_viewport(2, &vp).unwrap();
            assert_eq!(clipped.allocation_size, (400, 48));
            assert_eq!(clipped.allocation_origin, vp.allocation_origin);
            assert_eq!(clipped.surface_size, vp.surface_size);
        }

        let mut tiny = vp;
        tiny.allocation_size.1 = 20;
        assert_eq!(sticky_header_rect(2, &tiny), Some([12.0, 6.0, 412.0, 26.0]));
        tiny.allocation_size.1 = 0;
        assert_eq!(sticky_header_rect(1, &tiny), None);
    }

    #[cfg(feature = "render-pipeline")]
    #[test]
    fn sticky_colors_are_opaque_and_follow_terminal_palette() {
        let palette = Palette {
            background: Rgba::new(0.1, 0.2, 0.3, 0.5),
            foreground: Rgba::new(0.9, 0.8, 0.7, 1.0),
            ..Palette::default()
        };
        assert_eq!(sticky_backing_tint(palette), [0.1, 0.2, 0.3, 1.0]);
        let sep = sticky_separator_color(palette);
        assert_eq!(sep[3], 1.0);
        assert!((sep[0] - (0.1 * 0.76 + 0.9 * 0.24)).abs() < 1e-6);
        assert!((sep[1] - (0.2 * 0.76 + 0.8 * 0.24)).abs() < 1e-6);
        assert!((sep[2] - (0.3 * 0.76 + 0.7 * 0.24)).abs() < 1e-6);
    }
}
