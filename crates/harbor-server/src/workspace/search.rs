//! Cooperative, tick-driven multi-pane/tab scrollback search scheduler.

use std::time::Instant;

use harbor_ipc::protocol::{
    PaneNodeDto, SearchOptionsDto, SearchScopeDto, SearchStatusDto, SearchStepDto, ServerMessage,
    SessionIdDto, SessionSearchSpansDto,
};
use harbor_terminal::{
    literal_search::{
        AcceptedSearch, LiteralSearch, MAX_QUERY_BYTES, MAX_SEARCH_RESULTS, QueryError, SearchJob,
        SearchOptions, SearchStatus,
    },
    read_model::{ReadBudget, ReadScope},
};

use super::ServerWorkspace;

/// Result of handling a `ClientMessage::SearchQuery`.
pub struct SearchQueryOutcome {
    pub messages: Vec<ServerMessage>,
    pub topology_changed: bool,
}

struct SessionSearchResults {
    session_id: SessionIdDto,
    gate: LiteralSearch,
    accepted: AcceptedSearch,
    visible_count: usize,
}

struct ActiveScan {
    session_id: SessionIdDto,
    gate: LiteralSearch,
    job: SearchJob,
}

#[derive(Default)]
pub(super) struct WorkspaceSearch {
    query: String,
    options: SearchOptionsDto,
    scope: SearchScopeDto,
    origin_session: Option<SessionIdDto>,
    ordered_sessions: Vec<SessionIdDto>,
    next_session_idx: usize,
    active_scan: Option<ActiveScan>,
    results: Vec<SessionSearchResults>,
    total: usize,
    partial: bool,
    status: SearchStatusDto,
    active_index: Option<usize>,
    active_session_id: Option<SessionIdDto>,
    dirty: bool,
}

impl WorkspaceSearch {
    pub(super) fn cancel(&mut self) {
        if let Some(mut scan) = self.active_scan.take() {
            scan.gate.cancel();
        }
        for mut entry in self.results.drain(..) {
            entry.gate.cancel();
        }
        self.query.clear();
        self.origin_session = None;
        self.ordered_sessions.clear();
        self.next_session_idx = 0;
        self.total = 0;
        self.partial = false;
        self.status = SearchStatusDto::Idle;
        self.active_index = None;
        self.active_session_id = None;
        self.dirty = false;
    }

    pub(super) fn has_pending(&self) -> bool {
        self.active_scan.is_some()
    }

    fn locate_global(&self, global_idx: usize) -> Option<(usize, usize)> {
        let mut remaining = global_idx;
        for (vec_idx, entry) in self.results.iter().enumerate() {
            if remaining < entry.visible_count {
                return Some((vec_idx, remaining));
            }
            remaining -= entry.visible_count;
        }
        None
    }

    fn recompute_totals(&mut self) {
        self.total = self.results.iter().map(|r| r.visible_count).sum();
        if self.total == 0 {
            self.active_index = None;
            self.active_session_id = None;
        } else if let Some(idx) = self.active_index {
            let clamped = idx.min(self.total - 1);
            self.active_index = Some(clamped);
            self.active_session_id = self
                .locate_global(clamped)
                .map(|(vec_idx, _)| self.results[vec_idx].session_id);
        } else {
            self.active_index = Some(0);
            self.active_session_id = self.results.first().map(|r| r.session_id);
        }
    }
}

fn to_terminal_options(options: SearchOptionsDto) -> SearchOptions {
    SearchOptions {
        case_sensitive: options.case_sensitive,
        regex: options.regex,
    }
}

fn map_query_error(err: QueryError) -> SearchStatusDto {
    match err {
        QueryError::TooLong => SearchStatusDto::TooLong,
        QueryError::InvalidRegex => SearchStatusDto::InvalidRegex,
        QueryError::RegexTooLarge => SearchStatusDto::RegexTooLarge,
        QueryError::Empty | QueryError::InvalidBudget => SearchStatusDto::Idle,
    }
}

