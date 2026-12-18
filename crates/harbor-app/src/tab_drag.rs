//! Client-side Edge-style vertical tab drag-and-drop and dwell hover-to-group state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harbor_widget::{
    layout::{Point, Rect},
    signal::Signal,
};

use crate::{
    command::TabGroupCommand,
    tab_manager::{RailItem, TabGroupId, TabGroupSnapshot, TabId, TabSnapshot},
    tab_view::TabUiState,
};

/// Minimum pointer travel before a tab press becomes an active drag gesture.
pub const TAB_DRAG_THRESHOLD_DP: f32 = 6.0;

/// Dwell duration over another ungrouped tab's merge zone before switching from reorder to group-merge.
pub const HOVER_MERGE_DWELL: Duration = Duration::from_millis(350);

/// Resolved drop target for an active vertical rail tab drag.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabDropTarget {
    UngroupedInsert {
        index: usize,
    },
    GroupInsert {
        group_id: TabGroupId,
        index: Option<usize>,
    },
    MergeWithTab {
        target_tab: TabId,
    },
}

/// Read-only drag overlay state subscribed to by `tab_rail`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabDragVisual {
    pub dragged_tab: TabId,
    pub target: TabDropTarget,
    pub indicator_y: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
struct HoverMergeCandidate {
    target_tab: TabId,
    entered_at: Instant,
    promoted: bool,
}

#[derive(Clone, Copy, Debug)]
struct DragSession {
    pointer_id: u64,
    dragged_tab: TabId,
    dragged_is_ungrouped: bool,
    origin: Point,
    active: bool,
    hover_merge: Option<HoverMergeCandidate>,
    visual: Option<TabDragVisual>,
}

#[derive(Default)]
struct TabDragInner {
    tab_rects: HashMap<TabId, Rect>,
    group_header_rects: HashMap<TabGroupId, Rect>,
    session: Option<DragSession>,
    captured_pointer: Option<u64>,
}

/// Shared pointer-drag coordinator for the vertical tab rail.
#[derive(Clone)]
pub struct TabDragController {
    inner: Arc<Mutex<TabDragInner>>,
    visual: Signal<Option<TabDragVisual>>,
}

impl Default for TabDragController {
    fn default() -> Self {
        Self::new()
    }
}

