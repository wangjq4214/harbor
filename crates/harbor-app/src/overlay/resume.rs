//! Application-owned state for the OSC 7577 pending-resume confirmation overlay.

use std::sync::Arc;

use harbor_widget::prelude::{FocusHandle, ScrollController};

/// Display-escaped, token-free summary of a single persisted OSC 7577 resume record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResumeRecordView {
    pub id: u64,
    pub escaped_command: String,
    pub program: String,
    pub arg_count: usize,
    pub cwd: Option<String>,
    pub report_time: u64,
    pub suspected_credentials: bool,
    pub warning: Option<String>,
}

/// Exclusive popup state presenting pending OSC 7577 resume records for confirmation.
#[derive(Clone)]
pub struct ResumeOverlayState {
    records: Arc<Vec<ResumeRecordView>>,
    scroll: ScrollController,
    close_focus: FocusHandle,
}

impl ResumeOverlayState {
    pub(crate) fn new(records: Vec<ResumeRecordView>) -> Self {
        Self {
            records: Arc::new(records),
            scroll: ScrollController::new(),
            close_focus: FocusHandle::new(),
        }
    }

    pub fn records(&self) -> &[ResumeRecordView] {
        &self.records
    }

    pub fn scroll_controller(&self) -> ScrollController {
        self.scroll.clone()
    }

    pub fn close_focus(&self) -> FocusHandle {
        self.close_focus
    }
}

impl crate::overlay::popups::Popup for ResumeOverlayState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::Resume(self))
    }

    fn focus(&self) -> FocusHandle {
        self.close_focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, CommandSource, ResumeCommand};
        matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::Resume(ResumeCommand::ResumeRecord(_))
                    | AppCommand::Resume(ResumeCommand::ResumeAll)
                    | AppCommand::Resume(ResumeCommand::DiscardRecord(_))
                    | AppCommand::Resume(ResumeCommand::DiscardAll)
                    | AppCommand::Resume(ResumeCommand::Close)
            )
    }
}

impl crate::workspace::WorkspaceUiController {
    pub fn open_or_update_resume_overlay(
        &self,
        records: Vec<ResumeRecordView>,
        open_if_closed: bool,
    ) -> Option<(u64, FocusHandle)> {
        if records.is_empty() {
            self.close_active_popup::<ResumeOverlayState>();
            return None;
        }
        let mut opened = None;
        self.update_state(|state| {
            let already_open = state.popups.is_open::<ResumeOverlayState>();
            if !open_if_closed && !already_open {
                return false;
            }
            let focus = state.popups.open(|_| ResumeOverlayState::new(records));
            let generation = state.popups.generation().expect("opened resume overlay");
            opened = Some((generation, focus));
            true
        });
        opened
    }

    pub fn resume_overlay_is_open(&self) -> bool {
        self.is_popup_open::<ResumeOverlayState>()
    }

    pub fn close_resume_overlay(&self, generation: u64) -> bool {
        self.close_popup::<ResumeOverlayState>(generation)
    }

    pub fn close_active_resume_overlay(&self) -> bool {
        self.close_active_popup::<ResumeOverlayState>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::popups::{ActivePopupRef, PopupSlot};

    fn sample_view(id: u64) -> ResumeRecordView {
        ResumeRecordView {
            id,
            escaped_command: "pi --session s1".into(),
            program: "pi".into(),
            arg_count: 3,
            cwd: Some(r"C:\work".into()),
            report_time: 100,
            suspected_credentials: false,
            warning: None,
        }
    }

    #[test]
    fn resume_overlay_participates_in_popup_slot_exclusivity_and_blocks_shortcuts() {
        let mut slot = PopupSlot::default();
        slot.open(|_| ResumeOverlayState::new(vec![sample_view(1)]));
        assert!(slot.is_open::<ResumeOverlayState>());
        assert!(slot.active().unwrap().blocks_shortcuts());
        assert!(matches!(slot.active_ref(), Some(ActivePopupRef::Resume(_))));

        let generation = slot.generation().unwrap();
        assert!(slot.close_if::<ResumeOverlayState>(generation));
        assert!(!slot.is_open::<ResumeOverlayState>());
    }
}
