//! Shell integration (OSC 133) prompt navigation and command output queries on [`Screen`].

use super::{BufferState, Screen};
use crate::content_anchor::{ContentAnchor, ContentProjection};
use crate::events::{CommandStatus, ShellIntegrationMarker};
use crate::model::{Cell, SelectionBounds};
use crate::revision::Revision;
use crate::selection_model::GenPos;
use crate::types::{
    MAX_STICKY_PROMPT_ROWS, MIN_STICKY_PROMPT_VIEWPORT_ROWS, ScrollbarCommandMark,
    StickyPromptHeader, VisibleCommandDuration,
};

fn row_is_blank_spacer(cells: &[Cell]) -> bool {
    cells.iter().all(Cell::is_visually_blank)
}

impl Screen {
    fn primary_buffer(&self) -> &BufferState {
        self.saved_primary.as_deref().unwrap_or(&self.active)
    }

    /// Returns the latest primary-buffer command status observed via OSC 133 (`C` / `D`).
    pub fn latest_command_status(&self) -> Option<CommandStatus> {
        self.primary_buffer().command_tracker.latest_status()
    }

    /// Returns the latest primary-buffer completed command duration in milliseconds.
    pub fn latest_command_duration_ms(&self) -> Option<u64> {
        self.primary_buffer().command_tracker.latest_duration_ms()
    }

    /// Returns visible primary-buffer completed command durations mapped to viewport rows.
    pub(crate) fn visible_command_durations(&self) -> Vec<VisibleCommandDuration> {
        if self.active.is_alternate() || self.active.command_tracker.is_empty() {
            return Vec::new();
        }
        let rows = self.active.normal.rows();
        if rows == 0 {
            return Vec::new();
        }
        let Ok(projection) = self.content_projection() else {
            return Vec::new();
        };
        let view_start_gen = self.active.normal.view_start_generation();
        self.active.command_tracker.visible_command_durations(
            &projection,
            view_start_gen,
            rows,
            |generation| {
                self.active
                    .normal
                    .retained_row(generation)
                    .is_some_and(|retained| row_is_blank_spacer(retained.cells))
            },
        )
    }

    pub(crate) fn command_tracker_revision(&self) -> Revision {
        self.primary_buffer().command_tracker.stamp()
    }

    pub(crate) fn scrollbar_marks(&self) -> Vec<ScrollbarCommandMark> {
        if self.active.is_alternate()
            || self.active.normal.scroll_count() == 0
            || self.active.command_tracker.is_empty()
        {
            return Vec::new();
        }
        let Ok(projection) = self.content_projection() else {
            return Vec::new();
        };
        self.active.command_tracker.scrollbar_marks(&projection)
    }

    pub(crate) fn scrollbar_mark_targets(&self) -> Vec<(u64, ScrollbarCommandMark)> {
        if self.active.is_alternate()
            || self.active.normal.scroll_count() == 0
            || self.active.command_tracker.is_empty()
        {
            return Vec::new();
        }
        let Ok(projection) = self.content_projection() else {
            return Vec::new();
        };
        self.active
            .command_tracker
            .scrollbar_mark_targets(&projection)
    }