impl TabDragController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(TabDragInner::default())),
            visual: Signal::new(None),
        }
    }

    pub fn visual(&self) -> &Signal<Option<TabDragVisual>> {
        &self.visual
    }

    pub fn set_tab_rect(&self, id: TabId, rect: Rect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.tab_rects.insert(id, rect);
        }
    }

    pub fn set_group_header_rect(&self, id: TabGroupId, rect: Rect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.group_header_rects.insert(id, rect);
        }
    }

    pub fn prune_rects(&self, snapshots: &[TabSnapshot], groups: &[TabGroupSnapshot]) {
        if let Ok(mut inner) = self.inner.lock() {
            inner
                .tab_rects
                .retain(|id, _| snapshots.iter().any(|s| s.id == *id));
            inner
                .group_header_rects
                .retain(|id, _| groups.iter().any(|g| g.id == *id));
            if let Some(session) = inner.session
                && !snapshots.iter().any(|s| s.id == session.dragged_tab)
            {
                inner.session = None;
                drop(inner);
                self.set_visual_if_changed(None);
            }
        }
    }

    /// Returns `(tab_id, rect, is_ungrouped)` for a mounted tab row containing `pos`.
    pub fn tab_at_point(&self, pos: Point, state: &TabUiState) -> Option<(TabId, Rect, bool)> {
        let inner = self.inner.lock().ok()?;
        for snapshot in &state.snapshots {
            if let Some(&rect) = inner.tab_rects.get(&snapshot.id)
                && rect.contains(pos)
            {
                return Some((snapshot.id, rect, snapshot.group_id.is_none()));
            }
        }
        None
    }

    pub fn begin_press(
        &self,
        pointer_id: u64,
        tab_id: TabId,
        tab_is_ungrouped: bool,
        origin: Point,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.session = Some(DragSession {
                pointer_id,
                dragged_tab: tab_id,
                dragged_is_ungrouped: tab_is_ungrouped,
                origin,
                active: false,
                hover_merge: None,
                visual: None,
            });
        }
        self.set_visual_if_changed(None);
    }

    pub fn has_press(&self, pointer_id: u64) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.session)
            .is_some_and(|session| session.pointer_id == pointer_id)
    }

    pub fn is_dragging(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.session)
            .is_some_and(|session| session.active)
    }

    pub fn is_dragging_pointer(&self, pointer_id: u64) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.session)
            .is_some_and(|session| session.active && session.pointer_id == pointer_id)
    }

    /// Records that the widget host has captured `pointer_id` for an active drag.
    pub fn set_captured_pointer(&self, pointer_id: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.captured_pointer = Some(pointer_id);
        }
    }

    /// Consumes and returns whether `pointer_id` is currently recorded as captured.
    pub fn take_captured_pointer(&self, pointer_id: u64) -> bool {
        self.inner.lock().ok().is_some_and(|mut inner| {
            if inner.captured_pointer == Some(pointer_id) {
                inner.captured_pointer = None;
                true
            } else {
                false
            }
        })
    }

    /// Updates an active or pending pointer press on move.
    /// Returns an optional dwell deadline if hovering inside an ungrouped merge zone.
    pub fn update_move(
        &self,
        pointer_id: u64,
        pos: Point,
        state: &TabUiState,
        now: Instant,
    ) -> Option<Instant> {
        let mut next_visual = None;
        let deadline;
        let mut visual_changed = false;
        {
            let Ok(mut inner) = self.inner.lock() else {
                return None;
            };
            let mut session = inner.session?;
            if session.pointer_id != pointer_id {
                return None;
            }
            if !session.active {
                let dx = pos.x - session.origin.x;
                let dy = pos.y - session.origin.y;
                if (dx * dx + dy * dy).sqrt() < TAB_DRAG_THRESHOLD_DP {
                    return None;
                }
                session.active = true;
            }

            let eval = evaluate_drop_target(
                &inner.tab_rects,
                &inner.group_header_rects,
                state,
                &mut session,
                pos,
                now,
            );
            deadline = eval.dwell_deadline;
            let visual = TabDragVisual {
                dragged_tab: session.dragged_tab,
                target: eval.target,
                indicator_y: eval.indicator_y,
            };
            if session.visual != Some(visual) {
                session.visual = Some(visual);
                next_visual = Some(visual);
                visual_changed = true;
            }
            inner.session = Some(session);
        }
        if visual_changed {
            self.set_visual_if_changed(next_visual);
        }
        deadline
    }

    /// Advances the hover-to-group dwell timer at `now`.
    pub fn advance_dwell(&self, now: Instant, _state: &TabUiState) -> (bool, Option<Instant>) {
        let mut promoted = None;
        let mut next_deadline = None;
        {
            let Ok(mut inner) = self.inner.lock() else {
                return (false, None);
            };
            let Some(mut session) = inner.session else {
                return (false, None);
            };
            if !session.active {
                return (false, None);
            }
            let Some(mut candidate) = session.hover_merge else {
                return (false, None);
            };
            let deadline = candidate.entered_at + HOVER_MERGE_DWELL;
            if candidate.promoted || now >= deadline {
                candidate.promoted = true;
                session.hover_merge = Some(candidate);
                let visual = TabDragVisual {
                    dragged_tab: session.dragged_tab,
                    target: TabDropTarget::MergeWithTab {
                        target_tab: candidate.target_tab,
                    },
                    indicator_y: None,
                };
                if session.visual != Some(visual) {
                    session.visual = Some(visual);
                    promoted = Some(visual);
                }
            } else {
                next_deadline = Some(deadline);
            }
            inner.session = Some(session);
        }
        if let Some(visual) = promoted {
            self.set_visual_if_changed(Some(visual));
            return (true, None);
        }
        (false, next_deadline)
    }

    /// Completes a pointer release; returns a `TabGroupCommand` only if drag had crossed threshold.
    pub fn finish_release(
        &self,
        pointer_id: u64,
        pos: Point,
        state: &TabUiState,
        now: Instant,
    ) -> Option<TabGroupCommand> {
        let cmd = {
            let Ok(mut inner) = self.inner.lock() else {
                return None;
            };
            let session = inner.session?;
            if session.pointer_id != pointer_id {
                return None;
            }
            if inner.captured_pointer == Some(pointer_id) {
                inner.captured_pointer = None;
            }
            let mut session = inner.session.take().expect("checked above");
            if !session.active {
                None
            } else {
                let eval = evaluate_drop_target(
                    &inner.tab_rects,
                    &inner.group_header_rects,
                    state,
                    &mut session,
                    pos,
                    now,
                );
                Some(match eval.target {
                    TabDropTarget::MergeWithTab { target_tab } => TabGroupCommand::CreateFromTabs {
                        dragged_tab: session.dragged_tab,
                        target_tab,
                    },
                    TabDropTarget::GroupInsert { group_id, index } => TabGroupCommand::MoveTab {
                        tab_id: session.dragged_tab,
                        group_id: Some(group_id),
                        index,
                    },
                    TabDropTarget::UngroupedInsert { index } => TabGroupCommand::MoveTab {
                        tab_id: session.dragged_tab,
                        group_id: None,
                        index: Some(index),
                    },
                })
            }
        };
        self.set_visual_if_changed(None);
        cmd
    }

    /// Cancels any pending or active drag without emitting a command.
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

    fn set_visual_if_changed(&self, next: Option<TabDragVisual>) {
        if *self.visual.read() != next {
            self.visual.set(next);
        }
    }
}

