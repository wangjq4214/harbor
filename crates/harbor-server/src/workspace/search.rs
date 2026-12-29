//! Cooperative, tick-driven multi-pane/tab scrollback search scheduler.

use std::time::Instant;

use harbor_ipc::protocol::{
    SearchOptionsDto, SearchScopeDto, SearchStatusDto, SearchStepDto, ServerMessage, SessionIdDto,
    SessionSearchSpansDto,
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
    fallback_session_id: Option<SessionIdDto>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SearchSlot {
    Main,
    Scratchpad,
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
        self.fallback_session_id = None;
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

use super::pane_tree::collect_preorder_sessions as collect_preorder;

impl ServerWorkspace {
    fn search_slot(&self, slot: SearchSlot) -> &WorkspaceSearch {
        match slot {
            SearchSlot::Main => &self.search,
            SearchSlot::Scratchpad => &self.scratchpad_search,
        }
    }

    fn search_slot_mut(&mut self, slot: SearchSlot) -> &mut WorkspaceSearch {
        match slot {
            SearchSlot::Main => &mut self.search,
            SearchSlot::Scratchpad => &mut self.scratchpad_search,
        }
    }

    fn start_session_scan(
        &self,
        session_id: SessionIdDto,
        query: &str,
        options: harbor_terminal::search::SearchOptions,
    ) -> Result<ActiveScan, QueryError> {
        let session = self.sessions.get(&session_id).ok_or(QueryError::Empty)?;
        let mut gate = LiteralSearch::default();
        let job = gate.start_with_options(
            &session.terminal,
            query,
            options,
            ReadScope::Retained {
                start_row: 0,
                row_count: usize::MAX,
            },
            ReadBudget::default(),
        )?;
        Ok(ActiveScan {
            session_id,
            gate,
            job,
        })
    }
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
                    .topology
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
                for tab in &self.topology.tabs {
                    collect_preorder(&tab.tree, &mut out);
                }
                out.retain(|sid| self.sessions.contains_key(sid));
                out
            }
        }
    }

    fn build_search_matches_message(
        &self,
        slot: SearchSlot,
        fallback_session_id: SessionIdDto,
    ) -> ServerMessage {
        let search = self.search_slot(slot);
        let session_id = search
            .origin_session
            .or(search.fallback_session_id)
            .unwrap_or(fallback_session_id);
        let mut session_spans = Vec::new();
        for entry in &search.results {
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
            status: search.status,
            active_session_id: search.active_session_id,
            active_index: search.active_index,
            total: search.total,
            session_spans,
        }
    }

    fn queue_next_search_session(&mut self, slot: SearchSlot) {
        if self.search_slot(slot).total >= MAX_SEARCH_RESULTS {
            let search = self.search_slot_mut(slot);
            search.next_session_idx = search.ordered_sessions.len();
            search.status = SearchStatusDto::Partial;
            return;
        }
        let options = to_terminal_options(self.search_slot(slot).options);
        while self.search_slot(slot).next_session_idx
            < self.search_slot(slot).ordered_sessions.len()
        {
            let sid = {
                let search = self.search_slot_mut(slot);
                let sid = search.ordered_sessions[search.next_session_idx];
                search.next_session_idx += 1;
                sid
            };
            if !self.sessions.contains_key(&sid) {
                continue;
            }
            let query = self.search_slot(slot).query.clone();
            match self.start_session_scan(sid, &query, options) {
                Ok(scan) => {
                    let search = self.search_slot_mut(slot);
                    search.active_scan = Some(scan);
                    search.status = SearchStatusDto::Searching;
                    return;
                }
                Err(err) => {
                    self.search_slot_mut(slot).status = map_query_error(err);
                    return;
                }
            }
        }
        let search = self.search_slot_mut(slot);
        search.status = if search.partial {
            SearchStatusDto::Partial
        } else {
            SearchStatusDto::Complete
        };
    }

    pub fn has_pending_search(&self) -> bool {
        self.search.has_pending() || self.scratchpad_search.has_pending()
    }

    pub fn cancel_search(&mut self) {
        self.search.cancel();
        self.scratchpad_search.cancel();
    }

    pub(super) fn cancel_scratchpad_search(&mut self) {
        self.scratchpad_search.cancel();
    }

    pub(super) fn cancel_search_for_session(&mut self, session_id: SessionIdDto) {
        if self.topology.scratchpad_session == Some(session_id) {
            self.scratchpad_search.cancel();
        } else {
            self.search.cancel();
        }
    }

    fn take_dirty_search_update_for(&mut self, slot: SearchSlot) -> Option<ServerMessage> {
        if !self.search_slot(slot).dirty {
            return None;
        }
        let msg = {
            let search = self.search_slot(slot);
            let fallback = search
                .origin_session
                .or(search.fallback_session_id)
                .unwrap_or(SessionIdDto(0));
            self.build_search_matches_message(slot, fallback)
        };
        let search = self.search_slot_mut(slot);
        search.dirty = false;
        if search.origin_session.is_none() {
            search.fallback_session_id = None;
        }
        Some(msg)
    }

    pub fn take_dirty_search_update(&mut self) -> Option<ServerMessage> {
        self.take_dirty_search_update_for(SearchSlot::Main)
            .or_else(|| self.take_dirty_search_update_for(SearchSlot::Scratchpad))
    }

    fn prune_search_slot(&mut self, slot: SearchSlot, session_id: SessionIdDto) -> bool {
        let mut changed = false;
        let cleared_all = {
            let search = self.search_slot_mut(slot);
            if search
                .active_scan
                .as_ref()
                .is_some_and(|scan| scan.session_id == session_id)
                && let Some(mut scan) = search.active_scan.take()
            {
                scan.gate.cancel();
                changed = true;
            }
            let before_ordered = search.ordered_sessions.len();
            search.ordered_sessions.retain(|&sid| sid != session_id);
            if search.ordered_sessions.len() != before_ordered {
                search.next_session_idx =
                    search.next_session_idx.min(search.ordered_sessions.len());
                changed = true;
            }
            let before_results = search.results.len();
            search.results.retain_mut(|entry| {
                if entry.session_id == session_id {
                    entry.gate.cancel();
                    false
                } else {
                    true
                }
            });
            if search.results.len() != before_results {
                changed = true;
            }
            if search.origin_session == Some(session_id) {
                if search.ordered_sessions.is_empty() && search.results.is_empty() {
                    search.cancel();
                    search.fallback_session_id = Some(session_id);
                    search.dirty = true;
                    true
                } else {
                    search.origin_session = search
                        .ordered_sessions
                        .first()
                        .copied()
                        .or_else(|| search.results.first().map(|r| r.session_id));
                    changed = true;
                    false
                }
            } else {
                false
            }
        };
        if cleared_all {
            return true;
        }
        if changed {
            let needs_next = {
                let search = self.search_slot_mut(slot);
                search.recompute_totals();
                search.active_scan.is_none() && search.status == SearchStatusDto::Searching
            };
            if needs_next {
                self.queue_next_search_session(slot);
            }
            self.search_slot_mut(slot).dirty = true;
        }
        changed
    }

    /// Prunes a closed/replaced session from any active or completed search state.
    pub(super) fn prune_search_session(&mut self, session_id: SessionIdDto) -> bool {
        let main_changed = self.prune_search_slot(SearchSlot::Main, session_id);
        let scratchpad_changed = self.prune_search_slot(SearchSlot::Scratchpad, session_id);
        main_changed || scratchpad_changed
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
        let (slot, effective_scope) = if self.topology.scratchpad_session == Some(session_id) {
            (SearchSlot::Scratchpad, SearchScopeDto::CurrentPane)
        } else {
            (SearchSlot::Main, scope)
        };

        let Some(query) = query.filter(|q| !q.is_empty()) else {
            self.search_slot_mut(slot).cancel();
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        };

        let is_same_active = {
            let search = self.search_slot(slot);
            search.origin_session.is_some()
                && search.query == query
                && search.options == options
                && search.scope == effective_scope
                && search.ordered_sessions.contains(&session_id)
        };

        if let Some(step) = step.filter(|_| is_same_active) {
            return self.step_search(slot, session_id, step, now);
        }

        self.search_slot_mut(slot).cancel();
        if query.len() > MAX_QUERY_BYTES {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::TooLong)],
                topology_changed: false,
            };
        }
        let ordered = self.collect_scoped_sessions(session_id, effective_scope);
        let Some(&first_sid) = ordered.first() else {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        };
        if !self.sessions.contains_key(&first_sid) {
            return SearchQueryOutcome {
                messages: vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                topology_changed: false,
            };
        }
        let scan = match self.start_session_scan(first_sid, query, to_terminal_options(options)) {
            Ok(scan) => scan,
            Err(err) => {
                return SearchQueryOutcome {
                    messages: vec![empty_search_matches(session_id, map_query_error(err))],
                    topology_changed: false,
                };
            }
        };
        let ActiveScan { gate, job, .. } = scan;

        {
            let search = self.search_slot_mut(slot);
            search.query = query.to_owned();
            search.options = options;
            search.scope = effective_scope;
            search.origin_session = Some(session_id);
            search.ordered_sessions = ordered;
            search.next_session_idx = 1;
            search.active_scan = Some(ActiveScan {
                session_id: first_sid,
                gate,
                job,
            });
            search.status = SearchStatusDto::Searching;
        }

        SearchQueryOutcome {
            messages: vec![self.build_search_matches_message(slot, session_id)],
            topology_changed: false,
        }
    }

    fn step_search(
        &mut self,
        slot: SearchSlot,
        fallback_session_id: SessionIdDto,
        step: SearchStepDto,
        now: Instant,
    ) -> SearchQueryOutcome {
        let total = self.search_slot(slot).total;
        if total == 0 {
            return SearchQueryOutcome {
                messages: vec![self.build_search_matches_message(slot, fallback_session_id)],
                topology_changed: false,
            };
        }
        let reverse = matches!(step, SearchStepDto::Previous);
        let start = match self.search_slot(slot).active_index {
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
            let Some((vec_idx, local_idx)) = self.search_slot(slot).locate_global(candidate) else {
                continue;
            };
            let target_sid = self.search_slot(slot).results[vec_idx].session_id;
            let search = match slot {
                SearchSlot::Main => &mut self.search,
                SearchSlot::Scratchpad => &mut self.scratchpad_search,
            };
            let Some(session) = self.sessions.get_mut(&target_sid) else {
                continue;
            };
            let Some(target) = search.results[vec_idx].gate.target(
                &session.terminal,
                &search.results[vec_idx].accepted,
                local_idx,
            ) else {
                continue;
            };
            if !session.terminal.navigate_content_target(&target) {
                continue;
            }
            let update_msg = session.capture_terminal_update(now, false);
            search.active_index = Some(candidate);
            search.active_session_id = Some(target_sid);
            let topology_changed = if slot == SearchSlot::Main {
                self.focus_session(target_sid)
            } else {
                false
            };
            let matches_msg = self.build_search_matches_message(slot, fallback_session_id);
            return SearchQueryOutcome {
                messages: vec![update_msg, matches_msg],
                topology_changed,
            };
        }

        // All cached targets failed revalidation (stale text / evicted history).
        {
            let search = self.search_slot_mut(slot);
            for mut entry in search.results.drain(..) {
                entry.gate.cancel();
            }
            search.recompute_totals();
            if search.status == SearchStatusDto::Complete {
                search.status = SearchStatusDto::Partial;
            }
        }
        SearchQueryOutcome {
            messages: vec![self.build_search_matches_message(slot, fallback_session_id)],
            topology_changed: false,
        }
    }

    fn advance_search_slot(&mut self, slot: SearchSlot) -> Vec<ServerMessage> {
        let search = match slot {
            SearchSlot::Main => &mut self.search,
            SearchSlot::Scratchpad => &mut self.scratchpad_search,
        };
        let Some(mut scan) = search.active_scan.take() else {
            return Vec::new();
        };
        let fallback_sid = search.origin_session.unwrap_or(scan.session_id);
        let Some(session) = self.sessions.get(&scan.session_id) else {
            scan.gate.cancel();
            self.queue_next_search_session(slot);
            return vec![self.build_search_matches_message(slot, fallback_sid)];
        };
        let step_status = scan.job.step(&session.terminal);
        if step_status == SearchStatus::Running {
            search.active_scan = Some(scan);
            return Vec::new();
        }
        if matches!(step_status, SearchStatus::Partial(_)) {
            search.partial = true;
        }
        if let Ok(accepted) = scan.gate.accept(&session.terminal, scan.job.into_results()) {
            if matches!(accepted.results().status(), SearchStatus::Partial(_)) {
                search.partial = true;
            }
            let remaining = MAX_SEARCH_RESULTS.saturating_sub(search.total);
            let found = accepted.ranges().len();
            if found > remaining {
                search.partial = true;
            }
            let visible_count = found.min(remaining);
            if visible_count > 0 {
                search.results.push(SessionSearchResults {
                    session_id: scan.session_id,
                    gate: scan.gate,
                    accepted,
                    visible_count,
                });
                search.recompute_totals();
            }
        }
        self.queue_next_search_session(slot);
        vec![self.build_search_matches_message(slot, fallback_sid)]
    }

    /// Advances at most one cooperative `ReadBudget` page across each active scan slot.
    pub fn advance_search(&mut self) -> Vec<ServerMessage> {
        let mut messages = self.advance_search_slot(SearchSlot::Main);
        messages.extend(self.advance_search_slot(SearchSlot::Scratchpad));
        messages
    }
}
