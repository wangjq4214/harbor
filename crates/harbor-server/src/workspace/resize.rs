//! Server workspace pane geometry updates and bounded multi-tab resize scheduling.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use harbor_ipc::protocol::{PaneGeometryDto, PaneResizeDto, ServerMessage, SessionIdDto};
use harbor_terminal::TerminalSize;
use harbor_terminal::host::ResizeOutcome;
use harbor_terminal::render::{RenderTarget, TextMetrics};

use super::ServerWorkspace;

const READY_RESIZE_WAKE_INTERVAL: Duration = Duration::from_millis(1);

impl ServerWorkspace {
    pub fn set_pane_geometries(&mut self, geometries: Vec<PaneGeometryDto>) {
        for geom in geometries {
            if let Some(session) = self.sessions.get_mut(&geom.session_id) {
                let (target, metrics): (RenderTarget, TextMetrics) = geom.into();
                session.terminal.set_input_geometry(target, &metrics);
            }
        }
    }

    pub fn resize_panes(&mut self, resizes: Vec<PaneResizeDto>) {
        let now = Instant::now();
        for resize in resizes {
            if let Some(session) = self.sessions.get_mut(&resize.session_id) {
                let target = TerminalSize {
                    rows: resize.rows,
                    cols: resize.cols,
                }
                .normalized();
                session.pending_resize_retry = None;
                session.resize_retry_attempts = 0;
                if let Err(err) = session.terminal.request_resize(target) {
                    tracing::warn!(
                        session_id = resize.session_id.0,
                        rows = target.rows,
                        cols = target.cols,
                        error = %format_args!("{err:#}"),
                        "failed to request terminal resize"
                    );
                    session.schedule_resize_retry(target, now);
                }
            }
        }
    }

    pub fn has_ready_resize(&self) -> bool {
        self.sessions
            .values()
            .any(|session| session.terminal.resize_status().needs_advance())
    }

    pub fn earliest_deadline(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = self.persistence.deadline();
        if self.has_ready_resize() {
            let wake = Instant::now() + READY_RESIZE_WAKE_INTERVAL;
            earliest = Some(earliest.map_or(wake, |cur| cur.min(wake)));
        }
        for session in self.sessions.values() {
            if let Some(d) = session.terminal.resize_deadline() {
                earliest = Some(earliest.map_or(d, |cur| cur.min(d)));
            }
            if let Some((_, retry_at)) = session.pending_resize_retry {
                earliest = Some(earliest.map_or(retry_at, |cur| cur.min(retry_at)));
            }
        }
        earliest
    }

    fn prioritized_resize_candidates(&self) -> (Vec<(SessionIdDto, Option<usize>)>, usize) {
        let mut candidates = Vec::with_capacity(self.sessions.len());
        let mut seen = HashSet::with_capacity(self.sessions.len());
        let mut push = |sid: SessionIdDto, bg_idx: Option<usize>| {
            if self.sessions.contains_key(&sid) && seen.insert(sid) {
                candidates.push((sid, bg_idx));
            }
        };

        // Tier 1: scratchpad (when resized/expanded) and active focused pane.
        if let Some(scratchpad) = self.topology.scratchpad_session {
            push(scratchpad, None);
        }
        if let Some(focused) = self.topology.active_session_id() {
            push(focused, None);
        }

        // Tier 2: other visible panes in the active tab.
        if let Some(active_tab_id) = self.topology.active_tab
            && let Some(active_tab) = self.topology.tabs.iter().find(|t| t.id == active_tab_id)
        {
            for pane in &active_tab.panes {
                push(pane.session_id, None);
            }
        }

        // Tier 3: background tabs selected in fair round-robin order.
        let bg_tabs: Vec<_> = self
            .topology
            .tabs
            .iter()
            .filter(|t| Some(t.id) != self.topology.active_tab)
            .collect();
        let bg_tab_count = bg_tabs.len();
        if bg_tab_count > 0 {
            let start = self.background_resize_cursor % bg_tab_count;
            for offset in 0..bg_tab_count {
                let bg_idx = (start + offset) % bg_tab_count;
                let tab = bg_tabs[bg_idx];
                if let Some(focused) = tab.focused_session_id() {
                    push(focused, Some(bg_idx));
                }
                for pane in &tab.panes {
                    push(pane.session_id, Some(bg_idx));
                }
            }
        }

        // Any remaining sessions not represented in topology, in deterministic order.
        drop(push);
        let mut extras: Vec<SessionIdDto> = self
            .sessions
            .keys()
            .copied()
            .filter(|sid| !seen.contains(sid))
            .collect();
        extras.sort_by_key(|sid| sid.0);
        for sid in extras {
            if seen.insert(sid) {
                candidates.push((sid, None));
            }
        }

        (candidates, bg_tab_count)
    }

