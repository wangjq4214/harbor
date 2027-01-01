use std::sync::Mutex;

use harbor_terminal::render::{TerminalRenderPipeline, VisibleSelection};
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
    let diff = state.evaluate_diff(renderer, target, std::time::Instant::now())?;
    let &(_, ref projection, _) = state.projection.as_ref()?;
    let viewport = diff.viewport;
    let blink_changed = diff.blink_changed;
    let update_changed = diff.update_changed;
    let next_visible_selection = projection
        .selection
        .and_then(|bounds| VisibleSelection::from_snapshot(&projection.snapshot, bounds));
    let selection_changed = next_visible_selection != state.last_visible_selection;
    let overlay_active = diff.has_overlay || state.last_had_overlay;
    if !update_changed
        && !diff.grid_changed
        && !diff.viewport_changed
        && !diff.scale_changed
        && !blink_changed
        && !diff.focused_changed
        && !state.dirty
        && !state.aux_dirty
        && !renderer.has_pending_decoration_update()
    {
        return None;
    }
    if diff.grid_changed
        || diff.viewport_changed
        || diff.scale_changed
        || diff.focused_changed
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

#[cfg(test)]
mod tests {
    use super::super::remote::projection_has_overlay;

    #[test]
    fn sticky_prompt_counts_as_overlay_for_damage_and_draw() {
        let mut term = harbor_terminal::Terminal::new_headless(6, 30);
        term.put_str("\x1b]133;A\x07$ \x1b]133;B\x07long-cmd\r\n\x1b]133;C\x07");
        for i in 0..12 {
            term.put_str(&format!("out-{i}\r\n"));
        }
        term.put_str("\x1b]133;D;0\x07");
        let now = std::time::Instant::now();
        let initial = term.read_update(now);
        assert!(initial.sticky_prompt.is_none());
        assert!(!projection_has_overlay(initial.projection()));

        term.command_scroll_up(6);
        let scrolled = term.read_update(now);
        assert!(scrolled.sticky_prompt.is_some());
        assert!(projection_has_overlay(scrolled.projection()));
    }
}
