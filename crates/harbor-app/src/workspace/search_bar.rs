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

/// Shared search input, status, and matching option state embedded by both
/// the main workspace search bar and the floating scratchpad search bar.
#[derive(Clone)]
pub struct SearchSessionState {
    pub input: TextEditingController,
    pub status: String,
    pub case_sensitive: bool,
    pub regex: bool,
}

impl Default for SearchSessionState {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchSessionState {
    pub fn new() -> Self {
        Self {
            input: TextEditingController::with_acceptance("", |text| {
                text.len() <= harbor_terminal::search::MAX_QUERY_BYTES
            }),
            status: "No Result".into(),
            case_sensitive: true,
            regex: false,
        }
    }

    pub fn reset_text(&self) {
        self.input.set_text("");
    }

    pub fn options(&self) -> harbor_terminal::search::SearchOptions {
        harbor_terminal::search::SearchOptions {
            case_sensitive: self.case_sensitive,
            regex: self.regex,
        }
    }

    pub fn toggle_case_sensitive(&mut self) -> bool {
        self.case_sensitive = !self.case_sensitive;
        self.case_sensitive
    }

    pub fn toggle_regex(&mut self) -> bool {
        self.regex = !self.regex;
        self.regex
    }

    pub fn set_status(&mut self, status: &str) -> bool {
        if self.status == status {
            return false;
        }
        self.status = status.into();
        true
    }
}

#[derive(Clone)]
pub struct SearchUiState {
    pub source: crate::tab_model::SessionId,
    pub session: SearchSessionState,
    pub scope: SearchScope,
    pub focus: FocusHandle,
}

impl std::ops::Deref for SearchUiState {
    type Target = SearchSessionState;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl std::ops::DerefMut for SearchUiState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.session
    }
}

impl crate::overlay::popups::Popup for SearchUiState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::Search(self))
    }
    fn focus(&self) -> FocusHandle {
        self.focus
    }
    fn close(&self) {
        self.session.reset_text();
    }
    fn notification_inset(&self) -> f32 {
        SEARCH_PANEL_HEIGHT + SEARCH_PANEL_INSET
    }
}

impl WorkspaceUiController {
    pub fn open_search(&self, source: crate::tab_model::SessionId) {
        self.update_state_if(
            |state| {
                !state
                    .popups
                    .get::<SearchUiState>()
                    .is_some_and(|search| search.source == source)
            },
            |state| {
                state.popups.open(|_| SearchUiState {
                    source,
                    session: SearchSessionState::new(),
                    scope: SearchScope::CurrentPane,
                    focus: self.search_focus,
                });
                true
            },
        );
    }

    pub fn close_search(&self) {
        self.close_active_popup::<SearchUiState>();
    }

    pub fn search_focus(&self) -> FocusHandle {
        self.search_focus
    }

    pub fn search_query(&self) -> Option<(crate::tab_model::SessionId, String)> {
        let state = self.store.state().read();
        let search = state.popups.get::<SearchUiState>()?;
        Some((search.source, search.session.input.text()))
    }

    pub fn sync_search_source(&self, active: Option<crate::tab_model::SessionId>) {
        if self
            .search_query()
            .is_some_and(|(source, _)| Some(source) != active)
        {
            self.close_search();
        }
    }

    /// Retargets the open search popup to a new active session without closing
    /// it or clearing the query, options, scope, or popup generation.
    pub fn retarget_search_source(&self, active: crate::tab_model::SessionId) {
        self.update_state_if(
            |state| {
                state
                    .popups
                    .get::<SearchUiState>()
                    .is_some_and(|search| search.source != active)
            },
            |state| {
                state
                    .popups
                    .update::<SearchUiState>(|search| search.source = active);
                true
            },
        );
    }

    pub fn search_options(&self) -> Option<(harbor_terminal::search::SearchOptions, SearchScope)> {
        let state = self.store.state().read();
        let search = state.popups.get::<SearchUiState>()?;
        Some((search.session.options(), search.scope))
    }

    fn update_search<R>(&self, f: impl FnOnce(&mut SearchUiState) -> R) -> Option<R> {
        let mut out = None;
        self.update_state_if(
            |state| state.popups.get::<SearchUiState>().is_some(),
            |state| {
                state.popups.update::<SearchUiState>(|search| {
                    out = Some(f(search));
                });
                true
            },
        );
        out
    }

    pub fn toggle_search_case_sensitive(&self) -> Option<bool> {
        self.update_search(|search| search.session.toggle_case_sensitive())
    }

    pub fn toggle_search_regex(&self) -> Option<bool> {
        self.update_search(|search| search.session.toggle_regex())
    }

    pub fn cycle_search_scope(&self) -> Option<SearchScope> {
        self.update_search(|search| {
            search.scope = search.scope.cycle();
            search.scope
        })
    }

    pub fn publish_search_status(&self, status: &str) {
        self.update_state_if(
            |state| {
                state
                    .popups
                    .get::<SearchUiState>()
                    .is_some_and(|search| search.session.status != status)
            },
            |state| {
                state.popups.update::<SearchUiState>(|search| {
                    let _ = search.session.set_status(status);
                });
                true
            },
        );
    }

    /// Handles search input changes inside the controller so presentation layers
    /// remain declarative. Returns `false` if the search generation is stale.
    pub fn on_search_input_changed(&self, is_scratchpad: bool, generation: u64) -> bool {
        if is_scratchpad {
            if !self.scratchpad().is_search_generation_current(generation) {
                return false;
            }
            self.scratchpad().publish_search_status("No Result");
        } else {
            if !self.is_popup_generation_current(generation) {
                return false;
            }
            self.publish_search_status("No Result");
        }
        true
    }
}
