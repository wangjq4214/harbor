//! Application controller, geometry, and idle-ghost state for the floating scratchpad terminal.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use harbor_widget::ext::ExternalDrawId;
use harbor_widget::prelude::{FocusHandle, LayoutObserver, Rect};
use harbor_widget::state::{Signal, TextEditingController};

use crate::tab_model::SessionId;
use crate::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY;
use crate::terminal_view::TerminalWidgetBridge;

mod geometry;
pub use geometry::{ScratchpadRect, ScratchpadResizeEdge};

/// Presentation state of the floating scratchpad on the client.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScratchpadVisibility {
    #[default]
    Closed,
    Expanded,
    Minimized,
}

/// Live server-backed scratchpad metadata mirrored for client UI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchpadMetadata {
    pub session_id: SessionId,
    pub title: String,
    pub unread: bool,
    pub needs_attention: bool,
}

/// Reactive UI state for the in-scratchpad floating search bar.
#[derive(Clone)]
pub struct ScratchpadSearchState {
    pub input: TextEditingController,
    pub status: String,
    pub case_sensitive: bool,
    pub regex: bool,
    pub generation: u64,
}

/// Reactive UI snapshot for the floating scratchpad overlay and minimized corner pill.
#[derive(Clone, Default)]
pub struct ScratchpadUiState {
    pub visibility: ScratchpadVisibility,
    pub session: Option<ScratchpadMetadata>,
    pub bridge: Option<TerminalWidgetBridge>,
    pub rect: Option<ScratchpadRect>,
    pub search: Option<ScratchpadSearchState>,
}

/// Result of reconciling server scratchpad metadata into the client controller.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScratchpadSyncOutcome {
    pub became_expanded: bool,
    pub closed_or_lost: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct ScratchpadIdleInner {
    pill_hovered: bool,
    idle: bool,
    idle_deadline: Option<Instant>,
}

/// Application controller for floating scratchpad presentation, geometry, focus, and idle ghosting.
#[derive(Clone)]
pub struct ScratchpadController {
    state: Signal<ScratchpadUiState>,
    idle: Signal<bool>,
    focus: FocusHandle,
    search_focus: FocusHandle,
    next_search_generation: Arc<AtomicU64>,
    idle_inner: Arc<Mutex<ScratchpadIdleInner>>,
    pending_open: Arc<AtomicBool>,
    terminal_alloc: Arc<Mutex<Option<(ExternalDrawId, Rect)>>>,
}

impl Default for ScratchpadController {
    fn default() -> Self {
        Self::new()
    }
}

impl ScratchpadController {
    pub fn new() -> Self {
        Self {
            state: Signal::new(ScratchpadUiState::default()),
            idle: Signal::new(false),
            focus: FocusHandle::new(),
            search_focus: FocusHandle::new(),
            next_search_generation: Arc::new(AtomicU64::new(1)),
            idle_inner: Arc::new(Mutex::new(ScratchpadIdleInner::default())),
            pending_open: Arc::new(AtomicBool::new(false)),
            terminal_alloc: Arc::new(Mutex::new(None)),
        }
    }

    pub fn state(&self) -> &Signal<ScratchpadUiState> {
        &self.state
    }

    pub fn idle_signal(&self) -> &Signal<bool> {
        &self.idle
    }

    pub fn is_idle(&self) -> bool {
        *self.idle.read()
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus
    }

    pub fn search_focus(&self) -> FocusHandle {
        self.search_focus
    }

    pub fn is_search_open(&self) -> bool {
        self.is_expanded() && self.state.read().search.is_some()
    }

    pub fn is_search_generation_current(&self, generation: u64) -> bool {
        self.state
            .read()
            .search
            .as_ref()
            .is_some_and(|search| search.generation == generation)
    }