struct DropEvaluation {
    target: TabDropTarget,
    indicator_y: Option<f32>,
    dwell_deadline: Option<Instant>,
}

enum RailRowKind {
    UngroupedTab {
        tab_id: TabId,
        rail_index_without_dragged: usize,
        rect: Rect,
    },
    GroupHeader {
        group_id: TabGroupId,
        rail_index_without_dragged: usize,
        rect: Rect,
    },
    GroupedTab {
        group_id: TabGroupId,
        group_index_without_dragged: usize,
        rect: Rect,
    },
}

fn evaluate_drop_target(
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
    state: &TabUiState,
    session: &mut DragSession,
    pos: Point,
    now: Instant,
) -> DropEvaluation {
    let dragged_tab = session.dragged_tab;
    let filtered_rail: Vec<RailItem> = state
        .rail_order
        .iter()
        .copied()
        .filter(|item| *item != RailItem::Tab(dragged_tab))
        .collect();

    let mut rows = Vec::new();
    for (rail_idx, item) in filtered_rail.iter().enumerate() {
        match *item {
            RailItem::Tab(tid) => {
                if let Some(&rect) = tab_rects.get(&tid) {
                    rows.push(RailRowKind::UngroupedTab {
                        tab_id: tid,
                        rail_index_without_dragged: rail_idx,
                        rect,
                    });
                }
            }
            RailItem::Group(gid) => {
                if let Some(&rect) = group_header_rects.get(&gid) {
                    rows.push(RailRowKind::GroupHeader {
                        group_id: gid,
                        rail_index_without_dragged: rail_idx,
                        rect,
                    });
                }
                let is_collapsed = state
                    .groups
                    .iter()
                    .find(|g| g.id == gid)
                    .is_some_and(|g| g.collapsed);
                if !is_collapsed {
                    let members: Vec<TabId> = state
                        .snapshots
                        .iter()
                        .filter(|s| s.group_id == Some(gid) && s.id != dragged_tab)
                        .map(|s| s.id)
                        .collect();
                    for (member_idx, tid) in members.into_iter().enumerate() {
                        if let Some(&rect) = tab_rects.get(&tid) {
                            rows.push(RailRowKind::GroupedTab {
                                group_id: gid,
                                group_index_without_dragged: member_idx,
                                rect,
                            });
                        }
                    }
                }
            }
        }
    }

    // 1. Check direct vertical containment in a mounted row or group header.
    for row in &rows {
        match *row {
            RailRowKind::GroupHeader { group_id, rect, .. }
                if pos.y >= rect.min.y && pos.y <= rect.max.y =>
            {
                session.hover_merge = None;
                return DropEvaluation {
                    target: TabDropTarget::GroupInsert {
                        group_id,
                        index: None,
                    },
                    indicator_y: None,
                    dwell_deadline: None,
                };
            }
            RailRowKind::UngroupedTab {
                tab_id,
                rail_index_without_dragged,
                rect,
            } if pos.y >= rect.min.y && pos.y <= rect.max.y => {
                let height = (rect.max.y - rect.min.y).max(1.0);
                let rel = (pos.y - rect.min.y) / height;
                if session.dragged_is_ungrouped && (0.25..=0.75).contains(&rel) {
                    let (entered_at, already_promoted) = match session.hover_merge {
                        Some(prev) if prev.target_tab == tab_id => (prev.entered_at, prev.promoted),
                        _ => {
                            session.hover_merge = Some(HoverMergeCandidate {
                                target_tab: tab_id,
                                entered_at: now,
                                promoted: false,
                            });
                            (now, false)
                        }
                    };
                    let deadline = entered_at + HOVER_MERGE_DWELL;
                    if already_promoted || now >= deadline {
                        if let Some(candidate) = session.hover_merge.as_mut() {
                            candidate.promoted = true;
                        }
                        return DropEvaluation {
                            target: TabDropTarget::MergeWithTab { target_tab: tab_id },
                            indicator_y: None,
                            dwell_deadline: None,
                        };
                    }
                    let insert_idx = if rel < 0.5 {
                        rail_index_without_dragged
                    } else {
                        rail_index_without_dragged + 1
                    };
                    let indicator_y = if rel < 0.5 { rect.min.y } else { rect.max.y };
                    return DropEvaluation {
                        target: TabDropTarget::UngroupedInsert { index: insert_idx },
                        indicator_y: Some(indicator_y),
                        dwell_deadline: Some(deadline),
                    };
                }

                session.hover_merge = None;
                let before = rel < 0.5;
                let insert_idx = if before {
                    rail_index_without_dragged
                } else {
                    rail_index_without_dragged + 1
                };
                return DropEvaluation {
                    target: TabDropTarget::UngroupedInsert { index: insert_idx },
                    indicator_y: Some(if before { rect.min.y } else { rect.max.y }),
                    dwell_deadline: None,
                };
            }
            RailRowKind::GroupedTab {
                group_id,
                group_index_without_dragged,
                rect,
                ..
            } if pos.y >= rect.min.y && pos.y <= rect.max.y => {
                session.hover_merge = None;
                let mid = (rect.min.y + rect.max.y) * 0.5;
                let before = pos.y < mid;
                let insert_idx = if before {
                    group_index_without_dragged
                } else {
                    group_index_without_dragged + 1
                };
                return DropEvaluation {
                    target: TabDropTarget::GroupInsert {
                        group_id,
                        index: Some(insert_idx),
                    },
                    indicator_y: Some(if before { rect.min.y } else { rect.max.y }),
                    dwell_deadline: None,
                };
            }
            _ => {}
        }
    }

    // 2. Gap between rows or above/below all rows.
    session.hover_merge = None;
    for row in &rows {
        let rect = match *row {
            RailRowKind::UngroupedTab { rect, .. }
            | RailRowKind::GroupHeader { rect, .. }
            | RailRowKind::GroupedTab { rect, .. } => rect,
        };
        let mid = (rect.min.y + rect.max.y) * 0.5;
        if pos.y < mid {
            return match *row {
                RailRowKind::UngroupedTab {
                    rail_index_without_dragged,
                    rect,
                    ..
                }
                | RailRowKind::GroupHeader {
                    rail_index_without_dragged,
                    rect,
                    ..
                } => DropEvaluation {
                    target: TabDropTarget::UngroupedInsert {
                        index: rail_index_without_dragged,
                    },
                    indicator_y: Some(rect.min.y),
                    dwell_deadline: None,
                },
                RailRowKind::GroupedTab {
                    group_id,
                    group_index_without_dragged,
                    rect,
                    ..
                } => DropEvaluation {
                    target: TabDropTarget::GroupInsert {
                        group_id,
                        index: Some(group_index_without_dragged),
                    },
                    indicator_y: Some(rect.min.y),
                    dwell_deadline: None,
                },
            };
        }
    }

    let bottom_y = rows.last().map(|row| match *row {
        RailRowKind::UngroupedTab { rect, .. }
        | RailRowKind::GroupHeader { rect, .. }
        | RailRowKind::GroupedTab { rect, .. } => rect.max.y,
    });
    DropEvaluation {
        target: TabDropTarget::UngroupedInsert {
            index: filtered_rail.len(),
        },
        indicator_y: bottom_y,
        dwell_deadline: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_manager::{PaneBinding, PaneId, SessionId};
    use crate::tab_view::RailPresentation;
    use harbor_widget::scene::primitive::ExternalDrawId;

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
            unread: false,
            draw_id: ExternalDrawId::new(id),
            active: id == 1,
        }
    }

    #[test]
    fn dwell_threshold_transitions_ungrouped_hover_into_merge_target() {
        let drag = TabDragController::new();
        drag.set_tab_rect(
            TabId(1),
            Rect {
                min: Point::new(0.0, 0.0),
                max: Point::new(180.0, 34.0),
            },
        );
        drag.set_tab_rect(
            TabId(2),
            Rect {
                min: Point::new(0.0, 38.0),
                max: Point::new(180.0, 72.0),
            },
        );

        let state = TabUiState {
            snapshots: vec![snap(1, None), snap(2, None)],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))],
            active_bridge: None,
            layout: None,
            presentation: RailPresentation::Expanded,
        };

        let t0 = Instant::now();
        drag.begin_press(1, TabId(1), true, Point::new(50.0, 17.0));
        // Move below threshold does not activate drag.
        assert!(
            drag.update_move(1, Point::new(52.0, 19.0), &state, t0)
                .is_none()
        );
        assert!(!drag.is_dragging());

        // Move into center merge zone of TabId(2) starts dwell timer.
        let deadline = drag
            .update_move(1, Point::new(50.0, 55.0), &state, t0)
            .expect("dwell deadline");
        assert!(drag.is_dragging());
        assert_eq!(
            drag.visual().read().unwrap().target,
            TabDropTarget::UngroupedInsert { index: 1 }
        );

        // Before deadline: remains reorder.
        let (changed, rem) = drag.advance_dwell(t0 + Duration::from_millis(200), &state);
        assert!(!changed);
        assert_eq!(rem, Some(deadline));

        // Past deadline: promotes to MergeWithTab.
        let (changed, rem) = drag.advance_dwell(deadline, &state);
        assert!(changed);
        assert!(rem.is_none());
        assert_eq!(
            drag.visual().read().unwrap().target,
            TabDropTarget::MergeWithTab {
                target_tab: TabId(2)
            }
        );

        let cmd = drag
            .finish_release(1, Point::new(50.0, 55.0), &state, deadline)
            .expect("merge command");
        assert_eq!(
            cmd,
            TabGroupCommand::CreateFromTabs {
                dragged_tab: TabId(1),
                target_tab: TabId(2),
            }
        );
        assert!(drag.visual().read().is_none());
    }
}