pub(crate) fn empty_search_matches(
    session_id: SessionIdDto,
    status: SearchStatusDto,
) -> ServerMessage {
    ServerMessage::SearchMatches {
        session_id,
        status,
        active_session_id: None,
        active_index: None,
        total: 0,
        session_spans: Vec::new(),
    }
}

fn collect_preorder(node: &PaneNodeDto, out: &mut Vec<SessionIdDto>) {
    match node {
        PaneNodeDto::Leaf { session_id, .. } => out.push(*session_id),
        PaneNodeDto::Split { first, second, .. } => {
            collect_preorder(first, out);
            collect_preorder(second, out);
        }
    }
}

impl ServerWorkspace {
    fn collect_scoped_sessions(
        &self,
        origin: SessionIdDto,
        scope: SearchScopeDto,
    ) -> Vec<SessionIdDto> {
        match scope {
            SearchScopeDto::CurrentPane => {
                if self.sessions.contains_key(&origin) {
                    vec![origin]
                } else {
                    Vec::new()
                }
            }
            SearchScopeDto::CurrentTab => {
                let Some(tab) = self
                    .tabs
                    .iter()
                    .find(|t| t.panes.iter().any(|p| p.session_id == origin))
                else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                collect_preorder(&tab.tree, &mut out);
                out.retain(|sid| self.sessions.contains_key(sid));
                out
            }
            SearchScopeDto::AllTabs => {
                let mut out = Vec::new();
                for tab in &self.tabs {
                    collect_preorder(&tab.tree, &mut out);
                }
                out.retain(|sid| self.sessions.contains_key(sid));
                out
            }
        }
    }

    fn build_search_matches_message(&self, fallback_session_id: SessionIdDto) -> ServerMessage {
        let session_id = self.search.origin_session.unwrap_or(fallback_session_id);
        let mut session_spans = Vec::new();
        for entry in &self.search.results {
            let Some(session) = self.sessions.get(&entry.session_id) else {
                continue;
            };
            let slice = &entry.accepted.ranges()[..entry.visible_count];
            let spans = session
                .terminal
                .project_content_ranges(slice)
                .into_iter()
                .map(|span| (span.row as u64, span.start_col, span.end_col))
                .collect::<Vec<_>>();
            if !spans.is_empty() {
                session_spans.push(SessionSearchSpansDto {
                    session_id: entry.session_id,
                    spans,
                });
            }
        }
        ServerMessage::SearchMatches {
            session_id,
            status: self.search.status,
            active_session_id: self.search.active_session_id,
            active_index: self.search.active_index,
            total: self.search.total,
            session_spans,
        }
    }

    fn queue_next_search_session(&mut self) {
        if self.search.total >= MAX_SEARCH_RESULTS {
            self.search.next_session_idx = self.search.ordered_sessions.len();
            self.search.status = SearchStatusDto::Partial;
            return;
        }
        let options = to_terminal_options(self.search.options);
        while self.search.next_session_idx < self.search.ordered_sessions.len() {
            let sid = self.search.ordered_sessions[self.search.next_session_idx];
            self.search.next_session_idx += 1;
            let Some(session) = self.sessions.get(&sid) else {
                continue;
            };
            let mut gate = LiteralSearch::default();
            match gate.start_with_options(
                &session.terminal,
                &self.search.query,
                options,
                ReadScope::Retained {
                    start_row: 0,
                    row_count: usize::MAX,
                },
                ReadBudget::default(),
            ) {
                Ok(job) => {
                    self.search.active_scan = Some(ActiveScan {
                        session_id: sid,
                        gate,
                        job,
                    });
                    self.search.status = SearchStatusDto::Searching;
                    return;
                }
                Err(err) => {
                    self.search.status = map_query_error(err);
                    return;
                }
            }
        }
        self.search.status = if self.search.partial {
            SearchStatusDto::Partial
        } else {
            SearchStatusDto::Complete
        };
    }

