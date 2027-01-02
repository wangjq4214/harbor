//! Pointer drag recognizer and drop-indicator paint overlay for tab reordering and grouping.

use std::time::Instant;

use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource},
    pane::drag::PaneDragController,
    tab_rail::drag::TAB_DRAG_THRESHOLD_DP,
    tab_rail::view::{RailPresentation, TabFocusPolicy, TabUiController},
};
use harbor_widget::ext::Primitive;
use harbor_widget::prelude::*;

pub(super) fn rail_drag_listener(
    controller: TabUiController,
    pane_drag: PaneDragController,
    dispatcher: Dispatcher<AppCommandRequest>,
    accent_color: Color,
    presentation: RailPresentation,
) -> DragRecognizer {
    let press_controller = controller.clone();
    let move_controller = controller.clone();
    let end_controller = controller.clone();
    let cancel_controller = controller.clone();
    let paint_controller = controller;
    DragRecognizer::new()
        .threshold(TAB_DRAG_THRESHOLD_DP)
        .expect("valid tab drag threshold")
        .on_press(move |origin| {
            let state = press_controller.state().read().clone();
            let drag = press_controller.drag();
            if let Some((tab_id, tab_rect, is_ungrouped)) = drag.tab_at_point(origin, &state) {
                let in_close_zone =
                    presentation == RailPresentation::Expanded && origin.x >= tab_rect.max.x - 28.0;
                if !in_close_zone {
                    drag.begin_press(0, tab_id, is_ungrouped, origin);
                    return true;
                }
                return false;
            }
            if let Some((group_id, header_rect)) = drag.group_header_at_point(origin, &state) {
                let in_add_zone = presentation == RailPresentation::Expanded
                    && origin.x >= header_rect.max.x - 28.0;
                if !in_add_zone {
                    drag.begin_group_press(0, group_id, origin);
                    return true;
                }
            }
            false
        })
        .on_move(move |pos| {
            let state = move_controller.state().read().clone();
            let _ = move_controller
                .drag()
                .update_move(0, pos, &state, Instant::now());
        })
        .on_end(move |pos| {
            let state = end_controller.state().read().clone();
            if let Some(cmd) = end_controller
                .drag()
                .finish_release(0, pos, &state, Instant::now())
            {
                dispatcher.dispatch(AppCommandRequest {
                    command: AppCommand::Group(cmd),
                    focus: TabFocusPolicy::PreserveRail,
                    source: CommandSource::Direct,
                });
            }
        })
        .on_cancel(move || {
            cancel_controller.drag().cancel();
        })
        .paint_after_children(move |rect, _metrics| {
            let indicator_y = paint_controller
                .drag()
                .visual()
                .read()
                .and_then(|v| v.indicator_y)
                .or_else(|| pane_drag.visual().read().and_then(|v| v.rail_indicator_y));
            let Some(y) = indicator_y else {
                return Vec::new();
            };
            let min_x = rect.min.x + super::RAIL_CONTENT_INSET;
            let max_x = (rect.max.x - super::RAIL_CONTENT_INSET).max(min_x);
            let min_y = (y - 1.0).max(rect.min.y);
            let max_y = (y + 1.0).min(rect.max.y).max(min_y);
            vec![Primitive::quad(
                Rect {
                    min: Point::new(min_x, min_y),
                    max: Point::new(max_x, max_y),
                },
                accent_color,
                1.0,
            )]
        })
}
