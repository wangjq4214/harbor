//! Remote search highlight state, delayed busy indicator, and IPC query dispatch.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use harbor_ipc::protocol::{
    ClientMessage, SearchOptionsDto, SearchScopeDto, SearchStatusDto, SessionIdDto,
    SessionSearchSpansDto,
};

use harbor_widget::prelude::FocusHandle;

use super::{RemoteSessionCoordinator, convert};

pub(super) const SEARCH_BUSY_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SearchTarget {
    Main,
    Scratchpad,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SearchBusyState {
    #[default]
    Idle,
    Pending(Instant),
    Published,
}

#[derive(Default)]
pub(super) struct RemoteSearchState {
    highlighted_sessions: HashSet<SessionIdDto>,
    pub(super) busy: SearchBusyState,
    last_total: usize,
    last_active_index: Option<usize>,
    pending_navigation: bool,
}

impl RemoteSearchState {
    fn format_position(active_index: Option<usize>, total: usize) -> String {
        if total == 0 {
            "No Result".to_owned()
        } else {
            let idx = active_index.map_or_else(|| "—".to_owned(), |i| (i + 1).to_string());
            format!("{idx} / {total}")
        }
    }

    fn format_searching_label(active_index: Option<usize>, total: usize) -> String {
        if total > 0 {
            format!(
                "Searching… · {}",
                Self::format_position(active_index, total)
            )
        } else {
            "Searching…".to_owned()
        }
    }

    pub(super) fn clear(&mut self) -> Vec<SessionIdDto> {
        let stale = self.highlighted_sessions.drain().collect();
        self.busy = SearchBusyState::Idle;
        self.last_total = 0;
        self.last_active_index = None;
        self.pending_navigation = false;
        stale
    }

    pub(super) fn mark_pending_navigation(&mut self) {
        self.pending_navigation = true;
    }

    pub(super) fn take_pending_navigation(&mut self) -> bool {
        std::mem::replace(&mut self.pending_navigation, false)
    }

    /// Returns `(published_label, next_deadline)`. Transitions `Pending -> Published`
    /// once the delay elapses so repeated timer ticks do not re-publish `"Searching…"`.
    pub(super) fn advance_busy_timer(&mut self, now: Instant) -> (Option<String>, Option<Instant>) {
        let SearchBusyState::Pending(since) = self.busy else {
            return (None, None);
        };
        let deadline = since + SEARCH_BUSY_DELAY;
        if now >= deadline {
            self.busy = SearchBusyState::Published;
            let label = Self::format_searching_label(self.last_active_index, self.last_total);
            (Some(label), None)
        } else {
            (None, Some(deadline))
        }
    }

    pub(super) fn apply_matches(
        &mut self,
        status: SearchStatusDto,
        active_index: Option<usize>,
        total: usize,
        next_sessions: HashSet<SessionIdDto>,
        now: Instant,
    ) -> (Vec<SessionIdDto>, String) {
        let stale = self
            .highlighted_sessions
            .difference(&next_sessions)
            .copied()
            .collect();
        self.highlighted_sessions = next_sessions;
        self.last_total = total;
        self.last_active_index = active_index;

        let label = match status {
            SearchStatusDto::InvalidRegex => {
                self.busy = SearchBusyState::Idle;
                "Invalid regex".to_owned()
            }
            SearchStatusDto::RegexTooLarge => {
                self.busy = SearchBusyState::Idle;
                "Regex too large".to_owned()
            }
            SearchStatusDto::TooLong => {
                self.busy = SearchBusyState::Idle;
                "Query exceeds 128 UTF-8 bytes".to_owned()
            }
            SearchStatusDto::Searching => match self.busy {
                SearchBusyState::Published => Self::format_searching_label(active_index, total),
                SearchBusyState::Pending(since)
                    if now.saturating_duration_since(since) >= SEARCH_BUSY_DELAY =>
                {
                    self.busy = SearchBusyState::Published;
                    Self::format_searching_label(active_index, total)
                }
                SearchBusyState::Pending(_) => Self::format_position(active_index, total),
                SearchBusyState::Idle => {
                    self.busy = SearchBusyState::Pending(now);
                    Self::format_position(active_index, total)
                }
            },
            SearchStatusDto::Partial => {
                self.busy = SearchBusyState::Idle;
                if total == 0 {
                    "partial/limited · 0".to_owned()
                } else {
                    format!(
                        "partial/limited · {}",
                        Self::format_position(active_index, total)
                    )
                }
            }
            SearchStatusDto::Idle | SearchStatusDto::Complete => {
                self.busy = SearchBusyState::Idle;
                Self::format_position(active_index, total)
            }
        };
        (stale, label)
    }
}

impl RemoteSessionCoordinator {
    pub(super) fn search_state_mut(&mut self, target: SearchTarget) -> &mut RemoteSearchState {
        match target {
            SearchTarget::Main => &mut self.search,
            SearchTarget::Scratchpad => &mut self.scratchpad_search,
        }
    }

    pub(super) fn publish_search_status(&self, target: SearchTarget, label: &str) {
        match target {
            SearchTarget::Main => self.workspace_ui.publish_search_status(label),
            SearchTarget::Scratchpad => self.workspace_ui.scratchpad().publish_search_status(label),
        }
    }

    pub(super) fn active_search_target(&self) -> SearchTarget {
        if self.workspace_ui.scratchpad().is_expanded() {
            SearchTarget::Scratchpad
        } else {
            SearchTarget::Main
        }
    }

    pub(super) fn target_focus_handle(&self, target: SearchTarget) -> FocusHandle {
        match target {
            SearchTarget::Scratchpad => self.workspace_ui.scratchpad().focus_handle(),
            SearchTarget::Main => self.workspace_ui.terminal_focus(),
        }
    }

    pub(super) fn clear_search_highlights(&mut self, target: SearchTarget) {
        let cleared = self.search_state_mut(target).clear();
        for sid in cleared {
            self.panes.clear_highlight_spans(&sid);
        }
    }

    pub(super) fn cancel_search(&mut self, target: SearchTarget) {
        self.clear_search_highlights(target);
        let (session_id, scope) = match target {
            SearchTarget::Main => (self.panes.active_session_id(), SearchScopeDto::default()),
            SearchTarget::Scratchpad => (
                self.panes.scratchpad_session_id(),
                SearchScopeDto::CurrentPane,
            ),
        };
        if let Some(sid) = session_id {
            if target == SearchTarget::Scratchpad {
                self.panes.clear_highlight_spans(&sid);
            }
            self.ipc.send(&ClientMessage::SearchQuery {
                session_id: sid,
                query: None,
                options: SearchOptionsDto::default(),
                scope,
                step: None,
            });
        }
        match target {
            SearchTarget::Main => self.workspace_ui.close_search(),
            SearchTarget::Scratchpad => {
                let _ = self.workspace_ui.scratchpad().close_search();
            }
        }
    }

    pub(super) fn apply_search_matches(
        &mut self,
        target: SearchTarget,
        status: SearchStatusDto,
        active_index: Option<usize>,
        total: usize,
        session_spans: Vec<SessionSearchSpansDto>,
        now: Instant,
    ) {
        let mut next_sessions = HashSet::with_capacity(session_spans.len());
        for entry in session_spans {
            next_sessions.insert(entry.session_id);
            self.panes
                .set_highlight_spans(&entry.session_id, entry.spans);
        }
        let (stale_sessions, label) = self.search_state_mut(target).apply_matches(
            status,
            active_index,
            total,
            next_sessions,
            now,
        );
        for stale in stale_sessions {
            self.panes.clear_highlight_spans(&stale);
        }
        self.publish_search_status(target, &label);
    }

    pub(super) fn send_current_search_query(
        &mut self,
        target: SearchTarget,
        step: Option<harbor_ipc::protocol::SearchStepDto>,
    ) {
        let (source, query, options, ipc_scope, fallback_session) = match target {
            SearchTarget::Main => {
                let Some((source, query)) = self.workspace_ui.search_query() else {
                    return;
                };
                let Some((options, scope)) = self.workspace_ui.search_options() else {
                    return;
                };
                (
                    source,
                    query,
                    options,
                    convert::search_scope_to_dto(scope),
                    self.panes.active_session_id(),
                )
            }
            SearchTarget::Scratchpad => {
                let Some((source, query)) = self.workspace_ui.scratchpad().search_query() else {
                    return;
                };
                let Some(options) = self.workspace_ui.scratchpad().search_options() else {
                    return;
                };
                (
                    source,
                    query,
                    options,
                    SearchScopeDto::CurrentPane,
                    self.panes.scratchpad_session_id(),
                )
            }
        };
        if query.is_empty() {
            self.clear_search_highlights(target);
            self.publish_search_status(target, "No Result");
        }
        let target_session = fallback_session.unwrap_or(SessionIdDto(source.0));
        self.ipc.send(&ClientMessage::SearchQuery {
            session_id: target_session,
            query: (!query.is_empty()).then_some(query),
            options: SearchOptionsDto {
                case_sensitive: options.case_sensitive,
                regex: options.regex,
            },
            scope: ipc_scope,
            step,
        });
    }
}
