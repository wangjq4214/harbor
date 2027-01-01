//! Application-owned modal state and key resolution for Quick Select / Hints mode.

use std::sync::Arc;

use harbor_terminal::ext::{QuickSelectHintCell, hint_cells_for_match};
use harbor_terminal::read_model::CellSpan;
use harbor_terminal::snapshot::DirtyRange;
use harbor_widget::prelude::{FocusHandle, Rect};

use crate::tab_model::SessionId;

/// Frozen Quick Select match badge inside a target terminal pane.
#[derive(Clone, Debug, PartialEq)]
pub struct QuickSelectBadge {
    pub label: String,
    pub text: String,
    pub spans: Vec<DirtyRange>,
}

/// Result of routing a label character while Quick Select mode is active.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuickSelectResolution {
    Narrowed,
    Ignored,
    Completed { text: String, paste: bool },
}

/// Exclusive modal popup state holding frozen visible Quick Select candidates.
#[derive(Clone)]
pub struct QuickSelectOverlayState {
    session_id: SessionId,
    pane_rect: Rect,
    badges: Arc<Vec<QuickSelectBadge>>,
    prefix: String,
    focus: FocusHandle,
}

impl QuickSelectOverlayState {
    pub(crate) fn new(
        session_id: SessionId,
        pane_rect: Rect,
        badges: Vec<QuickSelectBadge>,
    ) -> Self {
        Self {
            session_id,
            pane_rect,
            badges: Arc::new(badges),
            prefix: String::new(),
            focus: FocusHandle::new(),
        }
    }

    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    pub fn pane_rect(&self) -> Rect {
        self.pane_rect
    }

    pub fn badges(&self) -> &[QuickSelectBadge] {
        &self.badges
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn matching_badges(&self) -> impl Iterator<Item = &QuickSelectBadge> {
        let prefix = self.prefix.as_str();
        self.badges
            .iter()
            .filter(move |badge| badge.label.starts_with(prefix))
    }

    pub fn remaining_cell_spans(&self) -> Vec<CellSpan> {
        let mut out = Vec::new();
        for badge in self.matching_badges() {
            for span in &badge.spans {
                out.push(CellSpan {
                    row: span.row,
                    start_col: span.start_col,
                    end_col: span.end_col,
                });
            }
        }
        out
    }

    pub fn remaining_hint_cells(&self) -> Vec<QuickSelectHintCell> {
        let matched_len = self.prefix.chars().count();
        let mut out = Vec::new();
        for badge in self.matching_badges() {
            out.extend(hint_cells_for_match(
                &badge.spans,
                &badge.label,
                matched_len,
            ));
        }
        out
    }

    pub fn apply_key(&mut self, ch: char, paste: bool) -> QuickSelectResolution {
        let lower = ch.to_ascii_lowercase();
        if !lower.is_ascii_lowercase() {
            return QuickSelectResolution::Ignored;
        }
        let mut next_prefix = String::with_capacity(self.prefix.len() + 1);
        next_prefix.push_str(&self.prefix);
        next_prefix.push(lower);

        let mut exact_match: Option<&QuickSelectBadge> = None;
        let mut match_count = 0usize;
        for badge in self.badges.iter() {
            if badge.label.starts_with(&next_prefix) {
                match_count += 1;
                if badge.label == next_prefix {
                    exact_match = Some(badge);
                }
            }
        }

        if match_count == 0 {
            return QuickSelectResolution::Ignored;
        }
        if let Some(matched) = exact_match
            && match_count == 1
        {
            return QuickSelectResolution::Completed {
                text: matched.text.clone(),
                paste,
            };
        }
        self.prefix = next_prefix;
        QuickSelectResolution::Narrowed
    }

    pub fn apply_backspace(&mut self) -> bool {
        self.prefix.pop().is_some()
    }
}

impl crate::overlay::popups::Popup for QuickSelectOverlayState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::QuickSelect(self))
    }

    fn focus(&self) -> FocusHandle {
        self.focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, CommandSource, QuickSelectCommand};
        matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::QuickSelect(QuickSelectCommand::Key { .. })
                    | AppCommand::QuickSelect(QuickSelectCommand::Backspace)
                    | AppCommand::QuickSelect(QuickSelectCommand::Cancel)
            )
    }
}

impl crate::workspace::WorkspaceUiController {
    pub fn open_quick_select(
        &self,
        session_id: SessionId,
        pane_rect: Rect,
        badges: Vec<QuickSelectBadge>,
    ) -> (u64, FocusHandle) {
        self.open_popup(|_| QuickSelectOverlayState::new(session_id, pane_rect, badges))
    }

    pub fn quick_select_is_open(&self) -> bool {
        self.is_popup_open::<QuickSelectOverlayState>()
    }

    pub fn quick_select_session(&self) -> Option<SessionId> {
        self.read_popup(QuickSelectOverlayState::session_id)
    }

