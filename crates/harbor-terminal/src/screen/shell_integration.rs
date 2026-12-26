//! Shell integration (OSC 133) prompt navigation and command output queries on [`Screen`].

use super::{BufferState, Screen};
use crate::content_anchor::{ContentAnchor, ContentProjection};
use crate::events::{CommandStatus, ShellIntegrationMarker};
use crate::model::SelectionBounds;
use crate::revision::Revision;
use crate::selection_model::GenPos;
use crate::types::ScrollbarCommandMark;

impl Screen {
    fn primary_buffer(&self) -> &BufferState {
        self.saved_primary.as_deref().unwrap_or(&self.active)
    }

    /// Returns the latest primary-buffer command status observed via OSC 133 (`C` / `D`).
    pub fn latest_command_status(&self) -> Option<CommandStatus> {
        self.primary_buffer().command_tracker.latest_status()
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

    pub(crate) fn focus_and_scroll_to_command(&mut self, command_id: u64) -> bool {
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let Some((anchor, focus_changed)) = self.active.command_tracker.focus_command(command_id)
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn record_shell_integration_marker(&mut self, marker: ShellIntegrationMarker) {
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
            .record_marker(marker, cursor_anchor, mutation_len);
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
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let live_cursor = self.active.live_cursor_position();
        let Some((anchor, focus_changed)) = self
            .active
            .command_tracker
            .navigate_previous(&projection, live_cursor)
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn next_prompt(&mut self) -> bool {
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let Some((anchor, focus_changed)) = self.active.command_tracker.navigate_next() else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn previous_failed_command(&mut self) -> bool {
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let live_cursor = self.active.live_cursor_position();
        let Some((anchor, focus_changed)) = self
            .active
            .command_tracker
            .navigate_previous_failed(&projection, live_cursor)
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn next_failed_command(&mut self) -> bool {
        if self.active.is_alternate() {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let Some((anchor, focus_changed)) = self.active.command_tracker.navigate_next_failed()
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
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
