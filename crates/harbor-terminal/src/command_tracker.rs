//! Primary-buffer bounded OSC 133 command-anchor tracking and navigation.

use std::collections::VecDeque;
use std::time::Instant;

use crate::content_anchor::{
    AnchorMutation, AnchorMutationBatch, ContentAnchor, ContentProjection,
};
use crate::events::{CommandStatus, ShellIntegrationMarker};
use crate::model::SelectionBounds;
use crate::selection_model::GenPos;
use crate::types::{
    CommandDurationStatus, CommandMarkKind, ScrollbarCommandMark, VisibleCommandDuration,
};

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
    started_at: Option<Instant>,
    duration_ms: Option<u64>,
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
            started_at: None,
            duration_ms: None,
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

/// Active scrolled-past OSC 133 command eligible for a sticky prompt header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StickyPromptMatch {
    pub(crate) command_id: u64,
    pub(crate) prompt_start_gen: u64,
    pub(crate) command_last_gen: u64,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) duration_status: Option<CommandDurationStatus>,
}

fn duration_status_for_code(code: Option<i32>) -> CommandDurationStatus {
    match code {
        Some(0) => CommandDurationStatus::Pass,
        Some(_) => CommandDurationStatus::Fail,
        None => CommandDurationStatus::Neutral,
    }
}

