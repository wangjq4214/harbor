//! In-window session search bar popup state.

use super::*;

// Fixed chrome height also reserves space for configuration notices below search.
pub const SEARCH_PANEL_HEIGHT: f32 = 48.0;
pub const SEARCH_PANEL_INSET: f32 = 12.0;

#[derive(Clone)]
pub struct SearchUiState {
    pub source: crate::tab_manager::SessionId,
    pub input: TextEditingController,
    pub status: String,
    pub focus: FocusHandle,
    pub(super) cancellation:
        std::rc::Rc<std::cell::RefCell<Option<crate::search::SearchCancellation>>>,
}

impl crate::popups::Popup for SearchUiState {
    fn as_active_ref(&self) -> Option<crate::popups::ActivePopupRef<'_>> {
        Some(crate::popups::ActivePopupRef::Search(self))
    }
    fn focus(&self) -> FocusHandle {
        self.focus
    }
    fn close(&self) {
        self.input.set_text("");
        if let Some(cancellation) = self.cancellation.borrow_mut().take() {
            cancellation.cancel();
        }
    }
    fn notification_inset(&self) -> f32 {
        SEARCH_PANEL_HEIGHT + SEARCH_PANEL_INSET
    }
}
