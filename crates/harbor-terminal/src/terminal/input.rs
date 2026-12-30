use std::time::Instant;

use harbor_text::TextMetrics;

use crate::input::{
    MouseTrackingMode, Preedit, TerminalEvent, TerminalEventOutcome, TerminalFocusEvent,
    TerminalKey, TerminalKeyboardEvent, TerminalPointerEvent,
};
use crate::layout::RenderViewport;
use crate::pointer;
use crate::types::RenderTarget;

use super::Terminal;

impl Terminal {
    /// Drains new output, encodes a terminal event using current modes, and writes it to the PTY.
    pub fn handle_event(&mut self, event: TerminalEvent) -> anyhow::Result<()> {
        let _ = self.handle_event_with_outcome(event)?;
        Ok(())
    }

    /// Handles an event and returns host-facing interaction effects.
    pub fn handle_event_with_outcome(
        &mut self,
        event: TerminalEvent,
    ) -> anyhow::Result<TerminalEventOutcome> {
        let before = self.cursor_pos();
        let mut outcome = TerminalEventOutcome::default();

        match &event {
            TerminalEvent::Preedit(next) => {
                let had_preedit = self.preedit.is_some();
                if next.is_empty() {
                    outcome.redraw = self.clear_preedit();
                } else {
                    if !had_preedit {
                        self.screen.scroll_to_bottom();
                        self.io.set_suppress_scroll_snap(false);
                    }
                    outcome.redraw = self.preedit.as_ref() != Some(next);
                    self.presentation.mark_preedit_redraw(outcome.redraw);
                    self.preedit = Some(next.clone());
                }
                return Ok(outcome);
            }
            TerminalEvent::Pointer(pointer) => {
                return self.handle_pointer_sample(*pointer, before);
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(_)) => {
                outcome.redraw = self.clear_preedit();
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
                key: TerminalKey::Character(_),
                modifiers,
                ..
            }) if self.preedit.is_some()
                && !modifiers.ctrl
                && !modifiers.alt
                && !modifiers.meta =>
            {
                return Ok(outcome);
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown { key, .. })
                if !key.is_modifier_or_lock() =>
            {
                outcome = if *key == TerminalKey::Escape {
                    self.pointer.clear_selection_outcome()
                } else {
                    self.pointer.on_key_press_outcome()
                };
                self.clear_scroll_snap_on_release(&outcome);
                // Esc belongs to local cancellation only when it actually canceled state.
                // Otherwise full-screen applications must receive its terminal encoding.
                if *key == TerminalKey::Escape
                    && (outcome.redraw || outcome.release_pointer.is_some())
                {
                    self.maybe_reset_blink(before, false);
                    return Ok(outcome);
                }
            }
            TerminalEvent::Focus(focus) => {
                let focused = *focus == TerminalFocusEvent::Gained;
                if !focused {
                    outcome = self.pointer.cancel();
                    outcome.redraw |= self.clear_preedit();
                    self.io.set_suppress_scroll_snap(false);
                }
                if self.focused != focused {
                    self.focused = focused;
                    self.blink.reset(Instant::now());
                    outcome.redraw = true;
                }
            }
            _ => {}
        }

        let wrote =
            self.ingest_screen(|io, screen, pointer| io.handle_event(screen, pointer, event))?;
        self.maybe_reset_blink(before, wrote);
        Ok(outcome)
    }

    /// Routes one pointer sample: VT reporting, local selection/scrollbar, or both.
    ///
    /// Queued output is parsed first so routing and coordinate units agree; local
    /// pointer intent then preserves a browsed viewport instead of snapping it.
    fn sync_scroll_snap_for_pointer(&mut self) {
        let local_pointer = self.pointer.has_viewport()
            && self.screen.input_modes().mouse_tracking == MouseTrackingMode::Disabled;
        if local_pointer {
            // Preserve the review position while applying local pointer intent; queued
            // output must not snap it before hit testing.
            self.io.set_suppress_scroll_snap(true);
        } else {
            self.sync_scroll_snap_after_pointer();
        }
    }

    fn sync_scroll_snap_after_pointer(&mut self) {
        if !self.pointer.has_active_pointer() && self.screen.view_offset() == 0 {
            self.io.set_suppress_scroll_snap(false);
        }
    }

    fn handle_pointer_sample(
        &mut self,
        pointer: TerminalPointerEvent,
        before: (usize, usize),
    ) -> anyhow::Result<TerminalEventOutcome> {
        self.sync_scroll_snap_for_pointer();
        self.ingest_screen(|io, screen, pointer| io.drain(screen, pointer));
        let modes = self.screen.input_modes();
        match self
            .pointer
            .route_sample(&mut self.screen, pointer, Instant::now())
        {
            pointer::PointerAction::ForwardMouse { outcome, reported } => {
                self.sync_scroll_snap_after_pointer();
                let wrote = if let Some(reported) = reported {
                    self.io.write_mouse_event(reported, modes)?
                } else {
                    false
                };
                self.maybe_reset_blink(before, wrote);
                Ok(outcome)
            }
            pointer::PointerAction::Local(outcome) => {
                self.sync_scroll_snap_after_pointer();
                self.maybe_reset_blink(before, false);
                Ok(outcome)
            }
        }
    }

    /// When true, `process_output` skips the scroll-to-bottom snap.
    pub fn set_suppress_scroll_snap(&mut self, suppress: bool) {
        self.io.set_suppress_scroll_snap(suppress);
    }

    /// Clears transient IME composition without affecting terminal protocol state.
    pub fn clear_preedit(&mut self) -> bool {
        let cleared = self.preedit.take().is_some();
        if cleared {
            self.presentation.mark_preedit_redraw(true);
            self.blink.reset(Instant::now());
        }
        cleared
    }

    /// Returns the current transient IME composition, if one is active.
    pub fn preedit(&self) -> Option<&Preedit> {
        self.preedit.as_ref()
    }

    /// Computes the IME anchor using metrics owned by a separately hosted renderer.
    ///
    /// When no non-empty preedit is active, falls back to the live cursor cell so
    /// hosts can keep the platform IME candidate area synchronized before composition begins.
    pub fn ime_candidate_position_with_metrics(
        &self,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> Option<(f32, f32)> {
        let viewport = RenderViewport::from_target(target, metrics);
        Some(crate::layout::ime_anchor_position(
            self.preedit.as_ref(),
            (self.screen.cursor_x(), self.screen.cursor_y()),
            self.screen.rows(),
            self.screen.cols(),
            &viewport,
        ))
    }

    pub(super) fn clear_scroll_snap_on_release(&mut self, outcome: &TerminalEventOutcome) {
        if outcome.release_pointer.is_some() {
            self.io.set_suppress_scroll_snap(false);
        }
    }
}
