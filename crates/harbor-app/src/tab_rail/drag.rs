//! Client-side Edge-style vertical tab drag-and-drop and dwell hover-to-group state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harbor_widget::prelude::{Point, Rect};
use harbor_widget::state::Signal;

use crate::{
    command::TabGroupCommand,
    tab_model::{RailItem, TabGroupId, TabGroupSnapshot, TabId, TabSnapshot},
    tab_rail::view::TabUiState,
};

/// Minimum pointer travel before a tab press becomes an active drag gesture.
pub const TAB_DRAG_THRESHOLD_DP: f32 = 6.0;

/// Dwell duration over another ungrouped tab's merge zone before switching from reorder to group-merge.
pub const HOVER_MERGE_DWELL: Duration = Duration::from_millis(350);

/// Identity of the rail item currently being dragged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraggedRailItem {
    Tab(TabId),
    Group(TabGroupId),
}

/// Resolved drop target for an active vertical rail tab or group drag.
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
    GroupReorder {
        index: usize,
    },
}

/// Read-only drag overlay state subscribed to by `tab_rail`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabDragVisual {
    pub dragged: DraggedRailItem,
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
    dragged: DraggedRailItem,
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

    /// Returns a snapshot of mounted tab and group header rects for cross-controller hit-testing.
    pub fn rect_snapshots(&self) -> (HashMap<TabId, Rect>, HashMap<TabGroupId, Rect>) {
        self.inner
            .lock()
            .map(|inner| (inner.tab_rects.clone(), inner.group_header_rects.clone()))
            .unwrap_or_default()
    }

    pub fn prune_rects(&self, snapshots: &[TabSnapshot], groups: &[TabGroupSnapshot]) {
        if let Ok(mut inner) = self.inner.lock() {
            inner
                .tab_rects
                .retain(|id, _| snapshots.iter().any(|s| s.id == *id));
            inner
                .group_header_rects
                .retain(|id, _| groups.iter().any(|g| g.id == *id));
            let missing_dragged = inner.session.is_some_and(|session| match session.dragged {
                DraggedRailItem::Tab(tab_id) => !snapshots.iter().any(|s| s.id == tab_id),
                DraggedRailItem::Group(group_id) => !groups.iter().any(|g| g.id == group_id),
            });
            if missing_dragged {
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

    /// Returns `(group_id, rect)` for a mounted group header row containing `pos`.
    pub fn group_header_at_point(
        &self,
        pos: Point,
        state: &TabUiState,
    ) -> Option<(TabGroupId, Rect)> {
        let inner = self.inner.lock().ok()?;
        for group in &state.groups {
            if let Some(&rect) = inner.group_header_rects.get(&group.id)
                && rect.contains(pos)
            {
                return Some((group.id, rect));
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
                dragged: DraggedRailItem::Tab(tab_id),
                dragged_is_ungrouped: tab_is_ungrouped,
                origin,
                active: false,
                hover_merge: None,
                visual: None,
            });
        }
        self.set_visual_if_changed(None);
    }

    pub fn begin_group_press(&self, pointer_id: u64, group_id: TabGroupId, origin: Point) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.session = Some(DragSession {
                pointer_id,
                dragged: DraggedRailItem::Group(group_id),
                dragged_is_ungrouped: false,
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
                dragged: session.dragged,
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
    pub fn advance_dwell(&self, now: Instant) -> (bool, Option<Instant>) {
        let mut promoted = None;
        let mut next_deadline = None;
        {
            let Ok(mut inner) = self.inner.lock() else {
                return (false, None);
            };
            let Some(mut session) = inner.session else {
                return (false, None);
            };
            if !session.active || !matches!(session.dragged, DraggedRailItem::Tab(_)) {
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
                    dragged: session.dragged,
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
                match session.dragged {
                    DraggedRailItem::Tab(dragged_tab) => Some(match eval.target {
                        TabDropTarget::MergeWithTab { target_tab } => {
                            TabGroupCommand::CreateFromTabs {
                                dragged_tab,
                                target_tab,
                            }
                        }
                        TabDropTarget::GroupInsert { group_id, index } => {
                            TabGroupCommand::MoveTab {
                                tab_id: dragged_tab,
                                group_id: Some(group_id),
                                index,
                            }
                        }
                        TabDropTarget::UngroupedInsert { index } => TabGroupCommand::MoveTab {
                            tab_id: dragged_tab,
                            group_id: None,
                            index: Some(index),
                        },
                        TabDropTarget::GroupReorder { .. } => {
                            unreachable!("tab drag never resolves to GroupReorder")
                        }
                    }),
                    DraggedRailItem::Group(group_id) => match eval.target {
                        TabDropTarget::GroupReorder { index } => {
                            Some(TabGroupCommand::MoveGroup { group_id, index })
                        }
                        _ => unreachable!("group drag only resolves to GroupReorder"),
                    },
                }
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

pub(crate) enum RailHitRow {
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

pub(crate) fn collect_rail_hit_rows(
    state: &TabUiState,
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
    exclude_tab: Option<TabId>,
) -> (Vec<RailHitRow>, usize) {
    let mut rail_len = 0usize;
    let mut rows = Vec::new();
    for &item in &state.rail_order {
        if let Some(excluded) = exclude_tab
            && item == RailItem::Tab(excluded)
        {
            continue;
        }
        let rail_index = rail_len;
        rail_len += 1;
        match item {
            RailItem::Tab(tab_id) => {
                if let Some(&rect) = tab_rects.get(&tab_id) {
                    rows.push(RailHitRow::UngroupedTab {
                        tab_id,
                        rail_index,
                        rect,
                    });
                }
            }
            RailItem::Group(group_id) => {
                if let Some(&rect) = group_header_rects.get(&group_id) {
                    rows.push(RailHitRow::GroupHeader {
                        group_id,
                        rail_index,
                        rect,
                    });
                }
                let is_collapsed = state
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .is_some_and(|g| g.collapsed);
                if !is_collapsed {
                    let mut group_index = 0usize;
                    for snap in &state.snapshots {
                        if snap.group_id != Some(group_id) || Some(snap.id) == exclude_tab {
                            continue;
                        }
                        if let Some(&rect) = tab_rects.get(&snap.id) {
                            rows.push(RailHitRow::GroupedTab {
                                tab_id: snap.id,
                                group_id,
                                group_index,
                                rect,
                            });
                        }
                        group_index += 1;
                    }
                }
            }
        }
    }
    (rows, rail_len)
}

pub(crate) fn resolve_rail_gap_slot(
    rows: &[RailHitRow],
    rail_len: usize,
    pos_y: f32,
) -> (Option<TabGroupId>, usize, Option<f32>) {
    for row in rows {
        let rect = match *row {
            RailHitRow::UngroupedTab { rect, .. }
            | RailHitRow::GroupHeader { rect, .. }
            | RailHitRow::GroupedTab { rect, .. } => rect,
        };
        let mid = (rect.min.y + rect.max.y) * 0.5;
        if pos_y < mid {
            return match *row {
                RailHitRow::UngroupedTab {
                    rail_index, rect, ..
                }
                | RailHitRow::GroupHeader {
                    rail_index, rect, ..
                } => (None, rail_index, Some(rect.min.y)),
                RailHitRow::GroupedTab {
                    group_id,
                    group_index,
                    rect,
                    ..
                } => (Some(group_id), group_index, Some(rect.min.y)),
            };
        }
    }
    let bottom_y = rows.last().map(|row| match *row {
        RailHitRow::UngroupedTab { rect, .. }
        | RailHitRow::GroupHeader { rect, .. }
        | RailHitRow::GroupedTab { rect, .. } => rect.max.y,
    });
    (None, rail_len, bottom_y)
}

fn evaluate_group_drop_target(
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
    state: &TabUiState,
    dragged_group: TabGroupId,
    pos: Point,
) -> DropEvaluation {
    let mut rail_index = 0usize;
    let mut pinned_prefix_len = 0usize;
    let mut in_pinned_prefix = true;
    let mut blocks: Vec<(usize, Rect)> = Vec::new();

    for &item in &state.rail_order {
        if item == RailItem::Group(dragged_group) {
            continue;
        }
        let idx = rail_index;
        rail_index += 1;

        let is_pinned_ungrouped = match item {
            RailItem::Tab(tab_id) => state.snapshots.iter().any(|s| s.id == tab_id && s.pinned),
            RailItem::Group(_) => false,
        };
        if in_pinned_prefix && is_pinned_ungrouped {
            pinned_prefix_len += 1;
        } else {
            in_pinned_prefix = false;
        }

        let block_rect = match item {
            RailItem::Tab(tab_id) => tab_rects.get(&tab_id).copied(),
            RailItem::Group(group_id) => {
                let mut rect = group_header_rects.get(&group_id).copied();
                let is_collapsed = state
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .is_some_and(|g| g.collapsed);
                if !is_collapsed {
                    for snap in &state.snapshots {
                        if snap.group_id != Some(group_id) {
                            continue;
                        }
                        if let Some(&member_rect) = tab_rects.get(&snap.id) {
                            rect = Some(match rect {
                                Some(existing) => Rect {
                                    min: Point::new(
                                        existing.min.x.min(member_rect.min.x),
                                        existing.min.y.min(member_rect.min.y),
                                    ),
                                    max: Point::new(
                                        existing.max.x.max(member_rect.max.x),
                                        existing.max.y.max(member_rect.max.y),
                                    ),
                                },
                                None => member_rect,
                            });
                        }
                    }
                }
                rect
            }
        };

        if let Some(rect) = block_rect {
            blocks.push((idx, rect));
        }
    }

    let filtered_rail_len = rail_index;
    let mut last_pinned_max_y = None;
    let mut last_unpinned_max_y = None;

    for &(idx, rect) in &blocks {
        if idx < pinned_prefix_len {
            last_pinned_max_y = Some(rect.max.y);
            continue;
        }
        last_unpinned_max_y = Some(rect.max.y);
        let mid = (rect.min.y + rect.max.y) * 0.5;
        if pos.y < mid {
            return DropEvaluation {
                target: TabDropTarget::GroupReorder { index: idx },
                indicator_y: Some(rect.min.y),
                dwell_deadline: None,
            };
        }
    }

    DropEvaluation {
        target: TabDropTarget::GroupReorder {
            index: filtered_rail_len,
        },
        indicator_y: last_unpinned_max_y.or(last_pinned_max_y),
        dwell_deadline: None,
    }
}

fn evaluate_drop_target(
    tab_rects: &HashMap<TabId, Rect>,
    group_header_rects: &HashMap<TabGroupId, Rect>,
    state: &TabUiState,
    session: &mut DragSession,
    pos: Point,
    now: Instant,
) -> DropEvaluation {
    let dragged_tab = match session.dragged {
        DraggedRailItem::Tab(tab_id) => tab_id,
        DraggedRailItem::Group(group_id) => {
            session.hover_merge = None;
            return evaluate_group_drop_target(tab_rects, group_header_rects, state, group_id, pos);
        }
    };
    let (rows, filtered_rail_len) =
        collect_rail_hit_rows(state, tab_rects, group_header_rects, Some(dragged_tab));

    // 1. Check direct vertical containment in a mounted row or group header.
    for row in &rows {
        match *row {
            RailHitRow::GroupHeader { group_id, rect, .. }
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
            RailHitRow::UngroupedTab {
                tab_id,
                rail_index,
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
                        rail_index
                    } else {
                        rail_index + 1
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
                let insert_idx = if before { rail_index } else { rail_index + 1 };
                return DropEvaluation {
                    target: TabDropTarget::UngroupedInsert { index: insert_idx },
                    indicator_y: Some(if before { rect.min.y } else { rect.max.y }),
                    dwell_deadline: None,
                };
            }
            RailHitRow::GroupedTab {
                group_id,
                group_index,
                rect,
                ..
            } if pos.y >= rect.min.y && pos.y <= rect.max.y => {
                session.hover_merge = None;
                let mid = (rect.min.y + rect.max.y) * 0.5;
                let before = pos.y < mid;
                let insert_idx = if before { group_index } else { group_index + 1 };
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
    let (group_id, index, indicator_y) = resolve_rail_gap_slot(&rows, filtered_rail_len, pos.y);
    let target = match group_id {
        Some(group_id) => TabDropTarget::GroupInsert {
            group_id,
            index: Some(index),
        },
        None => TabDropTarget::UngroupedInsert { index },
    };
    DropEvaluation {
        target,
        indicator_y,
        dwell_deadline: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_model::{PaneBinding, PaneId, SessionId};
    use crate::tab_rail::view::RailPresentation;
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
            custom_title: None,
            color_tag: None,
            pinned: false,
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: crate::tab_model::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: ExternalDrawId::new(id),
            active: id == 1,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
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
        let (changed, rem) = drag.advance_dwell(t0 + Duration::from_millis(200));
        assert!(!changed);
        assert_eq!(rem, Some(deadline));

        // Past deadline: promotes to MergeWithTab.
        let (changed, rem) = drag.advance_dwell(deadline);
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

    fn rect_y(min_y: f32, max_y: f32) -> Rect {
        Rect {
            min: Point::new(0.0, min_y),
            max: Point::new(180.0, max_y),
        }
    }

    fn group(id: u64, collapsed: bool) -> TabGroupSnapshot {
        TabGroupSnapshot {
            id: TabGroupId(id),
            name: format!("G{id}"),
            collapsed,
            persistent: false,
            default_directory: None,
            color_tag: None,
        }
    }

    #[test]
    fn group_drag_threshold_indivisible_block_midpoint_and_pinned_clamping() {
        let drag = TabDragController::new();
        let g1 = TabGroupId(1);
        let g2 = TabGroupId(2);
        let g3 = TabGroupId(3);

        // Layout:
        // [0] Pinned ungrouped tab 1:      0..34
        // [1] Expanded group g1: header   38..68, members tab 2 (72..106), tab 3 (110..144) -> block 38..144, mid=91
        // [2] Collapsed group g2: header 148..178
        // [3] Dragged group g3: header   182..212
        drag.set_tab_rect(TabId(1), rect_y(0.0, 34.0));
        drag.set_group_header_rect(g1, rect_y(38.0, 68.0));
        drag.set_tab_rect(TabId(2), rect_y(72.0, 106.0));
        drag.set_tab_rect(TabId(3), rect_y(110.0, 144.0));
        drag.set_group_header_rect(g2, rect_y(148.0, 178.0));
        drag.set_group_header_rect(g3, rect_y(182.0, 212.0));

        let mut pinned_tab = snap(1, None);
        pinned_tab.pinned = true;
        let state = TabUiState {
            snapshots: vec![pinned_tab, snap(2, Some(1)), snap(3, Some(1))],
            groups: vec![group(1, false), group(2, true), group(3, false)],
            rail_order: vec![
                RailItem::Tab(TabId(1)),
                RailItem::Group(g1),
                RailItem::Group(g2),
                RailItem::Group(g3),
            ],
            active_bridge: None,
            layout: None,
            presentation: RailPresentation::Expanded,
        };

        let t0 = Instant::now();
        drag.begin_group_press(1, g3, Point::new(50.0, 197.0));
        // Below 6 dp threshold does not start drag.
        assert!(
            drag.update_move(1, Point::new(50.0, 193.0), &state, t0)
                .is_none()
        );
        assert!(!drag.is_dragging());

        // Drag above pinned tab 1 clamps to pinned_prefix_len (1) and g1's top edge (38.0).
        assert!(
            drag.update_move(1, Point::new(50.0, 5.0), &state, t0)
                .is_none()
        );
        assert!(drag.is_dragging());
        assert_eq!(
            *drag.visual().read(),
            Some(TabDragVisual {
                dragged: DraggedRailItem::Group(g3),
                target: TabDropTarget::GroupReorder { index: 1 },
                indicator_y: Some(38.0),
            })
        );

        // Hover over upper half of g1's member tab 2 (y=80 < block mid 91) still snaps BEFORE g1.
        assert!(
            drag.update_move(1, Point::new(50.0, 80.0), &state, t0)
                .is_none()
        );
        assert_eq!(
            *drag.visual().read(),
            Some(TabDragVisual {
                dragged: DraggedRailItem::Group(g3),
                target: TabDropTarget::GroupReorder { index: 1 },
                indicator_y: Some(38.0),
            })
        );

        // Hover over lower half of g1's block (y=120 >= mid 91) snaps to index 2 (before g2 at 148.0).
        assert!(
            drag.update_move(1, Point::new(50.0, 120.0), &state, t0)
                .is_none()
        );
        assert_eq!(
            *drag.visual().read(),
            Some(TabDragVisual {
                dragged: DraggedRailItem::Group(g3),
                target: TabDropTarget::GroupReorder { index: 2 },
                indicator_y: Some(148.0),
            })
        );

        // Dwell timer is a no-op during group drags.
        assert_eq!(
            drag.advance_dwell(t0 + Duration::from_secs(1)),
            (false, None)
        );

        // Release below collapsed g2's midpoint (y=170 >= 163) emits MoveGroup index 3.
        let cmd = drag
            .finish_release(1, Point::new(50.0, 170.0), &state, t0)
            .expect("group move command");
        assert_eq!(
            cmd,
            TabGroupCommand::MoveGroup {
                group_id: g3,
                index: 3,
            }
        );
        assert!(drag.visual().read().is_none());
    }

    #[test]
    fn group_drag_clamps_after_only_pinned_tabs_and_prunes_when_group_removed() {
        let drag = TabDragController::new();
        let g1 = TabGroupId(1);
        drag.set_tab_rect(TabId(1), rect_y(0.0, 34.0));
        drag.set_group_header_rect(g1, rect_y(38.0, 68.0));

        let mut pinned_tab = snap(1, None);
        pinned_tab.pinned = true;
        let state = TabUiState {
            snapshots: vec![pinned_tab],
            groups: vec![group(1, false)],
            rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Group(g1)],
            active_bridge: None,
            layout: None,
            presentation: RailPresentation::Expanded,
        };

        let t0 = Instant::now();
        drag.begin_group_press(1, g1, Point::new(50.0, 50.0));
        drag.update_move(1, Point::new(50.0, 4.0), &state, t0);
        assert_eq!(
            *drag.visual().read(),
            Some(TabDragVisual {
                dragged: DraggedRailItem::Group(g1),
                target: TabDropTarget::GroupReorder { index: 1 },
                indicator_y: Some(34.0),
            })
        );

        // Removing the dragged group cancels the active drag and clears visual state.
        drag.prune_rects(&state.snapshots, &[]);
        assert!(!drag.is_dragging());
        assert!(drag.visual().read().is_none());
    }
}