    pub fn open_search(&self) -> Option<FocusHandle> {
        let mut current = self.state.read().clone();
        if current.visibility != ScratchpadVisibility::Expanded || current.session.is_none() {
            return None;
        }
        if current.search.is_none() {
            let generation = self.next_search_generation.fetch_add(1, Ordering::Relaxed);
            current.search = Some(ScratchpadSearchState {
                input: TextEditingController::with_acceptance("", |text| {
                    text.len() <= harbor_terminal::search::MAX_QUERY_BYTES
                }),
                status: "No Result".into(),
                case_sensitive: true,
                regex: false,
                generation,
            });
            self.state.set(current);
        }
        Some(self.search_focus)
    }

    pub fn close_search(&self) -> bool {
        let mut current = self.state.read().clone();
        let Some(search) = current.search.take() else {
            return false;
        };
        search.input.set_text("");
        self.state.set(current);
        true
    }

    pub fn search_query(&self) -> Option<(SessionId, String)> {
        let state = self.state.read();
        let session = state.session.as_ref()?;
        let search = state.search.as_ref()?;
        Some((session.session_id, search.input.text()))
    }

    pub fn search_options(&self) -> Option<harbor_terminal::search::SearchOptions> {
        let state = self.state.read();
        let search = state.search.as_ref()?;
        Some(harbor_terminal::search::SearchOptions {
            case_sensitive: search.case_sensitive,
            regex: search.regex,
        })
    }

