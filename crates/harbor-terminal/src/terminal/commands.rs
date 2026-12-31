use crate::events::{CommandStatus, ProgramStatus, ProgressState};
use crate::input::TerminalEventOutcome;
use crate::screen::{Screen, SelectionBounds};
use crate::selection_model;

use super::{Terminal, with_anchor_reconciliation};

impl Terminal {
    /// Returns whether copying the current selection would produce non-empty text.
    pub fn has_non_empty_selection(&self) -> bool {
        self.pointer.has_non_empty_selection()
    }

    /// Returns selected text, or an empty string when no non-empty selection exists.
    pub fn selection_text(&self) -> String {
        self.pointer
            .bounds()
            .map(|bounds| self.screen.selected_text(bounds))
            .unwrap_or_default()
    }

    /// Copies the current selection and clears all terminal-owned selection state.
    ///
    /// The host remains responsible for applying the returned clipboard and pointer effects.
    pub fn command_copy_selection(&mut self) -> TerminalEventOutcome {
        let text = self.selection_text();
        let mut outcome = self.pointer.clear_selection_outcome();
        self.clear_scroll_snap_on_release(&outcome);
        outcome.clipboard_text = Some(text);
        outcome
    }

    // ── shell integration workflows ───────────────────────────────────

    /// Returns the latest primary-buffer command execution/exit status observed via OSC 133.
    pub fn latest_command_status(&self) -> Option<CommandStatus> {
        self.screen.latest_command_status()
    }

    /// Returns the latest primary-buffer completed command duration in milliseconds.
    pub fn latest_command_duration_ms(&self) -> Option<u64> {
        self.screen.latest_command_duration_ms()
    }

    /// Returns the current `OSC 9;4` progress state.
    pub fn progress_state(&self) -> ProgressState {
        self.screen.progress_state()
    }

    /// Returns the current `OSC 7501` program status.
    pub fn program_status(&self) -> Option<&ProgramStatus> {
        self.screen.program_status()
    }

    fn navigate_command(&mut self, nav: impl FnOnce(&mut Screen) -> bool) -> bool {
        let changed = nav(&mut self.screen);
        if changed {
            self.io
                .set_suppress_scroll_snap(self.screen.view_offset() > 0);
        }
        changed
    }

    fn resolve_command_output_text(
        &self,
    ) -> Option<(selection_model::GenPos, selection_model::GenPos, String)> {
        let user_selection = (!self.pointer.is_command_output_selection())
            .then(|| self.pointer.bounds())
            .flatten();
        let (start, end) = self.screen.resolve_command_output_range(user_selection)?;
        let (start_pos, end_pos) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let text = self.screen.selected_text(SelectionBounds {
            start_row: start_pos.generation,
            start_col: start_pos.col,
            end_row: end_pos.generation,
            end_col: end_pos.col,
            mode: crate::model::SelectionMode::Linear,
        });
        (!text.is_empty()).then_some((start_pos, end_pos, text))
    }

    /// Navigates focus to the previous retained primary-buffer prompt and scrolls to reveal it.
    pub fn previous_prompt(&mut self) -> bool {
        self.navigate_command(Screen::previous_prompt)
    }

    /// Navigates focus to the next retained primary-buffer prompt and scrolls to reveal it.
    pub fn next_prompt(&mut self) -> bool {
        self.navigate_command(Screen::next_prompt)
    }

    /// Navigates focus to the previous failed primary-buffer command and scrolls to reveal it.
    pub fn previous_failed_command(&mut self) -> bool {
        self.navigate_command(Screen::previous_failed_command)
    }

    /// Navigates focus to the next failed primary-buffer command and scrolls to reveal it.
    pub fn next_failed_command(&mut self) -> bool {
        self.navigate_command(Screen::next_failed_command)
    }

    /// Resolves the target command's output (navigated/selected first, else latest),
    /// selects/highlights it in the viewport, and returns its reflow-normalized text.
    pub fn select_and_extract_command_output(&mut self) -> Option<String> {
        let (start_pos, end_pos, text) = self.resolve_command_output_text()?;
        if !self.pointer.select_range(&self.screen, start_pos, end_pos) {
            return None;
        }
        Some(text)
    }

    /// Captures plain UTF-8 text from the visible viewport without mutating selection or `view_offset`.
    pub fn capture_visible_text(&self) -> String {
        self.screen.capture_visible_text()
    }

    /// Captures the last `lines` physical rows (including retained primary scrollback)
    /// without mutating selection or `view_offset`.
    pub fn capture_tail_lines(&self, lines: usize) -> String {
        self.screen.capture_tail_lines(lines)
    }

    /// Captures the latest retained `OSC 133` command output without mutating selection,
    /// prompt navigation focus, or `view_offset`.
    pub fn capture_latest_command_output(&self) -> Option<String> {
        self.screen.capture_latest_command_output()
    }