    pub fn poll_pending_resizes(
        &mut self,
        client_attached: bool,
        now: Instant,
    ) -> Vec<ServerMessage> {
        const BARRIER_WAIT_DRAIN_ROUNDS: usize = 4;

        if !self.sessions.values().any(|session| {
            session.terminal.resize_pending()
                || session.terminal.resize_status().needs_advance()
                || session.terminal.resize_deadline().is_some()
                || session
                    .pending_resize_retry
                    .is_some_and(|(_, retry_at)| now >= retry_at)
        }) {
            return Vec::new();
        }
        let (candidates, bg_tab_count) = self.prioritized_resize_candidates();
        let mut updated_sessions = HashSet::new();
        let mut force_full_sync_sessions = HashSet::new();

        for &(sid, _) in &candidates {
            if let Some(session) = self.sessions.get_mut(&sid)
                && let Some((target, retry_at)) = session.pending_resize_retry
                && now >= retry_at
            {
                session.pending_resize_retry = None;
                if session.terminal.is_session_closed() || session.terminal.shell_process_exited() {
                    session.resize_retry_attempts = 0;
                    continue;
                }
                if target == session.committed_size() {
                    session.resize_retry_attempts = 0;
                    continue;
                }
                if let Err(err) = session.terminal.request_resize(target) {
                    tracing::warn!(
                        session_id = sid.0,
                        rows = target.rows,
                        cols = target.cols,
                        attempt = session.resize_retry_attempts,
                        error = %format_args!("{err:#}"),
                        "failed to retry terminal resize request"
                    );
                    session.size = session.committed_size();
                    session.schedule_resize_retry(target, now);
                    force_full_sync_sessions.insert(sid);
                }
            }
        }

        for &(sid, _) in &candidates {
            if let Some(session) = self.sessions.get_mut(&sid)
                && (session.terminal.resize_pending()
                    || session.terminal.resize_deadline().is_some())
            {
                let before = session.committed_size();
                let max_rounds = if matches!(
                    session.terminal.resize_status(),
                    harbor_terminal::host::ResizeStatus::WaitingForReader { .. }
                ) {
                    BARRIER_WAIT_DRAIN_ROUNDS
                } else {
                    1
                };
                let mut parsed = false;
                for _ in 0..max_rounds {
                    if session.terminal.drain_pty() {
                        parsed = true;
                    } else {
                        break;
                    }
                    if !matches!(
                        session.terminal.resize_status(),
                        harbor_terminal::host::ResizeStatus::WaitingForReader { .. }
                    ) {
                        break;
                    }
                }
                let after = session.committed_size();
                let resized = after != before;
                if resized {
                    session.size = after;
                }
                if parsed || resized {
                    updated_sessions.insert(sid);
                }
            }
        }

        for &(sid, bg_idx) in &candidates {
            let needs_advance = self
                .sessions
                .get(&sid)
                .is_some_and(|session| session.terminal.resize_status().needs_advance());
            if !needs_advance {
                continue;
            }
            if let Some(bg_idx) = bg_idx
                && bg_tab_count > 0
            {
                self.background_resize_cursor = (bg_idx + 1) % bg_tab_count;
            }
            if let Some(session) = self.sessions.get_mut(&sid) {
                let failed_target = match session.terminal.resize_status() {
                    harbor_terminal::host::ResizeStatus::ReadyToCommit { target }
                    | harbor_terminal::host::ResizeStatus::Failed { target } => Some(target),
                    _ => None,
                };
                match session.terminal.advance_resize() {
                    Ok(ResizeOutcome::Committed(_)) => {
                        session.size = session.committed_size();
                        session.pending_resize_retry = None;
                        session.resize_retry_attempts = 0;
                        updated_sessions.insert(sid);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            session_id = sid.0,
                            error = %format_args!("{err:#}"),
                            "failed to advance terminal resize"
                        );
                        session.size = session.committed_size();
                        force_full_sync_sessions.insert(sid);
                        if let Some(target) = failed_target {
                            session.schedule_resize_retry(target, now);
                        }
                    }
                }
            }
            // Bound to at most one ready resize admission per server loop turn.
            break;
        }

        if !client_attached {
            return Vec::new();
        }
        let mut updates = Vec::new();
        for &(sid, _) in &candidates {
            let force_full = force_full_sync_sessions.contains(&sid);
            if (force_full || updated_sessions.contains(&sid))
                && let Some(session) = self.sessions.get_mut(&sid)
            {
                updates.push(session.capture_terminal_update(now, force_full));
            }
        }
        updates
    }
}