    fn navigate_command(
        &mut self,
        f: impl FnOnce(
            &mut crate::command_tracker::CommandTracker,
            &ContentProjection,
            GenPos,
        ) -> Option<(ContentAnchor, bool)>,
    ) -> bool {
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let live_cursor = self.active.live_cursor_position();
        let Some((anchor, focus_changed)) =
            f(&mut self.active.command_tracker, &projection, live_cursor)
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn focus_and_scroll_to_command(&mut self, command_id: u64) -> bool {
        self.navigate_command(|tracker, _, _| tracker.focus_command(command_id))
    }

    fn resolve_sticky_prompt_match(&self) -> Option<crate::command_tracker::StickyPromptMatch> {
        if self.active.is_alternate()
            || self.active.normal.view_offset() == 0
            || self.active.normal.rows() < MIN_STICKY_PROMPT_VIEWPORT_ROWS
            || self.active.command_tracker.is_empty()
        {
            return None;
        }
        let projection = self.content_projection().ok()?;
        let view_top_gen = self.active.normal.view_start_generation();
        let live_cursor = self.active.live_cursor_position();
        self.active
            .command_tracker
            .resolve_sticky_prompt(&projection, view_top_gen, live_cursor)
    }

    fn sticky_prompt_row_range(
        &self,
        matched: &crate::command_tracker::StickyPromptMatch,
    ) -> Option<(u64, usize)> {
        let cols = self.active.normal.cols();
        let mut start_generation = None;
        let mut row_count = 0usize;
        for generation in matched.prompt_start_gen..=matched.command_last_gen {
            let retained = self.active.normal.retained_row(generation)?;
            if retained.cells.len() != cols {
                return None;
            }
            if row_count == 0 && row_is_blank_spacer(retained.cells) {
                continue;
            }
            if start_generation.is_none() {
                start_generation = Some(generation);
            }
            row_count += 1;
            if row_count >= MAX_STICKY_PROMPT_ROWS {
                break;
            }
        }
        (row_count > 0).then_some((
            start_generation.unwrap_or(matched.prompt_start_gen),
            row_count,
        ))
    }

    /// Returns the bounded (`<= 2` rows) primary-buffer sticky prompt header, if active.
    pub(crate) fn sticky_prompt_header(&self) -> Option<StickyPromptHeader> {
        let matched = self.resolve_sticky_prompt_match()?;
        let (start_generation, row_count) = self.sticky_prompt_row_range(&matched)?;
        let cols = self.active.normal.cols();
        let mut rows = Vec::with_capacity(row_count);
        for generation in start_generation..start_generation + row_count as u64 {
            let retained = self.active.normal.retained_row(generation)?;
            rows.push(retained.cells.to_vec());
        }
        Some(StickyPromptHeader {
            command_id: matched.command_id,
            start_generation,
            cols,
            rows,
            duration_ms: matched.duration_ms,
            duration_status: matched.duration_status,
        })
    }

    /// Returns `(command_id, row_count)` for hit-testing the active sticky prompt header.
    pub(crate) fn sticky_prompt_target(&self) -> Option<(u64, usize)> {
        let matched = self.resolve_sticky_prompt_match()?;
        let (_, row_count) = self.sticky_prompt_row_range(&matched)?;
        Some((matched.command_id, row_count))
    }

    pub(crate) fn record_shell_integration_marker(&mut self, marker: ShellIntegrationMarker) {
        let now = self
            .command_timestamp_override
            .unwrap_or_else(std::time::Instant::now);
        self.record_shell_integration_marker_at(marker, now);
    }

    pub(crate) fn record_shell_integration_marker_at(
        &mut self,
        marker: ShellIntegrationMarker,
        now: std::time::Instant,
    ) {
        if self.active.is_alternate() {
            return;
        }
        let cursor_pos = self.active.live_cursor_position();
        let pending_wrap = self.active.cursor.modes.pending_wrap;
        let cursor_anchor = self
            .content_projection()
            .ok()
            .and_then(|projection| projection.cursor_anchor(cursor_pos, pending_wrap));
        let mutation_len = self.active.anchor_mutations.len();
        self.active
            .command_tracker
            .record_marker_at(marker, cursor_anchor, mutation_len, now);
    }

    pub(crate) fn reset_shell_integration(&mut self) {
        if self.active.is_alternate() {
            return;
        }
        self.active.command_tracker.reset();
    }

    fn scroll_to_command_anchor(
        &mut self,
        projection: &ContentProjection,
        anchor: ContentAnchor,
    ) -> bool {
        let Some(projected) = projection.resolve_cursor(anchor) else {
            return false;
        };
        let live_top = self.active.normal.live_top_generation();
        let target_offset = usize::try_from(live_top.saturating_sub(projected.pos.generation))
            .ok()
            .map_or(0, |offset| offset.min(self.active.normal.scroll_count()));
        let before_offset = self.active.normal.view_offset();
        self.active.normal.set_view_offset(target_offset);
        self.sync_review_anchor();
        self.active.normal.view_offset() != before_offset
    }

    pub(crate) fn previous_prompt(&mut self) -> bool {
        self.navigate_command(|tracker, projection, live_cursor| {
            tracker.navigate_previous(projection, live_cursor)
        })
    }

    pub(crate) fn next_prompt(&mut self) -> bool {
        self.navigate_command(|tracker, _, _| tracker.navigate_next())
    }

    pub(crate) fn previous_failed_command(&mut self) -> bool {
        self.navigate_command(|tracker, projection, live_cursor| {
            tracker.navigate_previous_failed(projection, live_cursor)
        })
    }

    pub(crate) fn next_failed_command(&mut self) -> bool {
        self.navigate_command(|tracker, _, _| tracker.navigate_next_failed())
    }

    pub(crate) fn resolve_command_output_range(
        &self,
        selection: Option<SelectionBounds>,
    ) -> Option<(GenPos, GenPos)> {
        if self.active.is_alternate() {
            return None;
        }
        let projection = self.content_projection().ok()?;
        let live_cursor = self.active.live_cursor_position();
        let live_pending_wrap = self.active.cursor.modes.pending_wrap;
        self.active.command_tracker.resolve_output_range(
            &projection,
            selection,
            live_cursor,
            live_pending_wrap,
        )
    }

    pub(crate) fn resolve_latest_command_output_range(&self) -> Option<(GenPos, GenPos)> {
        if self.active.is_alternate() {
            return None;
        }
        let projection = self.content_projection().ok()?;
        let live_cursor = self.active.live_cursor_position();
        let live_pending_wrap = self.active.cursor.modes.pending_wrap;
        self.active.command_tracker.resolve_latest_output_range(
            &projection,
            live_cursor,
            live_pending_wrap,
        )
    }
}
