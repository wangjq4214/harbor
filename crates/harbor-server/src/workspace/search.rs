//! Cooperative, tick-driven multi-pane/tab scrollback search scheduler.

use std::collections::HashMap;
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

use super::pane_tree::collect_preorder_sessions as collect_preorder;
use super::topology_state::WorkspaceTopology;
use super::{ServerSession, ServerWorkspace};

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
struct WorkspaceSearch {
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
pub(super) enum SearchSlot {
    Main = 0,
    Scratchpad = 1,
}

impl SearchSlot {
    const ALL: [Self; 2] = [Self::Main, Self::Scratchpad];

    const fn index(self) -> usize {
        self as usize
    }
}

impl WorkspaceSearch {
    fn cancel(&mut self) {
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

    fn has_pending(&self) -> bool {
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

    fn build_matches_message(
        &self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
        fallback_session_id: SessionIdDto,
    ) -> ServerMessage {
        let session_id = self
            .origin_session
            .or(self.fallback_session_id)
            .unwrap_or(fallback_session_id);
        let mut session_spans = Vec::new();
        for entry in &self.results {
            let Some(session) = sessions.get(&entry.session_id) else {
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
            status: self.status,
            active_session_id: self.active_session_id,
            active_index: self.active_index,
            total: self.total,
            session_spans,
        }
    }

    fn queue_next_session(&mut self, sessions: &HashMap<SessionIdDto, ServerSession>) {
        if self.total >= MAX_SEARCH_RESULTS {
            self.next_session_idx = self.ordered_sessions.len();
            self.status = SearchStatusDto::Partial;
            return;
        }
        let options = to_terminal_options(self.options);
        while self.next_session_idx < self.ordered_sessions.len() {
            let sid = self.ordered_sessions[self.next_session_idx];
            self.next_session_idx += 1;
            if !sessions.contains_key(&sid) {
                continue;
            }
            match start_session_scan(sessions, sid, &self.query, options) {
                Ok(scan) => {
                    self.active_scan = Some(scan);
                    self.status = SearchStatusDto::Searching;
                    return;
                }
                Err(err) => {
                    self.status = map_query_error(err);
                    return;
                }
            }
        }
        self.status = if self.partial {
            SearchStatusDto::Partial
        } else {
            SearchStatusDto::Complete
        };
    }

    fn prune_session(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
        session_id: SessionIdDto,
    ) -> bool {
        let mut changed = false;
        if self
            .active_scan
            .as_ref()
            .is_some_and(|scan| scan.session_id == session_id)
            && let Some(mut scan) = self.active_scan.take()
        {
            scan.gate.cancel();
            changed = true;
        }
        let before_ordered = self.ordered_sessions.len();
        self.ordered_sessions.retain(|&sid| sid != session_id);
        if self.ordered_sessions.len() != before_ordered {
            self.next_session_idx = self.next_session_idx.min(self.ordered_sessions.len());
            changed = true;
        }
        let before_results = self.results.len();
        self.results.retain_mut(|entry| {
            if entry.session_id == session_id {
                entry.gate.cancel();
                false
            } else {
                true
            }
        });
        if self.results.len() != before_results {
            changed = true;
        }
        if self.origin_session == Some(session_id) {
            if self.ordered_sessions.is_empty() && self.results.is_empty() {
                self.cancel();
                self.fallback_session_id = Some(session_id);
                self.dirty = true;
                return true;
            }
            self.origin_session = self
                .ordered_sessions
                .first()
                .copied()
                .or_else(|| self.results.first().map(|r| r.session_id));
            changed = true;
        }
        if changed {
            self.recompute_totals();
            if self.active_scan.is_none() && self.status == SearchStatusDto::Searching {
                self.queue_next_session(sessions);
            }
            self.dirty = true;
        }
        changed
    }

    fn advance(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
    ) -> Option<ServerMessage> {
        let mut scan = self.active_scan.take()?;
        let fallback_sid = self.origin_session.unwrap_or(scan.session_id);
        let Some(session) = sessions.get(&scan.session_id) else {
            scan.gate.cancel();
            self.queue_next_session(sessions);
            return Some(self.build_matches_message(sessions, fallback_sid));
        };
        let step_status = scan.job.step(&session.terminal);
        if step_status == SearchStatus::Running {
            self.active_scan = Some(scan);
            return None;
        }
        if matches!(step_status, SearchStatus::Partial(_)) {
            self.partial = true;
        }
        if let Ok(accepted) = scan.gate.accept(&session.terminal, scan.job.into_results()) {
            if matches!(accepted.results().status(), SearchStatus::Partial(_)) {
                self.partial = true;
            }
            let remaining = MAX_SEARCH_RESULTS.saturating_sub(self.total);
            let found = accepted.ranges().len();
            if found > remaining {
                self.partial = true;
            }
            let visible_count = found.min(remaining);
            if visible_count > 0 {
                self.results.push(SessionSearchResults {
                    session_id: scan.session_id,
                    gate: scan.gate,
                    accepted,
                    visible_count,
                });
                self.recompute_totals();
            }
        }
        self.queue_next_session(sessions);
        Some(self.build_matches_message(sessions, fallback_sid))
    }

    fn take_dirty(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
    ) -> Option<ServerMessage> {
        if !self.dirty {
            return None;
        }
        let fallback = self
            .origin_session
            .or(self.fallback_session_id)
            .unwrap_or(SessionIdDto(0));
        let msg = self.build_matches_message(sessions, fallback);
        self.dirty = false;
        if self.origin_session.is_none() {
            self.fallback_session_id = None;
        }
        Some(msg)
    }
}

/// Owns both isolated search slots (main workspace and floating scratchpad, ADR 0137).
#[derive(Default)]
pub(super) struct SearchCoordinator {
    slots: [WorkspaceSearch; 2],
}

impl SearchCoordinator {
    #[cfg(test)]
    pub(super) fn slot_has_pending(&self, slot: SearchSlot) -> bool {
        self.slots[slot.index()].has_pending()
    }

    pub(super) fn has_pending(&self) -> bool {
        self.slots.iter().any(WorkspaceSearch::has_pending)
    }

    pub(super) fn cancel_all(&mut self) {
        for slot in &mut self.slots {
            slot.cancel();
        }
    }

    pub(super) fn cancel_slot(&mut self, slot: SearchSlot) {
        self.slots[slot.index()].cancel();
    }

    pub(super) fn take_dirty(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
    ) -> Option<ServerMessage> {
        for slot in &mut self.slots {
            if let Some(msg) = slot.take_dirty(sessions) {
                return Some(msg);
            }
        }
        None
    }

    pub(super) fn prune_session(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
        session_id: SessionIdDto,
    ) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            changed |= slot.prune_session(sessions, session_id);
        }
        changed
    }

    pub(super) fn advance(
        &mut self,
        sessions: &HashMap<SessionIdDto, ServerSession>,
    ) -> Vec<ServerMessage> {
        let mut messages = Vec::new();
        for slot in SearchSlot::ALL {
            if let Some(msg) = self.slots[slot.index()].advance(sessions) {
                messages.push(msg);
            }
        }
        messages
    }

    /// Executes a query or step against the appropriate slot. Returns `(messages, focus_target)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute(
        &mut self,
        topology: &WorkspaceTopology,
        sessions: &mut HashMap<SessionIdDto, ServerSession>,
        session_id: SessionIdDto,
        query: Option<&str>,
        options: SearchOptionsDto,
        scope: SearchScopeDto,
        step: Option<SearchStepDto>,
        now: Instant,
    ) -> (Vec<ServerMessage>, Option<SessionIdDto>) {
        let (slot, effective_scope) = if topology.scratchpad_session == Some(session_id) {
            (SearchSlot::Scratchpad, SearchScopeDto::CurrentPane)
        } else {
            (SearchSlot::Main, scope)
        };
        let state = &mut self.slots[slot.index()];

        let Some(query) = query.filter(|q| !q.is_empty()) else {
            state.cancel();
            return (
                vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                None,
            );
        };

        let is_same_active = state.origin_session.is_some()
            && state.query == query
            && state.options == options
            && state.scope == effective_scope
            && state.ordered_sessions.contains(&session_id);

        if let Some(step) = step.filter(|_| is_same_active) {
            return step_search(state, slot, sessions, session_id, step, now);
        }

        state.cancel();
        if query.len() > MAX_QUERY_BYTES {
            return (
                vec![empty_search_matches(session_id, SearchStatusDto::TooLong)],
                None,
            );
        }
        let ordered = collect_scoped_sessions(topology, sessions, session_id, effective_scope);
        let Some(&first_sid) = ordered.first() else {
            return (
                vec![empty_search_matches(session_id, SearchStatusDto::Idle)],
                None,
            );
        };
        let scan =
            match start_session_scan(sessions, first_sid, query, to_terminal_options(options)) {
                Ok(scan) => scan,
                Err(err) => {
                    return (
                        vec![empty_search_matches(session_id, map_query_error(err))],
                        None,
                    );
                }
            };
        state.query = query.to_owned();
        state.options = options;
        state.scope = effective_scope;
        state.origin_session = Some(session_id);
        state.ordered_sessions = ordered;
        state.next_session_idx = 1;
        state.active_scan = Some(scan);
        state.status = SearchStatusDto::Searching;
        (
            vec![state.build_matches_message(sessions, session_id)],
            None,
        )
    }
}

fn step_search(
    search: &mut WorkspaceSearch,
    slot: SearchSlot,
    sessions: &mut HashMap<SessionIdDto, ServerSession>,
    fallback_session_id: SessionIdDto,
    step: SearchStepDto,
    now: Instant,
) -> (Vec<ServerMessage>, Option<SessionIdDto>) {
    let total = search.total;
    if total == 0 {
        return (
            vec![search.build_matches_message(sessions, fallback_session_id)],
            None,
        );
    }
    let reverse = matches!(step, SearchStepDto::Previous);
    let start = match search.active_index {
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
        let Some((vec_idx, local_idx)) = search.locate_global(candidate) else {
            continue;
        };
        let target_sid = search.results[vec_idx].session_id;
        let Some(session) = sessions.get_mut(&target_sid) else {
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
        let focus_target = (slot == SearchSlot::Main).then_some(target_sid);
        let matches_msg = search.build_matches_message(sessions, fallback_session_id);
        return (vec![update_msg, matches_msg], focus_target);
    }

    // All cached targets failed revalidation (stale text / evicted history).
    for mut entry in search.results.drain(..) {
        entry.gate.cancel();
    }
    search.recompute_totals();
    if search.status == SearchStatusDto::Complete {
        search.status = SearchStatusDto::Partial;
    }
    (
        vec![search.build_matches_message(sessions, fallback_session_id)],
        None,
    )
}

fn start_session_scan(
    sessions: &HashMap<SessionIdDto, ServerSession>,
    session_id: SessionIdDto,
    query: &str,
    options: harbor_terminal::search::SearchOptions,
) -> Result<ActiveScan, QueryError> {
    let session = sessions.get(&session_id).ok_or(QueryError::Empty)?;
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
    topology: &WorkspaceTopology,
    sessions: &HashMap<SessionIdDto, ServerSession>,
    origin: SessionIdDto,
    scope: SearchScopeDto,
) -> Vec<SessionIdDto> {
    match scope {
        SearchScopeDto::CurrentPane => {
            if sessions.contains_key(&origin) {
                vec![origin]
            } else {
                Vec::new()
            }
        }
        SearchScopeDto::CurrentTab => {
            let Some(tab) = topology
                .tabs
                .iter()
                .find(|t| t.panes.iter().any(|p| p.session_id == origin))
            else {
                return Vec::new();
            };
            let mut out = Vec::new();
            collect_preorder(&tab.tree, &mut out);
            out.retain(|sid| sessions.contains_key(sid));
            out
        }
        SearchScopeDto::AllTabs => {
            let mut out = Vec::new();
            for tab in &topology.tabs {
                collect_preorder(&tab.tree, &mut out);
            }
            out.retain(|sid| sessions.contains_key(sid));
            out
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

impl ServerWorkspace {
    pub fn has_pending_search(&self) -> bool {
        self.search.has_pending()
    }

    pub fn cancel_search(&mut self) {
        self.search.cancel_all();
    }

    pub(super) fn cancel_scratchpad_search(&mut self) {
        self.search.cancel_slot(SearchSlot::Scratchpad);
    }

    pub(super) fn cancel_search_for_session(&mut self, session_id: SessionIdDto) {
        let slot = if self.topology.scratchpad_session == Some(session_id) {
            SearchSlot::Scratchpad
        } else {
            SearchSlot::Main
        };
        self.search.cancel_slot(slot);
    }

    pub fn take_dirty_search_update(&mut self) -> Option<ServerMessage> {
        self.search.take_dirty(&self.sessions)
    }

    /// Prunes a closed/replaced session from any active or completed search state.
    pub(super) fn prune_search_session(&mut self, session_id: SessionIdDto) -> bool {
        self.search.prune_session(&self.sessions, session_id)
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
        let (messages, focus_target) = self.search.execute(
            &self.topology,
            &mut self.sessions,
            session_id,
            query,
            options,
            scope,
            step,
            now,
        );
        let topology_changed = focus_target.is_some_and(|sid| self.focus_session(sid));
        SearchQueryOutcome {
            messages,
            topology_changed,
        }
    }

    /// Advances at most one cooperative `ReadBudget` page across each active scan slot.
    pub fn advance_search(&mut self) -> Vec<ServerMessage> {
        self.search.advance(&self.sessions)
    }
}