    pub fn has_pending_search(&self) -> bool {
        self.search.has_pending()
    }

    pub fn cancel_search(&mut self) {
        self.search.cancel();
    }

    pub fn take_dirty_search_update(&mut self) -> Option<ServerMessage> {
        if !self.search.dirty {
            return None;
        }
        self.search.dirty = false;
        let fallback = self.search.origin_session.unwrap_or(SessionIdDto(0));
        Some(self.build_search_matches_message(fallback))
    }

    /// Prunes a closed/replaced session from any active or completed search state.
    pub(super) fn prune_search_session(&mut self, session_id: SessionIdDto) -> bool {
        let mut changed = false;
        if self
            .search
            .active_scan
            .as_ref()
            .is_some_and(|scan| scan.session_id == session_id)
            && let Some(mut scan) = self.search.active_scan.take()
        {
            scan.gate.cancel();
            changed = true;
        }
        let before_ordered = self.search.ordered_sessions.len();
        self.search
            .ordered_sessions
            .retain(|&sid| sid != session_id);
        if self.search.ordered_sessions.len() != before_ordered {
            self.search.next_session_idx = self
                .search
                .next_session_idx
                .min(self.search.ordered_sessions.len());
            changed = true;
        }
        let before_results = self.search.results.len();
        self.search.results.retain_mut(|entry| {
            if entry.session_id == session_id {
                entry.gate.cancel();
                false
            } else {
                true
            }
        });
        if self.search.results.len() != before_results {
            changed = true;
        }
        if self.search.origin_session == Some(session_id) {
            if self.search.ordered_sessions.is_empty() && self.search.results.is_empty() {
                self.search.cancel();
                self.search.dirty = true;
                return true;
            }
            self.search.origin_session = self
                .search
                .ordered_sessions
                .first()
                .copied()
                .or_else(|| self.search.results.first().map(|r| r.session_id));
            changed = true;
        }
        if changed {
            self.search.recompute_totals();
            if self.search.active_scan.is_none() && self.search.status == SearchStatusDto::Searching
            {
                self.queue_next_search_session();
            }
            self.search.dirty = true;
        }
        changed
    }