    fn update_search<R>(&self, f: impl FnOnce(&mut ScratchpadSearchState) -> R) -> Option<R> {
        let mut current = self.state.read().clone();
        let search = current.search.as_mut()?;
        let out = f(search);
        self.state.set(current);
        Some(out)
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

    pub fn publish_search_status(&self, status: &str) {
        let mut current = self.state.read().clone();
        let Some(search) = current.search.as_mut() else {
            return;
        };
        if search.status == status {
            return;
        }
        search.status = status.into();
        self.state.set(current);
    }

    pub fn is_expanded(&self) -> bool {
        let s = self.state.read();
        s.visibility == ScratchpadVisibility::Expanded && s.session.is_some()
    }

    pub fn is_minimized(&self) -> bool {
        let s = self.state.read();
        s.visibility == ScratchpadVisibility::Minimized && s.session.is_some()
    }

    pub fn has_live_session(&self) -> bool {
        self.state.read().session.is_some()
    }

    pub fn session_id(&self) -> Option<SessionId> {
        self.state.read().session.as_ref().map(|s| s.session_id)
    }

    pub fn bridge(&self) -> Option<TerminalWidgetBridge> {
        self.state.read().bridge.clone()
    }

    pub fn title(&self) -> String {
        self.state
            .read()
            .session
            .as_ref()
            .map_or_else(|| "Scratchpad".to_owned(), |s| s.title.clone())
    }

    /// Marks that the next live scratchpad attachment should open expanded and focused.
    pub fn request_open_on_attach(&self) {
        self.pending_open.store(true, Ordering::Release);
    }

    /// Expands a live minimized scratchpad without spawning a new server session.
    pub fn expand(&self) -> bool {
        let mut current = self.state.read().clone();
        if current.session.is_none() || current.visibility == ScratchpadVisibility::Expanded {
            return false;
        }
        current.visibility = ScratchpadVisibility::Expanded;
        self.state.set(current);
        self.reset_idle(true);
        true
    }

    /// Collapses an expanded scratchpad to the bottom-right corner pill while keeping the PTY alive.
    pub fn minimize(&self, now: Instant) -> bool {
        let mut current = self.state.read().clone();
        if current.session.is_none() || current.visibility != ScratchpadVisibility::Expanded {
            return false;
        }
        let has_activity = current
            .session
            .as_ref()
            .is_some_and(|s| s.unread || s.needs_attention);
        if let Some(search) = current.search.take() {
            search.input.set_text("");
        }
        current.visibility = ScratchpadVisibility::Minimized;
        self.state.set(current);
        self.clear_terminal_allocation();
        if let Ok(mut inner) = self.idle_inner.lock() {
            inner.pill_hovered = false;
            inner.idle = false;
            inner.idle_deadline = (!has_activity).then_some(now + HIDDEN_BUTTON_IDLE_DELAY);
        }
        if *self.idle.read() {
            self.idle.set(false);
        }
        true
    }

    pub fn set_pill_hovered(&self, hovered: bool, now: Instant) {
        let wake = if let Ok(mut inner) = self.idle_inner.lock() {
            inner.pill_hovered = hovered;
            if hovered {
                let was_idle = inner.idle;
                inner.idle = false;
                inner.idle_deadline = None;
                was_idle
            } else {
                if !inner.idle && inner.idle_deadline.is_none() {
                    inner.idle_deadline = Some(now + HIDDEN_BUTTON_IDLE_DELAY);
                }
                false
            }
        } else {
            false
        };
        if wake && *self.idle.read() {
            self.idle.set(false);
        }
    }

    /// Wakes the minimized pill from idle ghost transparency on unread or attention activity.
    pub fn wake_from_activity(&self, now: Instant) -> bool {
        let was_idle = if let Ok(mut inner) = self.idle_inner.lock() {
            let prev = inner.idle;
            inner.idle = false;
            inner.idle_deadline = if self.is_minimized() && !inner.pill_hovered {
                Some(now + HIDDEN_BUTTON_IDLE_DELAY)
            } else {
                None
            };
            prev
        } else {
            false
        };
        if was_idle && *self.idle.read() {
            self.idle.set(false);
            true
        } else {
            false
        }
    }

    /// Advances the `2500ms` idle-ghost timer when minimized and quiet.
    pub fn advance_idle(&self, now: Instant) -> (bool, Option<Instant>) {
        let snap = self.state.read().clone();
        let active_minimized = snap.visibility == ScratchpadVisibility::Minimized
            && snap
                .session
                .as_ref()
                .is_some_and(|s| !s.unread && !s.needs_attention);

        let (next_idle, next_deadline) = {
            let Ok(mut inner) = self.idle_inner.lock() else {
                return (false, None);
            };
            if !active_minimized || inner.pill_hovered {
                inner.idle = false;
                inner.idle_deadline = None;
            } else if !inner.idle {
                if let Some(deadline) = inner.idle_deadline {
                    if now >= deadline {
                        inner.idle = true;
                        inner.idle_deadline = None;
                    }
                } else {
                    inner.idle_deadline = Some(now + HIDDEN_BUTTON_IDLE_DELAY);
                }
            }
            (inner.idle, inner.idle_deadline)
        };

        let mut changed = false;
        if *self.idle.read() != next_idle {
            self.idle.set(next_idle);
            changed = true;
        }
        (changed, next_deadline)
    }

    /// Reconciles server topology scratchpad metadata and `TerminalWidgetBridge`.
    pub fn sync_session(
        &self,
        meta: Option<ScratchpadMetadata>,
        bridge: Option<TerminalWidgetBridge>,
        now: Instant,
    ) -> ScratchpadSyncOutcome {
        let current = self.state.read().clone();
        let Some(next_meta) = meta else {
            self.pending_open.store(false, Ordering::Release);
            let was_live =
                current.session.is_some() || current.visibility != ScratchpadVisibility::Closed;
            if let Some(search) = current.search.as_ref() {
                search.input.set_text("");
            }
            if was_live
                || current.bridge.is_some()
                || current.rect.is_some()
                || current.search.is_some()
            {
                self.state.set(ScratchpadUiState::default());
            }
            self.clear_terminal_allocation();
            self.reset_idle(true);
            return ScratchpadSyncOutcome {
                became_expanded: false,
                closed_or_lost: was_live,
            };
        };

        let open_requested = self.pending_open.swap(false, Ordering::AcqRel);
        let next_visibility = match current.visibility {
            ScratchpadVisibility::Closed => {
                if open_requested {
                    ScratchpadVisibility::Expanded
                } else {
                    ScratchpadVisibility::Minimized
                }
            }
            ScratchpadVisibility::Expanded => ScratchpadVisibility::Expanded,
            ScratchpadVisibility::Minimized => {
                if open_requested {
                    ScratchpadVisibility::Expanded
                } else {
                    ScratchpadVisibility::Minimized
                }
            }
        };
        let became_expanded = current.visibility != ScratchpadVisibility::Expanded
            && next_visibility == ScratchpadVisibility::Expanded;

        let next_search = if next_visibility == ScratchpadVisibility::Expanded {
            current.search.clone()
        } else {
            if let Some(search) = current.search.as_ref() {
                search.input.set_text("");
            }
            None
        };
        let search_cleared = current.search.is_some() && next_search.is_none();

        let changed = current.visibility != next_visibility
            || current.session.as_ref() != Some(&next_meta)
            || current.bridge.as_ref().map(TerminalWidgetBridge::draw_id)
                != bridge.as_ref().map(TerminalWidgetBridge::draw_id)
            || search_cleared;

        if changed {
            self.state.set(ScratchpadUiState {
                visibility: next_visibility,
                session: Some(next_meta.clone()),
                bridge,
                rect: current.rect,
                search: next_search,
            });
        }

        if next_visibility != ScratchpadVisibility::Minimized {
            self.reset_idle(true);
        } else if next_meta.unread || next_meta.needs_attention {
            let _ = self.wake_from_activity(now);
        } else if let Ok(mut inner) = self.idle_inner.lock()
            && !inner.idle
            && !inner.pill_hovered
            && inner.idle_deadline.is_none()
        {
            inner.idle_deadline = Some(now + HIDDEN_BUTTON_IDLE_DELAY);
        }

        ScratchpadSyncOutcome {
            became_expanded,
            closed_or_lost: false,
        }
    }

    pub fn effective_rect(&self, viewport_w: f32, viewport_h: f32) -> ScratchpadRect {
        let rect = self
            .state
            .read()
            .rect
            .unwrap_or_else(|| ScratchpadRect::default_for_viewport(viewport_w, viewport_h));
        rect.clamp_to_viewport(viewport_w, viewport_h)
    }

    pub fn set_rect(&self, rect: ScratchpadRect, viewport_w: f32, viewport_h: f32) {
        let clamped = rect.clamp_to_viewport(viewport_w, viewport_h);
        let mut current = self.state.read().clone();
        if current.rect == Some(clamped) {
            return;
        }
        current.rect = Some(clamped);
        self.state.set(current);
    }

    pub fn drag_by(&self, dx: f32, dy: f32, viewport_w: f32, viewport_h: f32) {
        let base = self.effective_rect(viewport_w, viewport_h);
        let next = base.translated(dx, dy, viewport_w, viewport_h);
        self.set_rect(next, viewport_w, viewport_h);
    }

    pub fn resize_by(
        &self,
        edge: ScratchpadResizeEdge,
        dx: f32,
        dy: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let base = self.effective_rect(viewport_w, viewport_h);
        let next = base.resized(edge, dx, dy, viewport_w, viewport_h);
        self.set_rect(next, viewport_w, viewport_h);
    }

    pub fn terminal_observer(&self, draw_id: ExternalDrawId) -> LayoutObserver {
        let alloc = Arc::clone(&self.terminal_alloc);
        LayoutObserver::new(move |rect| {
            if let Ok(mut guard) = alloc.lock() {
                *guard = Some((draw_id, rect));
            }
        })
    }

    pub fn terminal_allocation(&self) -> Option<(ExternalDrawId, Rect)> {
        self.terminal_alloc.lock().ok().and_then(|g| *g)
    }

    pub fn clear_terminal_allocation(&self) {
        if let Ok(mut guard) = self.terminal_alloc.lock() {
            *guard = None;
        }
    }

    fn reset_idle(&self, clear_hover: bool) {
        if let Ok(mut inner) = self.idle_inner.lock() {
            if clear_hover {
                inner.pill_hovered = false;
            }
            inner.idle = false;
            inner.idle_deadline = None;
        }
        if *self.idle.read() {
            self.idle.set(false);
        }
    }
}

#[cfg(test)]
mod tests;
