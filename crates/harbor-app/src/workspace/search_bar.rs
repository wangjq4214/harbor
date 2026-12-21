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
    }
    fn notification_inset(&self) -> f32 {
        SEARCH_PANEL_HEIGHT + SEARCH_PANEL_INSET
    }
}

impl WorkspaceUiController {
    pub fn open_search(&self, source: crate::tab_manager::SessionId) {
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
                    input: TextEditingController::with_acceptance("", |text| {
                        text.len() <= harbor_terminal::literal_search::MAX_QUERY_BYTES
                    }),
                    status: "No Result".into(),
                    case_sensitive: true,
                    regex: false,
                    scope: SearchScope::CurrentPane,
                    focus: self.search_focus,
                });
                true
            },
        );
    }

    pub fn close_search(&self) {
        self.update_state_if(
            |state| state.popups.get::<SearchUiState>().is_some(),
            |state| state.popups.close_active_if::<SearchUiState>(),
        );
    }

    pub fn search_focus(&self) -> FocusHandle {
        self.search_focus
    }

    pub fn search_query(&self) -> Option<(crate::tab_manager::SessionId, String)> {
        let state = self.store.state().read();
        let search = state.popups.get::<SearchUiState>()?;
        Some((search.source, search.input.text()))
    }

    pub fn sync_search_source(&self, active: Option<crate::tab_manager::SessionId>) {
        if self
            .search_query()
            .is_some_and(|(source, _)| Some(source) != active)
        {
            self.close_search();
        }
    }

    /// Retargets the open search popup to a new active session without closing
    /// it or clearing the query, options, scope, or popup generation.
    pub fn retarget_search_source(&self, active: crate::tab_manager::SessionId) {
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

    pub fn search_options(
        &self,
    ) -> Option<(harbor_terminal::literal_search::SearchOptions, SearchScope)> {
        let state = self.store.state().read();
        let search = state.popups.get::<SearchUiState>()?;
        Some((
            harbor_terminal::literal_search::SearchOptions {
                case_sensitive: search.case_sensitive,
                regex: search.regex,
            },
            search.scope,
        ))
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
        self.update_search(|search| {
            search.case_sensitive = !search.case_sensitive;
            search.case_sensitive
        })
    }

    pub fn toggle_search_regex(&self) -> Option<bool> {
        self.update_search(|search| {
            search.regex = !search.regex;
            search.regex
        })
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
                    .is_some_and(|search| search.status != status)
            },
            |state| {
                state
                    .popups
                    .update::<SearchUiState>(|search| search.status = status.into());
                true
            },
        );
    }
}
