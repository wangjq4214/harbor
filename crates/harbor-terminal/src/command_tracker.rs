//! Primary-buffer bounded OSC 133 command-anchor tracking and navigation.

use std::collections::VecDeque;

use crate::content_anchor::{
    AnchorMutation, AnchorMutationBatch, ContentAnchor, ContentProjection,
};
use crate::events::{CommandStatus, ShellIntegrationMarker};
use crate::model::SelectionBounds;
use crate::selection_model::GenPos;

/// Maximum number of retained primary-buffer command records per session.
pub(crate) const MAX_COMMAND_RECORDS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommandLifecycle {
    Prompting,
    Running,
    Finished(Option<i32>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TrackedAnchor {
    anchor: ContentAnchor,
    /// Index into `BufferState::anchor_mutations` when captured mid-batch.
    /// `None` once the anchor has been reconciled against a completed batch.
    batch_mutation_start: Option<usize>,
}

impl TrackedAnchor {
    fn new(anchor: ContentAnchor, mutation_len: usize) -> Self {
        Self {
            anchor,
            batch_mutation_start: Some(mutation_len),
        }
    }

    fn apply_pending_mutations(&self, mutations: &AnchorMutationBatch) -> Option<ContentAnchor> {
        let mut current = self.anchor;
        let start = self.batch_mutation_start;
        for (index, mutation) in mutations.iter().enumerate() {
            if matches!(mutation, AnchorMutation::InvalidateAll) {
                return None;
            }
            if let Some(s) = start
                && (index < s || matches!(mutation, AnchorMutation::Replace { .. }))
            {
                continue;
            }
            // Appending at a command boundary (old_count == 0, anchor.offset == start)
            // happens when a later prompt/output is written after C/D on the same line;
            // keep the boundary before the newly written text.
            if let AnchorMutation::Replace {
                line_id,
                start: rep_start,
                old_count: 0,
                ..
            } = mutation
                && current.line_id == line_id
                && current.offset == rep_start
            {
                continue;
            }
            current = mutation.apply(current)?;
        }
        Some(current)
    }

    fn reconcile(
        self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) -> Option<Self> {
        let adjusted = self.apply_pending_mutations(mutations)?;
        projection.resolve_cursor(adjusted)?;
        Some(Self {
            anchor: adjusted,
            batch_mutation_start: None,
        })
    }

    fn reproject_for_resize(
        self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) -> Option<Self> {
        let adjusted = self.apply_pending_mutations(mutations)?;
        let projected = projection.resolve_cursor(adjusted)?;
        let refreshed = projection.cursor_anchor(projected.pos, projected.pending_wrap)?;
        Some(Self {
            anchor: refreshed,
            batch_mutation_start: None,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CommandRecord {
    id: u64,
    prompt_start: Option<TrackedAnchor>,
    prompt_end: Option<TrackedAnchor>,
    output_start: Option<TrackedAnchor>,
    output_end: Option<TrackedAnchor>,
    output_evicted: bool,
    state: CommandLifecycle,
}

impl CommandRecord {
    fn new(id: u64) -> Self {
        Self {
            id,
            prompt_start: None,
            prompt_end: None,
            output_start: None,
            output_end: None,
            output_evicted: false,
            state: CommandLifecycle::Prompting,
        }
    }

    fn has_any_anchor(&self) -> bool {
        self.prompt_start.is_some()
            || self.prompt_end.is_some()
            || self.output_start.is_some()
            || self.output_end.is_some()
    }

    fn prompt_anchor(&self) -> Option<ContentAnchor> {
        self.prompt_start
            .or(self.prompt_end)
            .map(|tracked| tracked.anchor)
    }

    fn transform_anchors(&mut self, mut f: impl FnMut(TrackedAnchor) -> Option<TrackedAnchor>) {
        let had_output_start = self.output_start.is_some();
        self.prompt_start = self.prompt_start.take().and_then(&mut f);
        self.prompt_end = self.prompt_end.take().and_then(&mut f);
        self.output_start = self.output_start.take().and_then(&mut f);
        self.output_end = self.output_end.take().and_then(&mut f);
        if had_output_start && self.output_start.is_none() {
            self.output_evicted = true;
        }
    }

    fn reconcile_with(
        &mut self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
        for_resize: bool,
    ) {
        self.transform_anchors(|tracked| {
            if for_resize {
                tracked.reproject_for_resize(mutations, projection)
            } else {
                tracked.reconcile(mutations, projection)
            }
        });
    }

    fn earliest_pos(&self, projection: &ContentProjection) -> Option<GenPos> {
        self.prompt_start
            .or(self.prompt_end)
            .or(self.output_start)
            .or(self.output_end)
            .and_then(|tracked| projection.resolve_cursor(tracked.anchor))
            .map(|projected| projected.pos)
    }

    fn latest_pos(&self, projection: &ContentProjection, live_cursor: GenPos) -> Option<GenPos> {
        if let Some(end) = self.output_end {
            return projection
                .resolve_cursor(end.anchor)
                .map(|projected| projected.pos);
        }
        if self.state == CommandLifecycle::Running {
            return Some(live_cursor);
        }
        self.output_start
            .or(self.prompt_end)
            .or(self.prompt_start)
            .and_then(|tracked| projection.resolve_cursor(tracked.anchor))
            .map(|projected| projected.pos)
    }

    fn has_executed(&self) -> bool {
        self.output_start.is_some()
            || self.output_evicted
            || matches!(
                self.state,
                CommandLifecycle::Running | CommandLifecycle::Finished(_)
            )
    }
}

/// Bounded per-session primary-buffer OSC 133 command tracker.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommandTracker {
    records: VecDeque<CommandRecord>,
    focused_command_id: Option<u64>,
    latest_status: Option<CommandStatus>,
    next_id: u64,
}

impl CommandTracker {
    pub(crate) fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn record_count(&self) -> usize {
        self.records.len()
    }

    #[cfg(test)]
    pub(crate) fn focused_command_id(&self) -> Option<u64> {
        self.focused_command_id
    }

    pub(crate) fn latest_status(&self) -> Option<CommandStatus> {
        self.latest_status
    }

    pub(crate) fn reset(&mut self) {
        self.records.clear();
        self.focused_command_id = None;
        self.latest_status = None;
    }

    pub(crate) fn clear_records_preserving_status(&mut self) {
        self.records.clear();
        self.focused_command_id = None;
    }

    fn push_record(&mut self) -> &mut CommandRecord {
        if self.records.len() >= MAX_COMMAND_RECORDS
            && let Some(evicted) = self.records.pop_front()
            && self.focused_command_id == Some(evicted.id)
        {
            self.focused_command_id = None;
        }
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.records.push_back(CommandRecord::new(id));
        self.records.back_mut().expect("just pushed record")
    }

    pub(crate) fn record_marker(
        &mut self,
        marker: ShellIntegrationMarker,
        cursor_anchor: Option<ContentAnchor>,
        mutation_len: usize,
    ) {
        let tracked = cursor_anchor.map(|anchor| TrackedAnchor::new(anchor, mutation_len));
        match marker {
            ShellIntegrationMarker::PromptStart => {
                let record = self.push_record();
                record.prompt_start = tracked;
            }
            ShellIntegrationMarker::PromptEnd => {
                let record = match self.records.back_mut() {
                    Some(last) if last.state == CommandLifecycle::Prompting => last,
                    _ => self.push_record(),
                };
                record.prompt_end = tracked;
            }
            ShellIntegrationMarker::CommandExecuted => {
                self.focused_command_id = None;
                self.latest_status = Some(CommandStatus::Running);
                let record = match self.records.back_mut() {
                    Some(last) if last.state == CommandLifecycle::Prompting => last,
                    _ => self.push_record(),
                };
                record.output_start = tracked;
                record.output_evicted = false;
                record.state = CommandLifecycle::Running;
            }
            ShellIntegrationMarker::CommandFinished(code) => {
                self.latest_status = Some(CommandStatus::Finished(code));
                if let Some(last) = self.records.back_mut()
                    && !matches!(last.state, CommandLifecycle::Finished(_))
                {
                    last.output_end = tracked;
                    last.state = CommandLifecycle::Finished(code);
                }
            }
        }
    }

    pub(crate) fn reconcile(
        &mut self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) {
        if self.records.is_empty() {
            return;
        }
        for record in &mut self.records {
            record.reconcile_with(mutations, projection, false);
        }
        self.prune_empty_records();
    }

    pub(crate) fn prune_to_projection(&mut self, projection: &ContentProjection) {
        if self.records.is_empty() {
            return;
        }
        for record in &mut self.records {
            record.transform_anchors(|tracked| {
                projection.resolve_cursor(tracked.anchor).map(|_| tracked)
            });
        }
        self.prune_empty_records();
    }

    pub(crate) fn reprojected(
        &self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) -> Self {
        let mut cloned = self.clone();
        if cloned.records.is_empty() {
            return cloned;
        }
        for record in &mut cloned.records {
            record.reconcile_with(mutations, projection, true);
        }
        cloned.prune_empty_records();
        cloned
    }

    fn prune_empty_records(&mut self) {
        self.records.retain(|record| record.has_any_anchor());
        if let Some(focused) = self.focused_command_id
            && !self.records.iter().any(|record| record.id == focused)
        {
            self.focused_command_id = None;
        }
    }

    fn navigable_indices(&self) -> Vec<usize> {
        self.records
            .iter()
            .enumerate()
            .filter_map(|(idx, record)| record.prompt_anchor().map(|_| idx))
            .collect()
    }

    pub(crate) fn navigate_previous(
        &mut self,
        projection: &ContentProjection,
        live_cursor: GenPos,
    ) -> Option<(ContentAnchor, bool)> {
        let navigable = self.navigable_indices();
        if navigable.is_empty() {
            self.focused_command_id = None;
            return None;
        }

        let target_idx = match self.focused_command_id {
            Some(focused_id) => {
                let pos = navigable
                    .iter()
                    .position(|&idx| self.records[idx].id == focused_id);
                match pos {
                    Some(0) => navigable[0],
                    Some(p) => navigable[p - 1],
                    None => *navigable.last().expect("non-empty navigable"),
                }
            }
            None => navigable
                .iter()
                .rev()
                .copied()
                .find(|&idx| {
                    self.records[idx]
                        .prompt_anchor()
                        .and_then(|anchor| projection.resolve_cursor(anchor))
                        .is_some_and(|pos| pos.pos.generation < live_cursor.generation)
                })
                .unwrap_or_else(|| *navigable.last().expect("non-empty navigable")),
        };

        let target = &self.records[target_idx];
        let focus_changed = self.focused_command_id != Some(target.id);
        self.focused_command_id = Some(target.id);
        target.prompt_anchor().map(|anchor| (anchor, focus_changed))
    }

    pub(crate) fn navigate_next(&mut self) -> Option<(ContentAnchor, bool)> {
        let focused_id = self.focused_command_id?;
        let navigable = self.navigable_indices();
        if navigable.is_empty() {
            self.focused_command_id = None;
            return None;
        }

        let pos = navigable
            .iter()
            .position(|&idx| self.records[idx].id == focused_id)?;
        let target_idx = navigable[(pos + 1).min(navigable.len() - 1)];
        let target = &self.records[target_idx];
        let focus_changed = self.focused_command_id != Some(target.id);
        self.focused_command_id = Some(target.id);
        target.prompt_anchor().map(|anchor| (anchor, focus_changed))
    }

    pub(crate) fn resolve_output_range(
        &self,
        projection: &ContentProjection,
        selection: Option<SelectionBounds>,
        live_cursor: GenPos,
        live_pending_wrap: bool,
    ) -> Option<(GenPos, GenPos)> {
        let target = if let Some(focused_id) = self.focused_command_id {
            self.records.iter().find(|r| r.id == focused_id)?
        } else if let Some(sel) = selection {
            let sel_start = GenPos::new(sel.start_row, sel.start_col);
            let sel_end = GenPos::new(sel.end_row, sel.end_col);
            self.records
                .iter()
                .rev()
                .find(|record| {
                    let Some(cmd_start) = record.earliest_pos(projection) else {
                        return false;
                    };
                    let Some(cmd_end) = record.latest_pos(projection, live_cursor) else {
                        return false;
                    };
                    let (lo, hi) = if cmd_start <= cmd_end {
                        (cmd_start, cmd_end)
                    } else {
                        (cmd_end, cmd_start)
                    };
                    lo <= sel_end && sel_start <= hi
                })
                .or_else(|| self.records.iter().rev().find(|r| r.has_executed()))?
        } else {
            self.records.iter().rev().find(|r| r.has_executed())?
        };

        self.project_record_output_range(target, projection, live_cursor, live_pending_wrap)
    }

    pub(crate) fn resolve_latest_output_range(
        &self,
        projection: &ContentProjection,
        live_cursor: GenPos,
        live_pending_wrap: bool,
    ) -> Option<(GenPos, GenPos)> {
        let target = self.records.iter().rev().find(|r| r.has_executed())?;
        self.project_record_output_range(target, projection, live_cursor, live_pending_wrap)
    }

    fn project_record_output_range(
        &self,
        target: &CommandRecord,
        projection: &ContentProjection,
        live_cursor: GenPos,
        live_pending_wrap: bool,
    ) -> Option<(GenPos, GenPos)> {
        if target.output_evicted {
            return None;
        }
        let start_anchor = target.output_start?.anchor;
        let start_proj = projection.resolve_cursor(start_anchor)?;
        let start = match projection.is_at_or_after_line_end(start_anchor) {
            Some((true, last_gen)) => GenPos::new(last_gen.saturating_add(1), 0),
            _ => start_proj.pos,
        };

        let (end_pos, end_pending_wrap) = if let Some(end_tracked) = target.output_end {
            let projected = projection.resolve_cursor(end_tracked.anchor)?;
            (projected.pos, projected.pending_wrap)
        } else if target.state == CommandLifecycle::Running {
            (live_cursor, live_pending_wrap)
        } else {
            return None;
        };

        let last_col = projection.cols().saturating_sub(1);
        let end = if end_pending_wrap {
            GenPos::new(end_pos.generation, last_col)
        } else if end_pos.col == 0 {
            let prev_gen = end_pos.generation.checked_sub(1)?;
            GenPos::new(prev_gen, last_col)
        } else {
            GenPos::new(end_pos.generation, end_pos.col - 1)
        };

        (start <= end).then_some((start, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::Screen;

    #[test]
    fn tracker_bounds_records_at_256_and_clears_evicted_focus() {
        let screen = Screen::new(4, 20);
        let mut tracker = CommandTracker::default();
        let proj = screen.content_projection().unwrap();
        let anchor = proj.cursor_anchor(GenPos::new(0, 0), false);

        for i in 0..260 {
            tracker.record_marker(ShellIntegrationMarker::PromptStart, anchor, 0);
            tracker.record_marker(ShellIntegrationMarker::CommandExecuted, anchor, 0);
            tracker.record_marker(ShellIntegrationMarker::CommandFinished(Some(i)), anchor, 0);
        }
        assert_eq!(tracker.record_count(), MAX_COMMAND_RECORDS);
        assert_eq!(
            tracker.latest_status(),
            Some(CommandStatus::Finished(Some(259)))
        );

        // Focus the oldest retained record (index 0 -> id 5), then push one more to evict it.
        tracker.focused_command_id = Some(tracker.records.front().unwrap().id);
        assert!(tracker.focused_command_id().is_some());
        tracker.record_marker(ShellIntegrationMarker::PromptStart, anchor, 0);
        assert_eq!(tracker.record_count(), MAX_COMMAND_RECORDS);
        assert_eq!(tracker.focused_command_id(), None);
    }
}
