use std::sync::Mutex;

use harbor_terminal::TerminalSize;
use harbor_terminal::render::{RenderViewport, TerminalRenderPipeline, VisibleSelection};
use harbor_widget::ext::{ExternalDrawContext, ScissorRect};

use super::remote::RemoteTerminalHandle;
use super::render_target_from_context;

pub(super) fn compute_remote_damage(
    handle: &RemoteTerminalHandle,
    renderer: &Mutex<Option<TerminalRenderPipeline>>,
    context: &ExternalDrawContext,
) -> Option<ScissorRect> {
    let full = context.scissor_rect();
    if full.is_empty() {
        return None;
    }
    let target = render_target_from_context(context);
    let Ok(renderer_guard) = renderer.try_lock() else {
        return Some(full);
    };
    let renderer = renderer_guard.as_ref()?;
    let Ok(state) = handle.state.try_lock() else {
        return Some(full);
    };
    let &(update_id, ref projection, _) = state.projection.as_ref()?;
    let blink_visible = state.blink_visible_at(std::time::Instant::now());
    let metrics = *renderer.metrics();
    let viewport = RenderViewport::from_target(target, &metrics);
    let grid_changed = renderer.grid_size()
        != (TerminalSize {
            rows: projection.snapshot.rows,
            cols: projection.snapshot.cols,
        });
    let viewport_changed = state.last_viewport != Some((viewport, target.scale_factor));
    let scale_changed = renderer.raster_scale() != target.scale_factor;
    let blink_changed = state.last_blink_visible != Some(blink_visible);
    let focused_changed = state.last_focused != Some(state.focused);
    let update_changed = state.last_prepared_update_id != Some(update_id);
    let next_visible_selection = projection
        .selection
        .and_then(|bounds| VisibleSelection::from_snapshot(&projection.snapshot, bounds));
    let selection_changed = next_visible_selection != state.last_visible_selection;
    let has_overlay = projection.preedit.is_some() || !projection.image_placements.is_empty();
    let overlay_active = has_overlay || state.last_had_overlay;
    if !update_changed
        && !grid_changed
        && !viewport_changed
        && !scale_changed
        && !blink_changed
        && !focused_changed
        && !state.dirty
        && !state.aux_dirty
        && !renderer.has_pending_decoration_update()
    {
        return None;
    }
    if grid_changed
        || viewport_changed
        || scale_changed
        || focused_changed
        || state.aux_dirty
        || state.unprepared_updates > 1
        || renderer.has_pending_decoration_update()
        || overlay_active
        || (state.dirty && !update_changed)
    {
        return Some(full);
    }
    let mut dirty_box: Option<ScissorRect> = None;
    let mut expand_row = |row: usize, start_col: usize, end_col: usize| {
        let x0 = (target.allocation_origin.0
            + viewport.padding
            + start_col as f32 * viewport.cell_width)
            .floor()
            .max(0.0) as u32;
        let y0 = (target.allocation_origin.1 + viewport.padding + row as f32 * viewport.line_height)
            .floor()
            .max(0.0) as u32;
        let x1 = (target.allocation_origin.0
            + viewport.padding
            + end_col.max(start_col + 1) as f32 * viewport.cell_width)
            .ceil()
            .max(0.0) as u32;
        let y1 = (target.allocation_origin.1
            + viewport.padding
            + (row + 1) as f32 * viewport.line_height)
            .ceil()
            .max(0.0) as u32;
        let rect =
            ScissorRect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)).intersect(&full);
        if !rect.is_empty() {
            dirty_box = Some(match dirty_box {
                Some(prev) => prev.union(&rect),
                None => rect,
            });
        }
    };
    let max_row = projection.snapshot.rows.saturating_sub(1);
    let max_col = projection.snapshot.cols.saturating_sub(1);
    let cursor = (
        projection.snapshot.cursor_x.min(max_col),
        projection.snapshot.cursor_y.min(max_row),
    );
    let cursor_moved = state.last_cursor != Some(cursor);
    if blink_changed || cursor_moved {
        expand_row(cursor.1, cursor.0, cursor.0 + 1);
        if let Some((old_cx, old_cy)) = state.last_cursor
            && (old_cx, old_cy) != cursor
        {
            let ox = old_cx.min(max_col);
            let oy = old_cy.min(max_row);
            expand_row(oy, ox, ox + 1);
        }
    }
    if update_changed {
        match &projection.damage {
            harbor_terminal::UpdateDamage::Ranges(ranges) => {
                for r in ranges {
                    if r.start_col < r.end_col {
                        expand_row(r.row, r.start_col, r.end_col);
                    }
                }
            }
            harbor_terminal::UpdateDamage::FullUpload => return Some(full),
        }
    }
    if selection_changed {
        let mut sel_ranges = Vec::new();
        VisibleSelection::push_delta_dirty_ranges(
            state.last_visible_selection,
            next_visible_selection,
            projection.snapshot.rows,
            projection.snapshot.cols,
            &mut sel_ranges,
        );
        for r in sel_ranges {
            if r.start_col < r.end_col {
                expand_row(r.row, r.start_col, r.end_col);
            }
        }
    }
    dirty_box
}
