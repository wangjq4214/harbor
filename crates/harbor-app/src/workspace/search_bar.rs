//! In-window session search bar popup state.

use super::*;

// Fixed chrome height also reserves space for configuration notices below search.
pub const SEARCH_PANEL_HEIGHT: f32 = 42.0;
pub const SEARCH_PANEL_INSET: f32 = 12.0;

/// Target scope for enhanced scrollback search.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchScope {
    #[default]
    CurrentPane,
    CurrentTab,
    AllTabs,
}

impl SearchScope {
    pub fn cycle(self) -> Self {
        match self {
            Self::CurrentPane => Self::CurrentTab,
            Self::CurrentTab => Self::AllTabs,
            Self::AllTabs => Self::CurrentPane,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CurrentPane => "Current pane",
            Self::CurrentTab => "Current tab",
            Self::AllTabs => "All tabs",
        }
    }
}

#[derive(Clone)]
pub struct SearchUiState {
    pub source: crate::tab_manager::SessionId,
    pub input: TextEditingController,
    pub status: String,
    pub case_sensitive: bool,
    pub regex: bool,
    pub scope: SearchScope,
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
