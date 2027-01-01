//! Renderer-independent scrollbar hit testing shared by pointer input and the GPU layer.
use crate::layout::RenderViewport;
use crate::model::TerminalSnapshot;
use crate::types::{CommandMarkKind, ScrollbarCommandMark};
use harbor_config::{SCROLLBAR_MARGIN, SCROLLBAR_MIN_THUMB_HEIGHT, SCROLLBAR_WIDTH};

pub(crate) const SCROLLBAR_MARK_HEIGHT: f32 = 3.0;
pub(crate) const SCROLLBAR_MARK_HIT_HALF_HEIGHT: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollbarHit {
    None,
    Thumb { grab_offset: f32 },
    CommandMark { command_id: u64 },
    TrackBefore,
    TrackAfter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollbarMetrics {
    pub is_alt: bool,
    pub rows: usize,
    pub scroll_count: usize,
    pub view_offset: usize,
    pub history_start: u64,
}

impl ScrollbarMetrics {
    pub(crate) fn from_snapshot(snap: &TerminalSnapshot) -> Self {
        Self {
            is_alt: snap.is_alt,
            rows: snap.rows,
            scroll_count: snap.scroll_count,
            view_offset: snap.view_offset,
            history_start: snap.history_start,
        }
    }

    pub(crate) fn from_screen(screen: &crate::screen::Screen) -> Self {
        Self {
            is_alt: screen.is_alt(),
            rows: screen.rows(),
            scroll_count: screen.scroll_count(),
            view_offset: screen.view_offset(),
            history_start: screen.history_start(),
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
        let scale = viewport.effective_scale_factor();
        let total_rows = metrics.rows + metrics.scroll_count;
        let thumb_height = ((metrics.rows as f32 / total_rows as f32) * track_height)
            .max(SCROLLBAR_MIN_THUMB_HEIGHT * scale)
            .min(track_height);
        let scroll_fraction =
            (1.0 - (metrics.view_offset as f32 / metrics.scroll_count as f32)).clamp(0.0, 1.0);
        let thumb_top = track_top + scroll_fraction * (track_height - thumb_height);
        let right = origin_x + alloc_w - SCROLLBAR_MARGIN * scale;
        Some(Self {
            track_top,
            thumb_height,
            track_bottom,
            thumb_rect: [
                right - SCROLLBAR_WIDTH * scale,
                thumb_top,
                right,
                thumb_top + thumb_height,
            ],
        })
    }
}

/// Returns the physical right edge available for right-aligned terminal overlays
/// without overlapping the visible scrollbar track.
#[cfg(feature = "render-pipeline")]
pub(crate) fn content_right_edge_for_overlays(
    scrollbar_visible: bool,
    viewport: &RenderViewport,
) -> f32 {
    let base_right =
        viewport.allocation_origin.0 + viewport.allocation_size.0 as f32 - viewport.padding;
    if !scrollbar_visible {
        return base_right;
    }
    let scale = viewport.effective_scale_factor();
    let sb_left = viewport.allocation_origin.0 + viewport.allocation_size.0 as f32
        - (SCROLLBAR_MARGIN + SCROLLBAR_WIDTH) * scale;
    base_right.min(sb_left - 4.0 * scale)
}

pub(crate) fn compute_mark_rect_metrics(
    metrics: ScrollbarMetrics,
    viewport: &RenderViewport,
    generation: u64,
) -> Option<[f32; 4]> {
    let geometry = ScrollbarGeometry::compute(metrics, viewport)?;
    let total_rows = metrics.rows + metrics.scroll_count;
    if total_rows == 0 || generation < metrics.history_start {
        return None;
    }
    let row_index = usize::try_from(generation - metrics.history_start)
        .ok()?
        .min(total_rows.saturating_sub(1));
    let track_height = geometry.track_bottom - geometry.track_top;
    let scale = viewport.effective_scale_factor();
    let mark_height = (SCROLLBAR_MARK_HEIGHT * scale).min(track_height);
    let center_y = geometry.track_top
        + ((row_index as f32 + 0.5) / total_rows as f32).clamp(0.0, 1.0) * track_height;
    let top = (center_y - mark_height * 0.5)
        .clamp(geometry.track_top, geometry.track_bottom - mark_height);
    Some([
        geometry.thumb_rect[0],
        top,
        geometry.thumb_rect[2],
        top + mark_height,
    ])
}

pub(crate) fn hit_test_metrics_with_marks(
    metrics: ScrollbarMetrics,
    viewport: &RenderViewport,
    marks: &[(u64, ScrollbarCommandMark)],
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
    if point.1 >= top && point.1 <= bottom {
        return ScrollbarHit::Thumb {
            grab_offset: (point.1 - top).clamp(0.0, bottom - top),
        };
    }

    let mut best: Option<(bool, f32, usize, u64)> = None;
    for (idx, &(command_id, mark)) in marks.iter().enumerate() {
        let Some(rect) = compute_mark_rect_metrics(metrics, viewport, mark.generation) else {
            continue;
        };
        let center_y = (rect[1] + rect[3]) * 0.5;
        let dy = (point.1 - center_y).abs();
        let half_hit = (SCROLLBAR_MARK_HIT_HALF_HEIGHT * viewport.effective_scale_factor())
            .max((rect[3] - rect[1]) * 0.5);
        if dy > half_hit {
            continue;
        }
        let is_fail = mark.kind == CommandMarkKind::Fail;
        let replace = match best {
            None => true,
            Some((best_fail, best_dy, best_idx, _)) => {
                (is_fail && !best_fail)
                    || (is_fail == best_fail
                        && match dy.total_cmp(&best_dy) {
                            std::cmp::Ordering::Less => true,
                            std::cmp::Ordering::Equal => idx > best_idx,
                            std::cmp::Ordering::Greater => false,
                        })
            }
        };
        if replace {
            best = Some((is_fail, dy, idx, command_id));
        }
    }
    if let Some((_, _, _, command_id)) = best {
        return ScrollbarHit::CommandMark { command_id };
    }

    if point.1 < top {
        ScrollbarHit::TrackBefore
    } else {
        ScrollbarHit::TrackAfter
    }
}

#[cfg(test)]
pub(crate) fn hit_test_metrics(
    metrics: ScrollbarMetrics,
    viewport: &RenderViewport,
    point: (f32, f32),
) -> ScrollbarHit {
    hit_test_metrics_with_marks(metrics, viewport, &[], point)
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

/// Returns whether `position` (in logical UI coordinates) hits the scrollbar thumb.
pub fn is_scrollbar_thumb_hit(
    snapshot: &TerminalSnapshot,
    viewport: &RenderViewport,
    input_scale: f32,
    position: (f32, f32),
) -> bool {
    let scale = input_scale.max(0.001);
    let physical = (position.0 * scale, position.1 * scale);
    matches!(
        hit_test_metrics_with_marks(
            ScrollbarMetrics::from_snapshot(snapshot),
            viewport,
            &[],
            physical,
        ),
        ScrollbarHit::Thumb { .. }
    )
}

#[cfg(any(test, feature = "render-pipeline"))]
pub fn compute_thumb_rect(snap: &TerminalSnapshot, viewport: &RenderViewport) -> Option<[f32; 4]> {
    ScrollbarGeometry::compute(ScrollbarMetrics::from_snapshot(snap), viewport)
        .map(|geometry| geometry.thumb_rect)
}

#[cfg(feature = "render-pipeline")]
pub(crate) fn compute_mark_rect(
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    generation: u64,
) -> Option<[f32; 4]> {
    compute_mark_rect_metrics(ScrollbarMetrics::from_snapshot(snap), viewport, generation)
}