    /// Reads the target `OSC 133` command output (navigated/selected first, else latest)
    /// without mutating selection, prompt navigation focus, or `view_offset`. Falls back
    /// to the current visible viewport when no tracked command output is available, output
    /// is empty/evicted, or the alternate screen is active. Returns `None` when empty.
    pub fn capture_command_output_or_screen(&self) -> Option<String> {
        if !self.screen.is_alt()
            && let Some((_, _, text)) = self.resolve_command_output_text()
        {
            return Some(text);
        }
        let visible = self.screen.capture_visible_text();
        let trimmed = trim_trailing_blank_lines(&visible);
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    // ── viewport scroll ───────────────────────────────────────────────

    #[cfg(test)]
    pub(crate) fn scroll_viewport_up(&mut self, n: usize) {
        self.screen.scroll_up(n);
    }

    #[cfg(all(test, feature = "render-pipeline"))]
    pub(crate) fn scroll_viewport_down(&mut self, n: usize) {
        self.screen.scroll_down(n);
    }

    #[cfg(test)]
    pub(crate) fn scroll_viewport_to_top(&mut self) {
        let scroll_count = self.screen.scroll_count();
        self.screen.scroll_up(scroll_count);
    }

    #[cfg(test)]
    pub(crate) fn scroll_viewport_to_bottom(&mut self) {
        self.screen.scroll_to_bottom();
    }

    pub fn is_alt_screen(&self) -> bool {
        self.screen.is_alt()
    }

    /// Scrolls up by `lines` rows in primary-screen history.
    pub fn command_scroll_up(&mut self, lines: usize) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(lines))
    }

    /// Scrolls down by `lines` rows toward live primary-screen content.
    pub fn command_scroll_down(&mut self, lines: usize) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_down(lines))
    }

    /// Scrolls one primary-screen page toward older history.
    pub fn command_page_up(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(screen.rows()))
    }

    /// Scrolls one primary-screen page toward live content.
    pub fn command_page_down(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_down(screen.rows()))
    }

    /// Scrolls to the oldest retained primary-screen history.
    pub fn command_scroll_to_top(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(screen.scroll_count()))
    }

    /// Returns the primary-screen viewport to live content.
    pub fn command_scroll_to_bottom(&mut self) -> TerminalEventOutcome {
        self.command_scroll(Screen::scroll_to_bottom)
    }

    /// Clears primary scrollback history while keeping the live screen and cursor intact.
    /// Returns `false` when the alternate screen is active or scrollback is already empty.
    pub fn clear_scrollback(&mut self) -> bool {
        if self.screen.is_alt() || self.screen.scroll_count() == 0 {
            return false;
        }
        with_anchor_reconciliation(
            &mut self.screen,
            &mut self.pointer,
            "clear_scrollback",
            |screen| screen.erase_display(3),
        );
        self.copy_mode.exit();
        self.io.set_suppress_scroll_snap(false);
        true
    }

    /// Performs a safe hard reset (`RIS` + parser/selection/preedit/dynamic-color reset)
    /// while keeping the PTY child process and `launch_provenance` intact.
    pub fn hard_reset(&mut self) {
        self.screen.reset_display();
        self.screen.reset_all_dynamic_colors();
        self.io.reset_parser();
        self.io.set_suppress_scroll_snap(false);
        self.pointer.clear();
        self.copy_mode.exit();
        let _ = self.clear_preedit();
        self.presentation.invalidate();
    }

    // ── Vi / Copy mode ────────────────────────────────────────────────

    /// Enters server-owned Vi / Copy mode on the primary screen.
    pub fn enter_copy_mode(&mut self) -> bool {
        self.drain_pty();
        if !self.copy_mode.enter(&self.screen) {
            return false;
        }
        let _ = self.pointer.clear_selection_outcome();
        self.io.set_suppress_scroll_snap(true);
        self.presentation.mark_ordinary_present();
        true
    }

    /// Exits Vi / Copy mode and restores scroll-snap tracking to `view_offset > 0`.
    pub fn exit_copy_mode(&mut self) -> bool {
        if !self.copy_mode.exit() {
            return false;
        }
        self.io
            .set_suppress_scroll_snap(self.screen.view_offset() > 0);
        self.presentation.mark_ordinary_present();
        true
    }

    /// Whether Vi / Copy mode is currently active on this terminal.
    pub fn is_copy_mode_active(&self) -> bool {
        self.copy_mode.is_active()
    }

    /// Dispatches one typed modal key into Vi / Copy mode.
    pub fn handle_copy_mode_key(
        &mut self,
        key: crate::copy_mode::CopyModeKey,
    ) -> crate::copy_mode::CopyModeOutcome {
        self.drain_pty();
        let outcome = self.copy_mode.handle_key(&mut self.screen, key);
        if outcome.exited {
            self.io
                .set_suppress_scroll_snap(self.screen.view_offset() > 0);
        }
        if outcome.redraw || outcome.exited {
            self.presentation.mark_ordinary_present();
        }
        outcome
    }

    fn command_scroll(&mut self, operation: impl FnOnce(&mut Screen)) -> TerminalEventOutcome {
        self.drain_pty();
        if self.screen.is_alt() {
            return TerminalEventOutcome::default();
        }
        let mut outcome = self.pointer.on_key_press_outcome();
        self.clear_scroll_snap_on_release(&outcome);
        let before = self.screen.view_offset();
        operation(&mut self.screen);
        outcome.redraw |= before != self.screen.view_offset();
        outcome
    }
}

fn trim_trailing_blank_lines(text: &str) -> &str {
    let mut end = text.len();
    while end > 0 {
        let line_start = text[..end].rfind('\n').map_or(0, |idx| idx + 1);
        if text[line_start..end].trim().is_empty() {
            end = if line_start == 0 { 0 } else { line_start - 1 };
        } else {
            break;
        }
    }
    &text[..end]
}