/// Bounded per-session primary-buffer OSC 133 command tracker.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommandTracker {
    records: VecDeque<CommandRecord>,
    focused_command_id: Option<u64>,
    latest_status: Option<CommandStatus>,
    latest_duration_ms: Option<u64>,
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

    pub(crate) fn latest_duration_ms(&self) -> Option<u64> {
        self.latest_duration_ms
    }

    pub(crate) fn reset(&mut self) {
        self.records.clear();
        self.focused_command_id = None;
        self.latest_status = None;
        self.latest_duration_ms = None;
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

    #[cfg(test)]
    pub(crate) fn record_marker(
        &mut self,
        marker: ShellIntegrationMarker,
        cursor_anchor: Option<ContentAnchor>,
        mutation_len: usize,
    ) {
        self.record_marker_at(marker, cursor_anchor, mutation_len, Instant::now());
    }

    pub(crate) fn record_marker_at(
        &mut self,
        marker: ShellIntegrationMarker,
        cursor_anchor: Option<ContentAnchor>,
        mutation_len: usize,
        now: Instant,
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
                self.latest_duration_ms = None;
                let record = match self.records.back_mut() {
                    Some(last) if last.state == CommandLifecycle::Prompting => last,
                    _ => self.push_record(),
                };
                record.output_start = tracked;
                record.output_evicted = false;
                record.state = CommandLifecycle::Running;
                record.started_at = Some(now);
                record.duration_ms = None;
            }
            ShellIntegrationMarker::CommandFinished(code) => {
                self.latest_status = Some(CommandStatus::Finished(code));
                if let Some(last) = self.records.back_mut()
                    && !matches!(last.state, CommandLifecycle::Finished(_))
                {
                    let duration_ms = last.started_at.map(|started| {
                        now.saturating_duration_since(started)
                            .as_millis()
                            .min(u128::from(u64::MAX)) as u64
                    });
                    last.output_end = tracked;
                    last.state = CommandLifecycle::Finished(code);
                    last.duration_ms = duration_ms;
                    self.latest_duration_ms = duration_ms;
                } else {
                    self.latest_duration_ms = None;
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

    fn failed_indices(&self) -> Vec<usize> {
        self.records
            .iter()
            .enumerate()
            .filter_map(|(idx, record)| {
                (matches!(record.state, CommandLifecycle::Finished(Some(code)) if code != 0)
                    && record.prompt_anchor().is_some())
                .then_some(idx)
            })
            .collect()
    }

    pub(crate) fn navigate_previous_failed(
        &mut self,
        projection: &ContentProjection,
        live_cursor: GenPos,
    ) -> Option<(ContentAnchor, bool)> {
        let failed = self.failed_indices();
        if failed.is_empty() {
            return None;
        }

        let target_idx = match self.focused_command_id {
            Some(focused_id) => {
                match self
                    .records
                    .iter()
                    .position(|record| record.id == focused_id)
                {
                    Some(focused_idx) => failed
                        .iter()
                        .rev()
                        .copied()
                        .find(|&idx| idx < focused_idx)
                        .unwrap_or(failed[0]),
                    None => *failed.last().expect("non-empty failed"),
                }
            }
            None => failed
                .iter()
                .rev()
                .copied()
                .find(|&idx| {
                    self.records[idx]
                        .prompt_anchor()
                        .and_then(|anchor| projection.resolve_cursor(anchor))
                        .is_some_and(|pos| pos.pos.generation < live_cursor.generation)
                })
                .unwrap_or_else(|| *failed.last().expect("non-empty failed")),
        };

        let target = &self.records[target_idx];
        let focus_changed = self.focused_command_id != Some(target.id);
        self.focused_command_id = Some(target.id);
        target.prompt_anchor().map(|anchor| (anchor, focus_changed))
    }

    pub(crate) fn navigate_next_failed(&mut self) -> Option<(ContentAnchor, bool)> {
        let focused_id = self.focused_command_id?;
        let failed = self.failed_indices();
        if failed.is_empty() {
            return None;
        }

        let focused_idx = self
            .records
            .iter()
            .position(|record| record.id == focused_id)?;
        let target_idx = failed
            .iter()
            .copied()
            .find(|&idx| idx > focused_idx)
            .unwrap_or_else(|| *failed.last().expect("non-empty failed"));
        let target = &self.records[target_idx];
        let focus_changed = self.focused_command_id != Some(target.id);
        self.focused_command_id = Some(target.id);
        target.prompt_anchor().map(|anchor| (anchor, focus_changed))
    }

    pub(crate) fn focus_command(&mut self, command_id: u64) -> Option<(ContentAnchor, bool)> {
        let target = self.records.iter().find(|record| record.id == command_id)?;
        let anchor = target.prompt_anchor()?;
        let focus_changed = self.focused_command_id != Some(command_id);
        self.focused_command_id = Some(command_id);
        Some((anchor, focus_changed))
    }

    pub(crate) fn scrollbar_mark_targets(
        &self,
        projection: &ContentProjection,
    ) -> Vec<(u64, ScrollbarCommandMark)> {
        self.records
            .iter()
            .filter_map(|record| {
                let kind = match record.state {
                    CommandLifecycle::Finished(Some(0)) => CommandMarkKind::Pass,
                    CommandLifecycle::Finished(Some(_)) => CommandMarkKind::Fail,
                    CommandLifecycle::Prompting
                    | CommandLifecycle::Running
                    | CommandLifecycle::Finished(None) => return None,
                };
                let anchor = record.prompt_anchor()?;
                let projected = projection.resolve_cursor(anchor)?;
                Some((
                    record.id,
                    ScrollbarCommandMark {
                        generation: projected.pos.generation,
                        kind,
                    },
                ))
            })
            .collect()
    }

    pub(crate) fn scrollbar_marks(
        &self,
        projection: &ContentProjection,
    ) -> Vec<ScrollbarCommandMark> {
        self.scrollbar_mark_targets(projection)
            .into_iter()
            .map(|(_, mark)| mark)
            .collect()
    }

    pub(crate) fn resolve_sticky_prompt(
        &self,
        projection: &ContentProjection,
        view_top_gen: u64,
        live_cursor: GenPos,
    ) -> Option<StickyPromptMatch> {
        for (idx, record) in self.records.iter().enumerate().rev() {
            if !record.has_executed() || record.output_evicted {
                continue;
            }
            let Some(prompt_anchor) = record.prompt_anchor() else {
                continue;
            };
            let Some(prompt_start_proj) = projection.resolve_cursor(prompt_anchor) else {
                continue;
            };
            let prompt_start_gen = prompt_start_proj.pos.generation;
            if prompt_start_gen >= view_top_gen {
                continue;
            }

            let prompt_end_gen = record
                .prompt_end
                .and_then(|tracked| projection.resolve_cursor(tracked.anchor))
                .map(|proj| proj.pos.generation);

            let (output_first_gen, mut command_last_gen) =
                if let Some(out_start) = record.output_start {
                    let Some(out_proj) = projection.resolve_cursor(out_start.anchor) else {
                        continue;
                    };
                    let (at_line_end, output_first_gen) =
                        match projection.is_at_or_after_line_end(out_start.anchor) {
                            Some((true, last_gen)) => (true, last_gen.saturating_add(1)),
                            _ => (false, out_proj.pos.generation),
                        };
                    let cmd_last = if output_first_gen > prompt_start_gen
                        && (out_proj.pos.col == 0 || at_line_end)
                    {
                        output_first_gen - 1
                    } else {
                        out_proj.pos.generation.max(prompt_start_gen)
                    };
                    (output_first_gen, cmd_last)
                } else {
                    let cmd_last = prompt_end_gen
                        .unwrap_or(prompt_start_gen)
                        .max(prompt_start_gen);
                    (cmd_last.saturating_add(1), cmd_last)
                };

            if let Some(pe_gen) = prompt_end_gen
                && pe_gen < output_first_gen
            {
                command_last_gen = command_last_gen.max(pe_gen);
            }

            if command_last_gen >= view_top_gen || view_top_gen < output_first_gen {
                continue;
            }

            let mut output_end_gen = if let Some(end_tracked) = record.output_end {
                let Some(end_proj) = projection.resolve_cursor(end_tracked.anchor) else {
                    continue;
                };
                if end_proj.pending_wrap || end_proj.pos.col > 0 {
                    end_proj.pos.generation
                } else {
                    let Some(prev_gen) = end_proj.pos.generation.checked_sub(1) else {
                        continue;
                    };
                    prev_gen
                }
            } else if record.state == CommandLifecycle::Running {
                live_cursor.generation
            } else {
                continue;
            };

            if let Some(next_record) = self.records.get(idx + 1)
                && let Some(next_pos) = next_record.earliest_pos(projection)
            {
                let Some(capped) = next_pos.generation.checked_sub(1) else {
                    continue;
                };
                output_end_gen = output_end_gen.min(capped);
            }

            if output_first_gen <= output_end_gen && view_top_gen <= output_end_gen {
                let (duration_ms, duration_status) = match (record.state, record.duration_ms) {
                    (CommandLifecycle::Finished(code), Some(ms)) => {
                        (Some(ms), Some(duration_status_for_code(code)))
                    }
                    _ => (None, None),
                };
                return Some(StickyPromptMatch {
                    command_id: record.id,
                    prompt_start_gen,
                    command_last_gen,
                    duration_ms,
                    duration_status,
                });
            }
        }
        None
    }

    pub(crate) fn visible_command_durations(
        &self,
        projection: &ContentProjection,
        view_start_gen: u64,
        rows: usize,
        is_blank_row: impl Fn(u64) -> bool,
    ) -> Vec<VisibleCommandDuration> {
        if rows == 0 || self.records.is_empty() {
            return Vec::new();
        }
        let view_end_gen = view_start_gen.saturating_add(rows as u64);
        let mut by_row = std::collections::BTreeMap::<usize, VisibleCommandDuration>::new();
        for record in &self.records {
            let CommandLifecycle::Finished(code) = record.state else {
                continue;
            };
            let Some(duration_ms) = record.duration_ms else {
                continue;
            };
            let Some(prompt_anchor) = record.prompt_anchor() else {
                continue;
            };
            let Some(prompt_start_proj) = projection.resolve_cursor(prompt_anchor) else {
                continue;
            };
            let prompt_start_gen = prompt_start_proj.pos.generation;
            let mut target_gen = prompt_start_gen;
            if let Some(pe_gen) = record
                .prompt_end
                .and_then(|tracked| projection.resolve_cursor(tracked.anchor))
                .map(|proj| proj.pos.generation)
                && pe_gen > prompt_start_gen
                && let Some(first_non_blank) =
                    (prompt_start_gen..=pe_gen).find(|&generation| !is_blank_row(generation))
            {
                target_gen = first_non_blank;
            }
            if target_gen < view_start_gen || target_gen >= view_end_gen {
                continue;
            }
            let row = (target_gen - view_start_gen) as usize;
            if row < rows {
                by_row.insert(
                    row,
                    VisibleCommandDuration {
                        row,
                        duration_ms,
                        status: duration_status_for_code(code),
                    },
                );
            }
        }
        by_row.into_values().collect()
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

    #[test]
    fn scrollbar_marks_emit_only_explicit_pass_and_fail_exit_codes() {
        let mut screen = Screen::new(6, 20);
        let put_cmd = |screen: &mut Screen, cmd: &str, exit: Option<Option<i32>>| {
            screen.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
            for ch in cmd.chars() {
                screen.write_char(ch);
            }
            screen.newline();
            screen.carriage_return();
            screen.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
            if let Some(code) = exit {
                screen
                    .record_shell_integration_marker(ShellIntegrationMarker::CommandFinished(code));
            }
        };

        put_cmd(&mut screen, "ok", Some(Some(0)));
        put_cmd(&mut screen, "bad", Some(Some(2)));
        put_cmd(&mut screen, "none", Some(None));
        put_cmd(&mut screen, "run", None);

        // Hidden while scroll_count == 0.
        assert_eq!(screen.scroll_count(), 0);
        assert!(screen.scrollbar_marks().is_empty());

        // Scroll past viewport height so scrollbar marks become visible.
        for _ in 0..4 {
            screen.newline();
            screen.carriage_return();
        }
        assert!(screen.scroll_count() > 0);
        let marks = screen.scrollbar_marks();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].kind, CommandMarkKind::Pass);
        assert_eq!(marks[1].kind, CommandMarkKind::Fail);
        assert_eq!(marks[0].generation, 0);
        assert_eq!(marks[1].generation, 1);

        // Prompt-only record produces no mark.
        screen.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        assert_eq!(screen.scrollbar_marks().len(), 2);
    }

    #[test]
    fn failed_navigation_clamps_shares_focus_and_supports_output_resolution() {
        let mut screen = Screen::new(4, 20);
        let mut record_cmd = |label: &str, out: &str, exit: Option<i32>| {
            screen.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
            for ch in label.chars() {
                screen.write_char(ch);
            }
            screen.newline();
            screen.carriage_return();
            screen.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
            for ch in out.chars() {
                screen.write_char(ch);
            }
            screen.newline();
            screen.carriage_return();
            screen.record_shell_integration_marker(ShellIntegrationMarker::CommandFinished(exit));
        };

        // Pass, Fail A, Pass, Fail B, Pass.
        record_cmd("p0", "o0", Some(0));
        record_cmd("fA", "err-A", Some(1));
        record_cmd("p1", "o1", Some(0));
        record_cmd("fB", "err-B", Some(2));
        record_cmd("p2", "o2", Some(0));

        let targets = screen.scrollbar_mark_targets();
        let fail_a_id = targets
            .iter()
            .find(|(_, m)| m.kind == CommandMarkKind::Fail)
            .unwrap()
            .0;
        let fail_b_id = targets
            .iter()
            .rev()
            .find(|(_, m)| m.kind == CommandMarkKind::Fail)
            .unwrap()
            .0;
        assert_ne!(fail_a_id, fail_b_id);

        // Unfocused next_failed is a safe no-op.
        assert!(!screen.next_failed_command());

        // Previous failed visits Fail B, then Fail A, then clamps at Fail A.
        assert!(screen.previous_failed_command());
        assert!(screen.previous_failed_command());
        assert!(!screen.previous_failed_command());

        // Shared focused_command_id targets Fail A for output extraction.
        let (start, end) = screen.resolve_command_output_range(None).unwrap();
        let text = screen.selected_text(SelectionBounds {
            start_row: start.generation,
            start_col: start.col,
            end_row: end.generation,
            end_col: end.col,
            mode: crate::model::SelectionMode::Linear,
        });
        assert_eq!(text, "err-A");

        // Next failed steps to Fail B, then clamps at Fail B.
        assert!(screen.next_failed_command());
        assert!(!screen.next_failed_command());
        let (start, end) = screen.resolve_command_output_range(None).unwrap();
        let text = screen.selected_text(SelectionBounds {
            start_row: start.generation,
            start_col: start.col,
            end_row: end.generation,
            end_col: end.col,
            mode: crate::model::SelectionMode::Linear,
        });
        assert_eq!(text, "err-B");

        // Focus command directly jumps back to Fail A.
        assert!(screen.focus_and_scroll_to_command(fail_a_id));
        let (start, end) = screen.resolve_command_output_range(None).unwrap();
        let text = screen.selected_text(SelectionBounds {
            start_row: start.generation,
            start_col: start.col,
            end_row: end.generation,
            end_col: end.col,
            mode: crate::model::SelectionMode::Linear,
        });
        assert_eq!(text, "err-A");
    }

    #[test]
    fn failed_navigation_is_noop_when_no_failed_commands_exist() {
        let mut screen = Screen::new(4, 20);
        screen.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        screen.record_shell_integration_marker(ShellIntegrationMarker::CommandFinished(Some(0)));
        assert!(!screen.previous_failed_command());
        assert!(!screen.next_failed_command());
    }

    fn write_text(screen: &mut Screen, text: &str) {
        for ch in text.chars() {
            screen.write_char(ch);
        }
    }

    #[test]
    fn sticky_prompt_respects_guards_multiline_cap_blank_trim_and_c_before_newline() {
        let mut screen = Screen::new(6, 30);
        // Leading blank spacer row, then 2-line prompt (line 1 + line 2), then C before \r\n.
        screen.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        screen.newline();
        screen.carriage_return();
        write_text(&mut screen, "top-prompt");
        screen.newline();
        screen.carriage_return();
        screen.record_shell_integration_marker(ShellIntegrationMarker::PromptEnd);
        write_text(&mut screen, "run-cmd");
        screen.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
        screen.newline();
        screen.carriage_return();
        for i in 0..10 {
            write_text(&mut screen, &format!("out-{i}"));
            screen.newline();
            screen.carriage_return();
        }
        screen.record_shell_integration_marker(ShellIntegrationMarker::CommandFinished(Some(0)));

        // Hidden at view_offset == 0.
        assert!(screen.sticky_prompt_header().is_none());

        // Hidden while the command input row is still visible at the top of the viewport.
        screen.scroll_up(6);
        assert!(screen.sticky_prompt_header().is_none());

        // Scrolled into output -> pinned 2 rows, leading blank spacer row trimmed.
        screen.scroll_down(2);
        let header = screen.sticky_prompt_header().expect("sticky header");
        assert_eq!(header.row_count(), 2);
        let row0: String = header.rows[0].iter().map(|c| c.ch).collect();
        let row1: String = header.rows[1].iter().map(|c| c.ch).collect();
        assert!(row0.starts_with("top-prompt"));
        assert!(row1.starts_with("run-cmd"));
        assert_eq!(screen.sticky_prompt_target(), Some((header.command_id, 2)));

        // Hidden when viewport is shorter than 5 rows.
        screen.resize(4, 30);
        assert!(screen.sticky_prompt_header().is_none());

        // 3+ line prompt caps at 2 rows.
        let mut tall = Screen::new(6, 30);
        tall.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        write_text(&mut tall, "p1");
        tall.newline();
        tall.carriage_return();
        write_text(&mut tall, "p2");
        tall.newline();
        tall.carriage_return();
        tall.record_shell_integration_marker(ShellIntegrationMarker::PromptEnd);
        write_text(&mut tall, "p3-cmd");
        tall.newline();
        tall.carriage_return();
        tall.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
        for i in 0..10 {
            write_text(&mut tall, &format!("l{i}"));
            tall.newline();
            tall.carriage_return();
        }
        tall.scroll_up(4);
        let tall_header = tall.sticky_prompt_header().expect("tall sticky");
        assert_eq!(tall_header.row_count(), 2);
        let r0: String = tall_header.rows[0].iter().map(|c| c.ch).collect();
        let r1: String = tall_header.rows[1].iter().map(|c| c.ch).collect();
        assert!(r0.starts_with("p1"));
        assert!(r1.starts_with("p2"));

        // Running command with no D shows header while scrolled inside live output,
        // and next command A without D caps the previous command's output end.
        let mut nod = Screen::new(6, 30);
        nod.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        write_text(&mut nod, "cmdA");
        nod.newline();
        nod.carriage_return();
        nod.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
        for i in 0..8 {
            write_text(&mut nod, &format!("a-{i}"));
            nod.newline();
            nod.carriage_return();
        }
        nod.scroll_up(2);
        assert!(nod.sticky_prompt_header().is_some());
        nod.scroll_to_bottom();
        // Start next command without emitting D for cmdA.
        nod.record_shell_integration_marker(ShellIntegrationMarker::PromptStart);
        write_text(&mut nod, "cmdB");
        nod.newline();
        nod.carriage_return();
        nod.record_shell_integration_marker(ShellIntegrationMarker::CommandExecuted);
        for i in 0..8 {
            write_text(&mut nod, &format!("b-{i}"));
            nod.newline();
            nod.carriage_return();
        }
        nod.scroll_up(2);
        let b_header = nod.sticky_prompt_header().expect("cmdB header");
        let b0: String = b_header.rows[0].iter().map(|c| c.ch).collect();
        assert!(b0.starts_with("cmdB"));

        // Ordinary shell without OSC 133 shows no header.
        let mut plain = Screen::new(6, 20);
        for i in 0..15 {
            write_text(&mut plain, &format!("plain-{i}"));
            plain.newline();
            plain.carriage_return();
        }
        plain.scroll_up(5);
        assert!(plain.sticky_prompt_header().is_none());
    }

    #[test]
    fn command_duration_tracks_c_to_d_eviction_reset_alt_screen_and_sticky_header() {
        use std::time::Duration;
        let t0 = Instant::now();
        let mut screen = Screen::new(6, 30);
        let write_text = |screen: &mut Screen, s: &str| {
            for ch in s.chars() {
                screen.write_char(ch);
            }
        };

        // Missing C before D yields no duration.
        screen.record_shell_integration_marker_at(ShellIntegrationMarker::PromptStart, t0);
        write_text(&mut screen, "noc");
        screen.record_shell_integration_marker_at(
            ShellIntegrationMarker::CommandFinished(Some(0)),
            t0 + Duration::from_millis(500),
        );
        assert_eq!(screen.latest_command_duration_ms(), None);
        assert!(screen.visible_command_durations().is_empty());

        // Completed pass command records exact ms duration.
        screen.newline();
        screen.carriage_return();
        screen.record_shell_integration_marker_at(ShellIntegrationMarker::PromptStart, t0);
        write_text(&mut screen, "ok");
        screen.newline();
        screen.carriage_return();
        screen.record_shell_integration_marker_at(ShellIntegrationMarker::CommandExecuted, t0);
        assert_eq!(screen.latest_command_duration_ms(), None);
        screen.record_shell_integration_marker_at(
            ShellIntegrationMarker::CommandFinished(Some(0)),
            t0 + Duration::from_millis(42),
        );
        assert_eq!(screen.latest_command_duration_ms(), Some(42));
        let vis = screen.visible_command_durations();
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].duration_ms, 42);
        assert_eq!(vis[0].status, CommandDurationStatus::Pass);

        // Duplicate stray D without a running command clears latest_duration_ms.
        screen.record_shell_integration_marker_at(
            ShellIntegrationMarker::CommandFinished(Some(1)),
            t0 + Duration::from_millis(100),
        );
        assert_eq!(screen.latest_command_duration_ms(), None);

        // Completed fail command with scrollback carries duration into StickyPromptHeader.
        screen.newline();
        screen.carriage_return();
        screen.record_shell_integration_marker_at(ShellIntegrationMarker::PromptStart, t0);
        write_text(&mut screen, "longfail");
        screen.newline();
        screen.carriage_return();
        screen.record_shell_integration_marker_at(ShellIntegrationMarker::CommandExecuted, t0);
        for i in 0..10 {
            write_text(&mut screen, &format!("line-{i}"));
            screen.newline();
            screen.carriage_return();
        }
        // While running, sticky header omits duration.
        screen.scroll_up(4);
        let running_sticky = screen.sticky_prompt_header().expect("running sticky");
        assert_eq!(running_sticky.duration_ms, None);
        assert_eq!(running_sticky.duration_status, None);
        screen.scroll_to_bottom();
        screen.record_shell_integration_marker_at(
            ShellIntegrationMarker::CommandFinished(Some(2)),
            t0 + Duration::from_millis(1_250),
        );
        screen.scroll_up(4);
        let done_sticky = screen.sticky_prompt_header().expect("done sticky");
        assert_eq!(done_sticky.duration_ms, Some(1_250));
        assert_eq!(
            done_sticky.duration_status,
            Some(CommandDurationStatus::Fail)
        );

        // Reset clears tracked durations.
        screen.reset_shell_integration();
        assert_eq!(screen.latest_command_duration_ms(), None);
        assert!(screen.visible_command_durations().is_empty());
        assert!(screen.sticky_prompt_header().is_none());

        // 256-record eviction drops oldest record duration cleanly.
        let mut tracker = CommandTracker::default();
        let proj = screen.content_projection().unwrap();
        let anchor = proj.cursor_anchor(GenPos::new(0, 0), false);
        for i in 0..260u64 {
            tracker.record_marker_at(
                ShellIntegrationMarker::PromptStart,
                anchor,
                0,
                t0 + Duration::from_secs(i),
            );
            tracker.record_marker_at(
                ShellIntegrationMarker::CommandExecuted,
                anchor,
                0,
                t0 + Duration::from_secs(i),
            );
            tracker.record_marker_at(
                ShellIntegrationMarker::CommandFinished(Some(0)),
                anchor,
                0,
                t0 + Duration::from_secs(i) + Duration::from_millis(i + 1),
            );
        }
        assert_eq!(tracker.record_count(), MAX_COMMAND_RECORDS);
        assert_eq!(tracker.latest_duration_ms(), Some(260));
    }
}
