//! Client-side pointer drag state for pane rearrangement and cross-tab detach/merge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use harbor_widget::{
    layout::{Point, Rect},
    signal::Signal,
};

use crate::{
    command::PaneCommand,
    tab_manager::{PaneId, RailItem, TabGroupId, TabId},
    tab_view::TabUiState,
};

/// Minimum pointer travel before a pane indicator-bar press starts dragging.
pub const PANE_DRAG_THRESHOLD_DP: f32 = 6.0;

/// Outer fraction of a target pane rect treated as an edge-dock split zone.
pub const PANE_EDGE_ZONE_FRACTION: f32 = 0.25;

/// Cardinal side used when edge-docking a dragged pane beside a target pane.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PaneDockSide {
    Left,
    Right,
    Up,
    Down,
}

/// Resolved drop target for an active pane drag gesture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneDropTarget {
    SwapWithPane {
        target: PaneId,
    },
    DockOnPane {
        target: PaneId,
        side: PaneDockSide,
    },
    DetachToNewTab {
        group_id: Option<TabGroupId>,
        index: Option<usize>,
    },
    MergeIntoTab {
        target_tab: TabId,
    },
}

/// Read-only overlay state subscribed to by workspace pane overlays and `tab_rail`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneDragVisual {
    pub source_pane: PaneId,
    pub pointer_pos: Point,
    pub target: Option<PaneDropTarget>,
    pub preview_rect: Option<Rect>,
    pub rail_indicator_y: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
struct PaneDragSession {
    source_pane: PaneId,
    source_tab: TabId,
    origin: Point,
    active: bool,
    visual: Option<PaneDragVisual>,
}

#[derive(Default)]
struct PaneDragInner {
    pane_rects: HashMap<PaneId, Rect>,
    rail_rect: Option<Rect>,
    session: Option<PaneDragSession>,
}

/// Shared pointer-drag coordinator for pane rearrangement and tab-rail detach/merge.
#[derive(Clone)]
pub struct PaneDragController {
    inner: Arc<Mutex<PaneDragInner>>,
    visual: Signal<Option<PaneDragVisual>>,
    file_drop_pane: Signal<Option<PaneId>>,
}

impl Default for PaneDragController {
    fn default() -> Self {
        Self::new()
    }
}

