//! Renderer-independent scrollbar hit testing shared by pointer input and the GPU layer.
use crate::layout::RenderViewport;
#[cfg(any(test, feature = "render-pipeline"))]
use crate::model::TerminalSnapshot;
use harbor_config::{SCROLLBAR_MARGIN, SCROLLBAR_MIN_THUMB_HEIGHT, SCROLLBAR_WIDTH};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollbarHit {
    None,
    Thumb { grab_offset: f32 },
    TrackBefore,
    TrackAfter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollbarMetrics {
    pub is_alt: bool,
    pub rows: usize,
    pub scroll_count: usize,
    pub view_offset: usize,
}

impl ScrollbarMetrics {
    #[cfg(any(test, feature = "render-pipeline"))]
    pub(crate) fn from_snapshot(snap: &TerminalSnapshot) -> Self {
        Self {
            is_alt: snap.is_alt,
            rows: snap.rows,
            scroll_count: snap.scroll_count,
            view_offset: snap.view_offset,
        }
    }

    pub(crate) fn from_screen(screen: &crate::screen::Screen) -> Self {
        Self {
            is_alt: screen.is_alt(),
            rows: screen.rows(),
            scroll_count: screen.scroll_count(),
            view_offset: screen.view_offset(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ScrollbarGeometry {
    track_top: f32,
    thumb_height: f32,
    track_bottom: f32,
    thumb_rect: [f32; 4],
}

impl ScrollbarGeometry {
    fn compute(metrics: ScrollbarMetrics, viewport: &RenderViewport) -> Option<Self> {
        if metrics.is_alt || metrics.scroll_count == 0 {
            return None;
        }
        let (origin_x, origin_y) = viewport.allocation_origin;
        let alloc_w = viewport.allocation_size.0 as f32;
        let alloc_h = viewport.allocation_size.1 as f32;
        let track_top = origin_y + viewport.padding;
        let track_bottom = origin_y + alloc_h - viewport.padding;
        let track_height = track_bottom - track_top;
        if !track_height.is_finite() || track_height <= 0.0 {
            return None;
        }
        let total_rows = metrics.rows + metrics.scroll_count;
        let thumb_height = ((metrics.rows as f32 / total_rows as f32) * track_height)
            .max(SCROLLBAR_MIN_THUMB_HEIGHT)
            .min(track_height);
        let scroll_fraction =
            (1.0 - (metrics.view_offset as f32 / metrics.scroll_count as f32)).clamp(0.0, 1.0);
        let thumb_top = track_top + scroll_fraction * (track_height - thumb_height);
        let right = origin_x + alloc_w - SCROLLBAR_MARGIN;
        Some(Self {
            track_top,
            thumb_height,
            track_bottom,
            thumb_rect: [
                right - SCROLLBAR_WIDTH,
                thumb_top,
                right,
                thumb_top + thumb_height,
            ],
        })
    }
}

pub(crate) fn hit_test_metrics(
    metrics: ScrollbarMetrics,
    viewport: &RenderViewport,
    point: (f32, f32),
) -> ScrollbarHit {
    let Some(geometry) = ScrollbarGeometry::compute(metrics, viewport) else {
        return ScrollbarHit::None;
    };
    let [left, top, right, bottom] = geometry.thumb_rect;
    if point.0 < left
        || point.0 > right
        || point.1 < geometry.track_top
        || point.1 > geometry.track_bottom
    {
        return ScrollbarHit::None;
    }
    if point.1 < top {
        ScrollbarHit::TrackBefore
    } else if point.1 > bottom {
        ScrollbarHit::TrackAfter
    } else {
        ScrollbarHit::Thumb {
            grab_offset: (point.1 - top).clamp(0.0, bottom - top),
        }
    }
}

#[cfg(test)]
pub fn hit_test(
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    point: (f32, f32),
) -> ScrollbarHit {
    hit_test_metrics(ScrollbarMetrics::from_snapshot(snap), viewport, point)
}

pub(crate) fn offset_for_thumb_metrics(
    metrics: ScrollbarMetrics,
    viewport: &RenderViewport,
    pointer_y: f32,
    grab_offset: f32,
) -> Option<usize> {
    if !pointer_y.is_finite() || !grab_offset.is_finite() {
        return None;
    }
    let geometry = ScrollbarGeometry::compute(metrics, viewport)?;
    let movable = (geometry.track_bottom - geometry.track_top - geometry.thumb_height).max(0.0);
    if movable == 0.0 {
        return Some(0);
    }
    let thumb_top =
        (pointer_y - grab_offset).clamp(geometry.track_top, geometry.track_top + movable);
    let fraction_from_bottom = 1.0 - ((thumb_top - geometry.track_top) / movable);
    Some((fraction_from_bottom * metrics.scroll_count as f32).round() as usize)
}

#[cfg(test)]
pub fn offset_for_thumb(
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    pointer_y: f32,
    grab_offset: f32,
) -> Option<usize> {
    offset_for_thumb_metrics(
        ScrollbarMetrics::from_snapshot(snap),
        viewport,
        pointer_y,
        grab_offset,
    )
}

#[cfg(feature = "render-pipeline")]
pub fn compute_thumb_rect(snap: &TerminalSnapshot, viewport: &RenderViewport) -> Option<[f32; 4]> {
    ScrollbarGeometry::compute(ScrollbarMetrics::from_snapshot(snap), viewport)
        .map(|geometry| geometry.thumb_rect)
}