    pub fn quick_select_generation(&self) -> Option<u64> {
        self.store
            .state()
            .read()
            .popups
            .generation_of::<QuickSelectOverlayState>()
    }

    pub fn update_quick_select<R>(
        &self,
        generation: u64,
        edit: impl FnOnce(&mut QuickSelectOverlayState) -> R,
    ) -> Option<R> {
        let mut outcome = None;
        self.update_state_if(
            |state| {
                state
                    .popups
                    .is_current_of::<QuickSelectOverlayState>(generation)
            },
            |state| {
                state.popups.update::<QuickSelectOverlayState>(|overlay| {
                    outcome = Some(edit(overlay));
                });
                outcome.is_some()
            },
        );
        outcome
    }

    pub fn close_quick_select(&self, generation: u64) -> bool {
        self.close_popup::<QuickSelectOverlayState>(generation)
    }

    pub fn close_active_quick_select(&self) -> bool {
        self.close_active_popup::<QuickSelectOverlayState>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AppCommand, AppCommandRequest, CommandSource, QuickSelectCommand};
    use crate::overlay::popups::{ActivePopupRef, PopupSlot};
    use harbor_widget::prelude::Point;

    fn sample_badge(label: &str, text: &str) -> QuickSelectBadge {
        QuickSelectBadge {
            label: label.to_owned(),
            text: text.to_owned(),
            spans: vec![DirtyRange {
                row: 0,
                start_col: 0,
                end_col: 4,
            }],
        }
    }

    fn sample_rect() -> Rect {
        Rect::from_min_size(Point::ZERO, harbor_widget::prelude::Size::new(400.0, 200.0))
    }

    #[test]
    fn key_routing_narrows_ignores_invalid_supports_backspace_and_distinguishes_paste() {
        let mut state = QuickSelectOverlayState::new(
            SessionId(1),
            sample_rect(),
            vec![
                sample_badge("a", "https://one.test"),
                sample_badge("sa", "https://two.test"),
                sample_badge("ss", "https://three.test"),
            ],
        );

        // Lowercase single-char completes with paste=false.
        assert_eq!(
            state.apply_key('a', false),
            QuickSelectResolution::Completed {
                text: "https://one.test".to_owned(),
                paste: false,
            }
        );

        // Prefix 's' narrows to "sa" and "ss".
        assert_eq!(state.apply_key('s', false), QuickSelectResolution::Narrowed);
        assert_eq!(state.prefix(), "s");
        assert_eq!(state.matching_badges().count(), 2);
        let hint_cells = state.remaining_hint_cells();
        assert_eq!(hint_cells.len(), 4);
        assert!(hint_cells[0].matched && !hint_cells[1].matched);

        // Unmatched character is ignored without changing prefix.
        assert_eq!(state.apply_key('z', false), QuickSelectResolution::Ignored);
        assert_eq!(state.prefix(), "s");

        // Backspace restores all candidates.
        assert!(state.apply_backspace());
        assert_eq!(state.prefix(), "");
        assert_eq!(state.matching_badges().count(), 3);
        assert!(!state.apply_backspace());

        // Final key with paste=true completes with paste=true.
        assert_eq!(state.apply_key('s', false), QuickSelectResolution::Narrowed);
        assert_eq!(
            state.apply_key('S', true),
            QuickSelectResolution::Completed {
                text: "https://three.test".to_owned(),
                paste: true,
            }
        );
    }

    #[test]
    fn quick_select_participates_in_popup_slot_exclusivity_and_admits_only_popup_commands() {
        let mut slot = PopupSlot::default();
        slot.open(|_| QuickSelectOverlayState::new(SessionId(7), sample_rect(), Vec::new()));
        assert!(matches!(
            slot.active_ref(),
            Some(ActivePopupRef::QuickSelect(_))
        ));
        let popup = slot.active().expect("active popup");
        assert!(popup.blocks_shortcuts());
        assert!(popup.admits_command(AppCommandRequest::popup(
            AppCommand::QuickSelect(QuickSelectCommand::Key {
                ch: 'a',
                paste: false,
            }),
            1,
        )));
        assert!(popup.admits_command(AppCommandRequest::popup(
            AppCommand::QuickSelect(QuickSelectCommand::Backspace),
            1,
        )));
        assert!(popup.admits_command(AppCommandRequest::popup(
            AppCommand::QuickSelect(QuickSelectCommand::Cancel),
            1,
        )));
        assert!(
            !popup.admits_command(AppCommandRequest::shortcut(AppCommand::QuickSelect(
                QuickSelectCommand::Cancel
            ),))
        );
        assert!(!popup.admits_command(AppCommandRequest {
            command: AppCommand::Copy,
            focus: crate::tab_rail::view::TabFocusPolicy::Terminal,
            source: CommandSource::Popup { generation: 1 },
        }));
    }
}