impl PaneDragController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(PaneDragInner::default())),
            visual: Signal::new(None),
            file_drop_pane: Signal::new(None),
        }
    }

    pub fn visual(&self) -> &Signal<Option<PaneDragVisual>> {
        &self.visual
    }

    pub fn file_drop_pane(&self) -> &Signal<Option<PaneId>> {
        &self.file_drop_pane
    }

    /// Updates the hovered external-file drop target pane, returning `true` if it changed.
    pub fn set_file_drop_pane(&self, pane: Option<PaneId>) -> bool {
        if *self.file_drop_pane.read() == pane {
            return false;
        }
        self.file_drop_pane.set(pane);
        true
    }

    /// Hit-tests a logical-dp point against active-tab pane rects.
    pub fn pane_at_point(&self, point: Point) -> Option<PaneId> {
        let inner = self.inner.lock().ok()?;
        inner
            .pane_rects
            .iter()
            .find_map(|(&pane_id, &rect)| rect.contains(point).then_some(pane_id))
    }

    pub fn set_pane_rect(&self, pane_id: PaneId, rect: Rect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.pane_rects.insert(pane_id, rect);
        }
    }

    /// Returns the most recently observed logical-dp width for `pane_id`, if known.
    pub fn pane_width(&self, pane_id: PaneId) -> Option<f32> {
        let inner = self.inner.lock().ok()?;
        inner
            .pane_rects
            .get(&pane_id)
            .map(|rect| rect.size().width)
            .filter(|w| w.is_finite())
    }

    pub fn set_rail_rect(&self, rect: Rect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.rail_rect = Some(rect);
        }
    }

    pub fn prune_panes(&self, live_panes: &[PaneId]) {
        let current_drop = *self.file_drop_pane.read();
        if let Some(pane) = current_drop
            && !live_panes.contains(&pane)
        {
            self.file_drop_pane.set(None);
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.pane_rects.retain(|id, _| live_panes.contains(id));
            if let Some(session) = inner.session
                && !live_panes.contains(&session.source_pane)
            {
                inner.session = None;
                drop(inner);
                self.set_visual_if_changed(None);
            }
        }
    }

    pub fn begin_press(&self, source_pane: PaneId, source_tab: TabId, origin: Point) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.session = Some(PaneDragSession {
                source_pane,
                source_tab,
                origin,
                active: false,
                visual: None,
            });
        }
        self.set_visual_if_changed(None);
    }

    pub fn is_dragging(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.session)
            .is_some_and(|session| session.active)
    }

    pub fn update_move(
        &self,
        pos: Point,
        tab_state: &TabUiState,
        tab_rects: &HashMap<TabId, Rect>,
        group_header_rects: &HashMap<TabGroupId, Rect>,
    ) {
        let mut next_visual = None;
        let mut changed = false;
        {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            let Some(mut session) = inner.session else {
                return;
            };
            if !session.active {
                let dx = pos.x - session.origin.x;
                let dy = pos.y - session.origin.y;
                if (dx * dx + dy * dy).sqrt() < PANE_DRAG_THRESHOLD_DP {
                    return;
                }
                session.active = true;
            }
            let visual = evaluate_pane_drop(
                session.source_pane,
                session.source_tab,
                pos,
                &inner.pane_rects,
                inner.rail_rect,
                tab_state,
                tab_rects,
                group_header_rects,
            );
            if session.visual != Some(visual) {
                session.visual = Some(visual);
                next_visual = Some(visual);
                changed = true;
            }
            inner.session = Some(session);
        }
        if changed {
            self.set_visual_if_changed(next_visual);
        }
    }

    pub fn finish_release(
        &self,
        pos: Point,
        tab_state: &TabUiState,
        tab_rects: &HashMap<TabId, Rect>,
        group_header_rects: &HashMap<TabGroupId, Rect>,
    ) -> Option<PaneCommand> {
        let cmd = {
            let Ok(mut inner) = self.inner.lock() else {
                return None;
            };
            let session = inner.session.take()?;
            if !session.active {
                None
            } else {
                let eval = evaluate_pane_drop(
                    session.source_pane,
                    session.source_tab,
                    pos,
                    &inner.pane_rects,
                    inner.rail_rect,
                    tab_state,
                    tab_rects,
                    group_header_rects,
                );
                eval.target.map(|target| match target {
                    PaneDropTarget::SwapWithPane { target } => PaneCommand::SwapPanes {
                        source: session.source_pane,
                        target,
                    },
                    PaneDropTarget::DockOnPane { target, side } => PaneCommand::DockPane {
                        source: session.source_pane,
                        target,
                        side,
                    },
                    PaneDropTarget::DetachToNewTab { group_id, index } => {
                        PaneCommand::DetachToNewTab {
                            pane: session.source_pane,
                            group_id,
                            index,
                        }
                    }
                    PaneDropTarget::MergeIntoTab { target_tab } => PaneCommand::MergeIntoTab {
                        pane: session.source_pane,
                        target_tab,
                    },
                })
            }
        };
        self.set_visual_if_changed(None);
        cmd
    }

    pub fn cancel(&self) -> bool {
        let had_active = {
            let Ok(mut inner) = self.inner.lock() else {
                return false;
            };
            inner.session.take().is_some_and(|session| session.active)
        };
        self.set_visual_if_changed(None);
        had_active
    }

    fn set_visual_if_changed(&self, next: Option<PaneDragVisual>) {
        if *self.visual.read() != next {
            self.visual.set(next);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_pane_drop(
    source_pane: PaneId,
    source_tab: TabId,
    pos: Point,
    pane_rects: &HashMap<PaneId, Rect>,
    rail_rect: Option<Rect>,
    tab_state: &TabUiState,
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
) -> PaneDragVisual {
    if let Some(rail) = rail_rect
        && rail.contains(pos)
    {
        return evaluate_rail_drop(
            source_pane,
            source_tab,
            pos,
            tab_state,
            tab_rects,
            group_header_rects,
        );
    }

    for (&pane_id, &rect) in pane_rects {
        if rect.contains(pos) {
            if pane_id == source_pane {
                return PaneDragVisual {
                    source_pane,
                    pointer_pos: pos,
                    target: None,
                    preview_rect: None,
                    rail_indicator_y: None,
                };
            }
            let (target, preview_rect) = classify_pane_zone(pane_id, rect, pos);
            return PaneDragVisual {
                source_pane,
                pointer_pos: pos,
                target: Some(target),
                preview_rect: Some(preview_rect),
                rail_indicator_y: None,
            };
        }
    }

    PaneDragVisual {
        source_pane,
        pointer_pos: pos,
        target: None,
        preview_rect: None,
        rail_indicator_y: None,
    }
}

fn classify_pane_zone(target: PaneId, rect: Rect, pos: Point) -> (PaneDropTarget, Rect) {
    let w = (rect.max.x - rect.min.x).max(1.0);
    let h = (rect.max.y - rect.min.y).max(1.0);
    let nx = ((pos.x - rect.min.x) / w).clamp(0.0, 1.0);
    let ny = ((pos.y - rect.min.y) / h).clamp(0.0, 1.0);
    let d_left = nx;
    let d_right = 1.0 - nx;
    let d_top = ny;
    let d_bottom = 1.0 - ny;
    let min_d = d_left.min(d_right).min(d_top).min(d_bottom);

    if min_d < PANE_EDGE_ZONE_FRACTION {
        let side = if (min_d - d_left).abs() < 1e-6 {
            PaneDockSide::Left
        } else if (min_d - d_right).abs() < 1e-6 {
            PaneDockSide::Right
        } else if (min_d - d_top).abs() < 1e-6 {
            PaneDockSide::Up
        } else {
            PaneDockSide::Down
        };
        let preview = match side {
            PaneDockSide::Left => Rect {
                max: Point::new(rect.min.x + w * 0.5, rect.max.y),
                ..rect
            },
            PaneDockSide::Right => Rect {
                min: Point::new(rect.min.x + w * 0.5, rect.min.y),
                ..rect
            },
            PaneDockSide::Up => Rect {
                max: Point::new(rect.max.x, rect.min.y + h * 0.5),
                ..rect
            },
            PaneDockSide::Down => Rect {
                min: Point::new(rect.min.x, rect.min.y + h * 0.5),
                ..rect
            },
        };
        (PaneDropTarget::DockOnPane { target, side }, preview)
    } else {
        (PaneDropTarget::SwapWithPane { target }, rect)
    }
}

enum PaneRailRow {
    UngroupedTab {
        tab_id: TabId,
        rail_index: usize,
        rect: Rect,
    },
    GroupHeader {
        group_id: TabGroupId,
        rail_index: usize,
        rect: Rect,
    },
    GroupedTab {
        tab_id: TabId,
        group_id: TabGroupId,
        group_index: usize,
        rect: Rect,
    },
}

fn evaluate_rail_drop(
    source_pane: PaneId,
    source_tab: TabId,
    pos: Point,
    tab_state: &TabUiState,
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
) -> PaneDragVisual {
    let mut rows = Vec::new();
    for (rail_index, item) in tab_state.rail_order.iter().copied().enumerate() {
        match item {
            RailItem::Tab(tab_id) => {
                if let Some(&rect) = tab_rects.get(&tab_id) {
                    rows.push(PaneRailRow::UngroupedTab {
                        tab_id,
                        rail_index,
                        rect,
                    });
                }
            }
            RailItem::Group(group_id) => {
                if let Some(&rect) = group_header_rects.get(&group_id) {
                    rows.push(PaneRailRow::GroupHeader {
                        group_id,
                        rail_index,
                        rect,
                    });
                }
                let collapsed = tab_state
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .is_some_and(|g| g.collapsed);
                if !collapsed {
                    let members: Vec<TabId> = tab_state
                        .snapshots
                        .iter()
                        .filter(|s| s.group_id == Some(group_id))
                        .map(|s| s.id)
                        .collect();
                    for (group_index, tab_id) in members.into_iter().enumerate() {
                        if let Some(&rect) = tab_rects.get(&tab_id) {
                            rows.push(PaneRailRow::GroupedTab {
                                tab_id,
                                group_id,
                                group_index,
                                rect,
                            });
                        }
                    }
                }
            }
        }
    }

    // 1. Direct hit on a group header or tab row.
    for row in &rows {
        match *row {
            PaneRailRow::GroupHeader { group_id, rect, .. }
                if pos.y >= rect.min.y && pos.y <= rect.max.y =>
            {
                return PaneDragVisual {
                    source_pane,
                    pointer_pos: pos,
                    target: Some(PaneDropTarget::DetachToNewTab {
                        group_id: Some(group_id),
                        index: None,
                    }),
                    preview_rect: None,
                    rail_indicator_y: None,
                };
            }
            PaneRailRow::UngroupedTab { tab_id, rect, .. }
            | PaneRailRow::GroupedTab { tab_id, rect, .. }
                if pos.y >= rect.min.y && pos.y <= rect.max.y =>
            {
                if tab_id == source_tab {
                    return PaneDragVisual {
                        source_pane,
                        pointer_pos: pos,
                        target: None,
                        preview_rect: None,
                        rail_indicator_y: None,
                    };
                }
                return PaneDragVisual {
                    source_pane,
                    pointer_pos: pos,
                    target: Some(PaneDropTarget::MergeIntoTab { target_tab: tab_id }),
                    preview_rect: None,
                    rail_indicator_y: None,
                };
            }
            _ => {}
        }
    }

    // 2. Gap between rows or above/below all rows detaches into a new tab at that position.
    for row in &rows {
        let rect = match *row {
            PaneRailRow::UngroupedTab { rect, .. }
            | PaneRailRow::GroupHeader { rect, .. }
            | PaneRailRow::GroupedTab { rect, .. } => rect,
        };
        let mid = (rect.min.y + rect.max.y) * 0.5;
        if pos.y < mid {
            return match *row {
                PaneRailRow::UngroupedTab {
                    rail_index, rect, ..
                }
                | PaneRailRow::GroupHeader {
                    rail_index, rect, ..
                } => PaneDragVisual {
                    source_pane,
                    pointer_pos: pos,
                    target: Some(PaneDropTarget::DetachToNewTab {
                        group_id: None,
                        index: Some(rail_index),
                    }),
                    preview_rect: None,
                    rail_indicator_y: Some(rect.min.y),
                },
                PaneRailRow::GroupedTab {
                    group_id,
                    group_index,
                    rect,
                    ..
                } => PaneDragVisual {
                    source_pane,
                    pointer_pos: pos,
                    target: Some(PaneDropTarget::DetachToNewTab {
                        group_id: Some(group_id),
                        index: Some(group_index),
                    }),
                    preview_rect: None,
                    rail_indicator_y: Some(rect.min.y),
                },
            };
        }
    }

    let bottom_y = rows.last().map(|row| match *row {
        PaneRailRow::UngroupedTab { rect, .. }
        | PaneRailRow::GroupHeader { rect, .. }
        | PaneRailRow::GroupedTab { rect, .. } => rect.max.y,
    });
    PaneDragVisual {
        source_pane,
        pointer_pos: pos,
        target: Some(PaneDropTarget::DetachToNewTab {
            group_id: None,
            index: Some(tab_state.rail_order.len()),
        }),
        preview_rect: None,
        rail_indicator_y: bottom_y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_manager::{PaneBinding, SessionId, TabGroupSnapshot, TabSnapshot};
    use harbor_widget::ext::ExternalDrawId;

    fn snap(id: u64, group: Option<u64>) -> TabSnapshot {
        TabSnapshot {
            id: TabId(id),
            group_id: group.map(TabGroupId),
            binding: PaneBinding {
                workspace: TabId(id),
                pane: PaneId(id),
                session: SessionId(id),
            },
            title: format!("T{id}"),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            progress: crate::tab_manager::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: ExternalDrawId::new(id),
            active: id == 1,
            pane_count: if id == 1 { 2 } else { 1 },
            maximized: false,
            broadcast_input: false,
        }
    }

    fn tab_state() -> TabUiState {
        TabUiState {
            snapshots: vec![snap(1, None), snap(2, None), snap(3, Some(10))],
            groups: vec![TabGroupSnapshot {
                id: TabGroupId(10),
                name: "Work".into(),
                default_directory: None,
                collapsed: false,
                persistent: false,
            }],
            rail_order: vec![
                RailItem::Tab(TabId(1)),
                RailItem::Tab(TabId(2)),
                RailItem::Group(TabGroupId(10)),
            ],
            active_bridge: None,
            layout: None,
            presentation: crate::tab_view::RailPresentation::Expanded,
        }
    }

    #[test]
    fn threshold_within_tab_zones_self_drop_and_escape_cancel() {
        let ctrl = PaneDragController::new();
        let state = tab_state();
        let tab_rects = HashMap::new();
        let group_rects = HashMap::new();
        ctrl.set_pane_rect(
            PaneId(1),
            Rect {
                min: Point::new(200.0, 0.0),
                max: Point::new(600.0, 400.0),
            },
        );
        ctrl.set_pane_rect(
            PaneId(2),
            Rect {
                min: Point::new(600.0, 0.0),
                max: Point::new(1000.0, 400.0),
            },
        );

        // Press below threshold never activates drag.
        ctrl.begin_press(PaneId(1), TabId(1), Point::new(400.0, 10.0));
        ctrl.update_move(Point::new(403.0, 12.0), &state, &tab_rects, &group_rects);
        assert!(!ctrl.is_dragging());
        assert_eq!(
            ctrl.finish_release(Point::new(403.0, 12.0), &state, &tab_rects, &group_rects),
            None
        );

        // Center of pane 2 -> swap.
        ctrl.begin_press(PaneId(1), TabId(1), Point::new(400.0, 10.0));
        ctrl.update_move(Point::new(800.0, 200.0), &state, &tab_rects, &group_rects);
        assert!(ctrl.is_dragging());
        assert_eq!(
            ctrl.visual().read().unwrap().target,
            Some(PaneDropTarget::SwapWithPane { target: PaneId(2) })
        );

        // Edges of pane 2 -> dock left/right/up/down.
        ctrl.update_move(Point::new(610.0, 200.0), &state, &tab_rects, &group_rects);
        assert_eq!(
            ctrl.visual().read().unwrap().target,
            Some(PaneDropTarget::DockOnPane {
                target: PaneId(2),
                side: PaneDockSide::Left
            })
        );
        ctrl.update_move(Point::new(800.0, 390.0), &state, &tab_rects, &group_rects);
        assert_eq!(
            ctrl.visual().read().unwrap().target,
            Some(PaneDropTarget::DockOnPane {
                target: PaneId(2),
                side: PaneDockSide::Down
            })
        );

        // Self-drop yields None.
        ctrl.update_move(Point::new(350.0, 200.0), &state, &tab_rects, &group_rects);
        assert_eq!(ctrl.visual().read().unwrap().target, None);

        // Esc cancels with no mutation.
        assert!(ctrl.cancel());
        assert!(!ctrl.is_dragging());
        assert!(ctrl.visual().read().is_none());
    }

    #[test]
    fn rail_drop_merges_into_other_tab_and_detaches_to_empty_or_group_slot() {
        let ctrl = PaneDragController::new();
        let state = tab_state();
        ctrl.set_rail_rect(Rect {
            min: Point::new(0.0, 0.0),
            max: Point::new(200.0, 600.0),
        });
        let tab_rects = HashMap::from([
            (
                TabId(1),
                Rect {
                    min: Point::new(6.0, 10.0),
                    max: Point::new(194.0, 44.0),
                },
            ),
            (
                TabId(2),
                Rect {
                    min: Point::new(6.0, 50.0),
                    max: Point::new(194.0, 84.0),
                },
            ),
            (
                TabId(3),
                Rect {
                    min: Point::new(16.0, 130.0),
                    max: Point::new(194.0, 164.0),
                },
            ),
        ]);
        let group_rects = HashMap::from([(
            TabGroupId(10),
            Rect {
                min: Point::new(6.0, 90.0),
                max: Point::new(194.0, 124.0),
            },
        )]);

        // Drop onto own source tab -> None.
        ctrl.begin_press(PaneId(1), TabId(1), Point::new(400.0, 10.0));
        ctrl.update_move(Point::new(100.0, 25.0), &state, &tab_rects, &group_rects);
        assert_eq!(ctrl.visual().read().unwrap().target, None);

        // Drop onto tab 2 -> MergeIntoTab.
        ctrl.update_move(Point::new(100.0, 65.0), &state, &tab_rects, &group_rects);
        assert_eq!(
            ctrl.visual().read().unwrap().target,
            Some(PaneDropTarget::MergeIntoTab {
                target_tab: TabId(2)
            })
        );

        // Drop onto group header -> DetachToNewTab in group.
        ctrl.update_move(Point::new(100.0, 105.0), &state, &tab_rects, &group_rects);
        assert_eq!(
            ctrl.visual().read().unwrap().target,
            Some(PaneDropTarget::DetachToNewTab {
                group_id: Some(TabGroupId(10)),
                index: None,
            })
        );

        // Drop into empty rail area below all rows -> DetachToNewTab ungrouped at end.
        ctrl.update_move(Point::new(100.0, 300.0), &state, &tab_rects, &group_rects);
        assert_eq!(
            ctrl.finish_release(Point::new(100.0, 300.0), &state, &tab_rects, &group_rects),
            Some(PaneCommand::DetachToNewTab {
                pane: PaneId(1),
                group_id: None,
                index: Some(3),
            })
        );
    }

    #[test]
    fn file_drop_hit_tests_pane_rects_and_prunes_stale_highlight() {
        let ctrl = PaneDragController::new();
        ctrl.set_pane_rect(
            PaneId(1),
            Rect {
                min: Point::new(200.0, 0.0),
                max: Point::new(600.0, 400.0),
            },
        );
        ctrl.set_pane_rect(
            PaneId(2),
            Rect {
                min: Point::new(600.0, 0.0),
                max: Point::new(1000.0, 400.0),
            },
        );
        assert_eq!(ctrl.pane_at_point(Point::new(100.0, 100.0)), None);
        assert_eq!(
            ctrl.pane_at_point(Point::new(300.0, 100.0)),
            Some(PaneId(1))
        );
        assert_eq!(
            ctrl.pane_at_point(Point::new(750.0, 100.0)),
            Some(PaneId(2))
        );

        assert!(ctrl.set_file_drop_pane(Some(PaneId(2))));
        assert!(!ctrl.set_file_drop_pane(Some(PaneId(2))));
        assert_eq!(*ctrl.file_drop_pane().read(), Some(PaneId(2)));

        ctrl.prune_panes(&[PaneId(1)]);
        assert_eq!(*ctrl.file_drop_pane().read(), None);
    }
}
