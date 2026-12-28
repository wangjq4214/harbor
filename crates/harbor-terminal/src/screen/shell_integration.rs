//! Shell integration (OSC 133) prompt navigation and command output queries on [`Screen`].

use super::{BufferState, Screen};
use crate::content_anchor::{ContentAnchor, ContentProjection};
use crate::events::{CommandStatus, ShellIntegrationMarker};
use crate::model::{Cell, CellAttrs, SelectionBounds, UnderlineStyle};
use crate::revision::Revision;
use crate::selection_model::GenPos;
use crate::types::{
    MAX_STICKY_PROMPT_ROWS, MIN_STICKY_PROMPT_VIEWPORT_ROWS, ScrollbarCommandMark,
    StickyPromptHeader,
};
use harbor_config::Color;

fn row_is_blank_spacer(cells: &[Cell]) -> bool {
    cells.iter().all(|cell| {
        cell.ch == ' '
            && cell.suffix().is_empty()
            && !cell.isolated_mark
            && !cell.wide_continuation
            && cell.bg == Color::Default
            && !cell.attrs.contains(CellAttrs::INVERSE)
            && !cell.attrs.contains(CellAttrs::STRIKETHROUGH)
            && !cell.attrs.contains(CellAttrs::OVERLINE)
            && cell.attrs.underline_style() == UnderlineStyle::Off
            && cell.hyperlink().is_none()
    })
}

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

    /// Returns the bounded (`<= 2` rows) primary-buffer sticky prompt header, if active.
    pub(crate) fn sticky_prompt_header(&self) -> Option<StickyPromptHeader> {
        let matched = self.resolve_sticky_prompt_match()?;
        let cols = self.active.normal.cols();
        let mut start_generation = None;
        let mut rows = Vec::with_capacity(MAX_STICKY_PROMPT_ROWS);
        for generation in matched.prompt_start_gen..=matched.command_last_gen {
            let retained = self.active.normal.retained_row(generation)?;
            if retained.cells.len() != cols {
                return None;
            }
            if rows.is_empty() && row_is_blank_spacer(retained.cells) {
                continue;
            }
            if start_generation.is_none() {
                start_generation = Some(generation);
            }
            rows.push(retained.cells.to_vec());
            if rows.len() >= MAX_STICKY_PROMPT_ROWS {
                break;
            }
        }
        if rows.is_empty() {
            return None;
        }
        Some(StickyPromptHeader {
            command_id: matched.command_id,
            start_generation: start_generation.unwrap_or(matched.prompt_start_gen),
            cols,
            rows,
        })
    }

    /// Returns `(command_id, row_count)` for hit-testing the active sticky prompt header.
    pub(crate) fn sticky_prompt_target(&self) -> Option<(u64, usize)> {
        let matched = self.resolve_sticky_prompt_match()?;
        let cols = self.active.normal.cols();
        let mut row_count = 0usize;
        for generation in matched.prompt_start_gen..=matched.command_last_gen {
            let retained = self.active.normal.retained_row(generation)?;
            if retained.cells.len() != cols {
                return None;
            }
            if row_count == 0 && row_is_blank_spacer(retained.cells) {
                continue;
            }
            row_count += 1;
            if row_count >= MAX_STICKY_PROMPT_ROWS {
                break;
            }
        }
        (row_count > 0).then_some((matched.command_id, row_count))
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