    pub fn search_query(
        &mut self,
        session_id: SessionIdDto,
        query: Option<&str>,
        options: SearchOptionsDto,
        scope: SearchScopeDto,
        step: Option<SearchStepDto>,
        now: Instant,
    ) -> SearchQueryOutcome {
        let Some(query) = query.filter(|q| !q.is_empty()) else {
            self.search.cancel();
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        };

        let is_same_active = self.search.origin_session.is_some()
            && self.search.query == query
            && self.search.options == options
            && self.search.scope == scope
            && self.search.ordered_sessions.contains(&session_id);

        if step.is_some() && is_same_active {
            return self.step_search(session_id, step.unwrap(), now);
        }

        self.search.cancel();
        if query.len() > MAX_QUERY_BYTES {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::TooLong)],
                topology_changed: false,
            };
        }
        let ordered = self.collect_scoped_sessions(session_id, scope);
        let Some(&first_sid) = ordered.first() else {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        };
        let Some(first_session) = self.sessions.get(&first_sid) else {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        };
        let mut gate = LiteralSearch::default();
        let job = match gate.start_with_options(
            &first_session.terminal,
            query,
            to_terminal_options(options),
            ReadScope::Retained {
                start_row: 0,
                row_count: usize::MAX,
            },
            ReadBudget::default(),
        ) {
            Ok(job) => job,
            Err(err) => {
                return SearchQueryOutcome {
                    messages: vec![empty_search_matches(session_id, map_query_error(err))],
                    topology_changed: false,
                };
            }
        };

        self.search.query = query.to_owned();
        self.search.options = options;
        self.search.scope = scope;
        self.search.origin_session = Some(session_id);
        self.search.ordered_sessions = ordered;
        self.search.next_session_idx = 1;
        self.search.active_scan = Some(ActiveScan {
            session_id: first_sid,
            gate,
            job,
        });
        self.search.status = SearchStatusDto::Searching;

        SearchQueryOutcome {
            messages: vec![self.build_search_matches_message(session_id)],
            topology_changed: false,
        }
    }

    fn step_search(
        &mut self,
        fallback_session_id: SessionIdDto,
        step: SearchStepDto,
        now: Instant,
    ) -> SearchQueryOutcome {
        let total = self.search.total;
        if total == 0 {
            return SearchQueryOutcome {
                messages: vec![self.build_search_matches_message(fallback_session_id)],
                topology_changed: false,
            };
        }
        let reverse = matches!(step, SearchStepDto::Previous);
        let start = match self.search.active_index {
            Some(idx) if reverse => (idx + total - 1) % total,
            Some(idx) => (idx + 1) % total,
            None if reverse => total - 1,
            None => 0,
        };
        for offset in 0..total {
            let candidate = if reverse {
                (start + total - offset) % total
            } else {
                (start + offset) % total
            };
            let Some((vec_idx, local_idx)) = self.search.locate_global(candidate) else {
                continue;
            };
            let target_sid = self.search.results[vec_idx].session_id;
            let Some(session) = self.sessions.get_mut(&target_sid) else {
                continue;
            };
            let Some(target) = self.search.results[vec_idx].gate.target(
                &session.terminal,
                &self.search.results[vec_idx].accepted,
                local_idx,
            ) else {
                continue;
            };
            if !session.terminal.navigate_content_target(&target) {
                continue;
            }
            let update_msg = session.capture_terminal_update(now, false);
            self.search.active_index = Some(candidate);
            self.search.active_session_id = Some(target_sid);
            let topology_changed = self.focus_session(target_sid);
            let matches_msg = self.build_search_matches_message(fallback_session_id);
            return SearchQueryOutcome {
                messages: vec![update_msg, matches_msg],
                topology_changed,
            };
        }

        // All cached targets failed revalidation (stale text / evicted history).
        for mut entry in self.search.results.drain(..) {
            entry.gate.cancel();
        }
        self.search.recompute_totals();
        if self.search.status == SearchStatusDto::Complete {
            self.search.status = SearchStatusDto::Partial;
        }
        SearchQueryOutcome {
            messages: vec![self.build_search_matches_message(fallback_session_id)],
            topology_changed: false,
        }
    }

    /// Advances at most one cooperative `ReadBudget` page across the active scan.
    pub fn advance_search(&mut self) -> Vec<ServerMessage> {
        let Some(mut scan) = self.search.active_scan.take() else {
            return Vec::new();
        };
        let fallback_sid = self.search.origin_session.unwrap_or(scan.session_id);
        let Some(session) = self.sessions.get(&scan.session_id) else {
            scan.gate.cancel();
            self.queue_next_search_session();
            return vec![self.build_search_matches_message(fallback_sid)];
        };
        let step_status = scan.job.step(&session.terminal);
        if step_status == SearchStatus::Running {
            self.search.active_scan = Some(scan);
            return Vec::new();
        }
        if matches!(step_status, SearchStatus::Partial(_)) {
            self.search.partial = true;
        }
        if let Ok(accepted) = scan.gate.accept(&session.terminal, scan.job.into_results()) {
            if matches!(accepted.results().status(), SearchStatus::Partial(_)) {
                self.search.partial = true;
            }
            let remaining = MAX_SEARCH_RESULTS.saturating_sub(self.search.total);
            let found = accepted.ranges().len();
            if found > remaining {
                self.search.partial = true;
            }
            let visible_count = found.min(remaining);
            if visible_count > 0 {
                self.search.results.push(SessionSearchResults {
                    session_id: scan.session_id,
                    gate: scan.gate,
                    accepted,
                    visible_count,
                });
                self.search.recompute_totals();
            }
        }
        self.queue_next_search_session();
        vec![self.build_search_matches_message(fallback_sid)]
    }
}
