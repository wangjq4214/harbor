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

const SCRATCHPAD_EDGE_MARGIN: f32 = 8.0;
const SCRATCHPAD_MIN_WIDTH: f32 = 320.0;
const SCRATCHPAD_MIN_HEIGHT: f32 = 200.0;
const SCRATCHPAD_DEFAULT_MAX_WIDTH: f32 = 960.0;
const SCRATCHPAD_DEFAULT_MAX_HEIGHT: f32 = 620.0;

/// Presentation state of the floating scratchpad on the client.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScratchpadVisibility {
    #[default]
    Closed,
    Expanded,
    Minimized,
}

/// Edge or corner handle used to resize the floating scratchpad window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScratchpadResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Floating window bounds in logical DIPs relative to the main workspace portal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScratchpadRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ScratchpadRect {
    /// Computes the initial centered / lower-center floating bounds for a viewport.
    pub fn default_for_viewport(viewport_w: f32, viewport_h: f32) -> Self {
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let width =
            (viewport_w * 0.64).clamp(min_w, SCRATCHPAD_DEFAULT_MAX_WIDTH.min(avail_w).max(min_w));
        let height =
            (viewport_h * 0.48).clamp(min_h, SCRATCHPAD_DEFAULT_MAX_HEIGHT.min(avail_h).max(min_h));
        let x =
            ((viewport_w - width) * 0.5).clamp(margin, (viewport_w - width - margin).max(margin));
        let y = (viewport_h * 0.56 - height * 0.5)
            .clamp(margin, (viewport_h - height - margin).max(margin));
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Clamps size and origin so the floating window stays within the main window bounds.
    pub fn clamp_to_viewport(self, viewport_w: f32, viewport_h: f32) -> Self {
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let width = if self.width.is_finite() {
            self.width.clamp(min_w, avail_w)
        } else {
            min_w
        };
        let height = if self.height.is_finite() {
            self.height.clamp(min_h, avail_h)
        } else {
            min_h
        };
        let max_x = (viewport_w - width - margin).max(margin);
        let max_y = (viewport_h - height - margin).max(margin);
        let x = if self.x.is_finite() {
            self.x.clamp(margin, max_x)
        } else {
            margin
        };
        let y = if self.y.is_finite() {
            self.y.clamp(margin, max_y)
        } else {
            margin
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Translates the floating window by `(dx, dy)` while clamping within the viewport.
    pub fn translated(self, dx: f32, dy: f32, viewport_w: f32, viewport_h: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
        .clamp_to_viewport(viewport_w, viewport_h)
    }

    /// Resizes along `edge` by `(dx, dy)` without drifting the opposite edge.
    pub fn resized(
        self,
        edge: ScratchpadResizeEdge,
        dx: f32,
        dy: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Self {
        let clamped = self.clamp_to_viewport(viewport_w, viewport_h);
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let max_x = (viewport_w - margin).max(margin + min_w);
        let max_y = (viewport_h - margin).max(margin + min_h);

        let right = clamped.x + clamped.width;
        let bottom = clamped.y + clamped.height;

        let (x, width) = match edge {
            ScratchpadResizeEdge::West
            | ScratchpadResizeEdge::NorthWest
            | ScratchpadResizeEdge::SouthWest => {
                let left = (clamped.x + dx).clamp(margin, (right - min_w).max(margin));
                (left, (right - left).max(min_w))
            }
            ScratchpadResizeEdge::East
            | ScratchpadResizeEdge::NorthEast
            | ScratchpadResizeEdge::SouthEast => {
                let new_right = (right + dx).clamp(clamped.x + min_w, max_x);
                (clamped.x, (new_right - clamped.x).max(min_w))
            }
            ScratchpadResizeEdge::North | ScratchpadResizeEdge::South => (clamped.x, clamped.width),
        };

        let (y, height) = match edge {
            ScratchpadResizeEdge::North
            | ScratchpadResizeEdge::NorthWest
            | ScratchpadResizeEdge::NorthEast => {
                let top = (clamped.y + dy).clamp(margin, (bottom - min_h).max(margin));
                (top, (bottom - top).max(min_h))
            }
            ScratchpadResizeEdge::South
            | ScratchpadResizeEdge::SouthWest
            | ScratchpadResizeEdge::SouthEast => {
                let new_bottom = (bottom + dy).clamp(clamped.y + min_h, max_y);
                (clamped.y, (new_bottom - clamped.y).max(min_h))
            }
            ScratchpadResizeEdge::East | ScratchpadResizeEdge::West => (clamped.y, clamped.height),
        };

        Self {
            x,
            y,
            width,
            height,
        }
        .clamp_to_viewport(viewport_w, viewport_h)
    }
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
mod tests {
    use super::*;
    use std::time::Duration;

    fn meta(id: u64, unread: bool, needs_attention: bool) -> ScratchpadMetadata {
        ScratchpadMetadata {
            session_id: SessionId(id),
            title: "pwsh".to_owned(),
            unread,
            needs_attention,
        }
    }

    #[test]
    fn default_geometry_is_centered_lower_center_and_clamps_across_viewport_shrinks() {
        let rect = ScratchpadRect::default_for_viewport(1200.0, 800.0);
        assert!(rect.width >= 360.0 && rect.width <= 960.0);
        assert!(rect.height >= 240.0 && rect.height <= 620.0);
        let center_x = rect.x + rect.width * 0.5;
        let center_y = rect.y + rect.height * 0.5;
        assert!((center_x - 600.0).abs() < 1.0);
        assert!(center_y > 400.0, "default should sit lower-center");

        let controller = ScratchpadController::new();
        let t0 = Instant::now();
        controller.request_open_on_attach();
        controller.sync_session(Some(meta(10, false, false)), None, t0);

        controller.drag_by(5000.0, 5000.0, 1200.0, 800.0);
        let dragged = controller.effective_rect(1200.0, 800.0);
        assert!((dragged.x + dragged.width + 8.0 - 1200.0).abs() < 0.01);
        assert!((dragged.y + dragged.height + 8.0 - 800.0).abs() < 0.01);

        // Minimize and shrink viewport -> effective_rect re-clamps inside smaller window.
        assert!(controller.minimize(t0));
        let shrunk = controller.effective_rect(500.0, 320.0);
        assert!(shrunk.x >= 8.0 && shrunk.y >= 8.0);
        assert!(shrunk.x + shrunk.width <= 500.0 - 8.0 + 0.01);
        assert!(shrunk.y + shrunk.height <= 320.0 - 8.0 + 0.01);

        // Resize NorthWest without drifting opposite corner.
        controller.set_rect(
            ScratchpadRect {
                x: 100.0,
                y: 100.0,
                width: 400.0,
                height: 300.0,
            },
            1200.0,
            800.0,
        );
        controller.resize_by(ScratchpadResizeEdge::NorthWest, 200.0, 200.0, 1200.0, 800.0);
        let resized = controller.effective_rect(1200.0, 800.0);
        assert!((resized.x + resized.width - 500.0).abs() < 0.01);
        assert!((resized.y + resized.height - 400.0).abs() < 0.01);
        assert_eq!(resized.width, 320.0);
        assert_eq!(resized.height, 200.0);
    }

    #[test]
    fn lifecycle_sync_and_2500ms_idle_ghost_wake_on_hover_and_activity() {
        let controller = ScratchpadController::new();
        let t0 = Instant::now();

        // Requested open transitions Closed -> Expanded.
        controller.request_open_on_attach();
        let outcome = controller.sync_session(Some(meta(7, false, false)), None, t0);
        assert!(outcome.became_expanded);
        assert!(controller.is_expanded());
        assert!(!controller.is_idle());

        // Minimizing arms the 2500ms idle-ghost countdown.
        assert!(controller.minimize(t0));
        assert!(controller.is_minimized());
        let (changed, dl) = controller.advance_idle(t0 + Duration::from_millis(2499));
        assert!(!changed);
        assert!(dl.is_some());
        assert!(!controller.is_idle());

        let (changed, dl) = controller.advance_idle(t0 + Duration::from_millis(2500));
        assert!(changed);
        assert!(dl.is_none());
        assert!(controller.is_idle());

        // Hover wakes the pill immediately and re-arms on pointer exit.
        let t1 = t0 + Duration::from_millis(3000);
        controller.set_pill_hovered(true, t1);
        assert!(!controller.is_idle());
        controller.set_pill_hovered(false, t1 + Duration::from_millis(100));
        let (changed, _) = controller.advance_idle(t1 + Duration::from_millis(2600));
        assert!(changed);
        assert!(controller.is_idle());

        // Unread/attention activity wakes the pill immediately.
        let t2 = t1 + Duration::from_millis(3000);
        controller.sync_session(Some(meta(7, true, false)), None, t2);
        assert!(!controller.is_idle());
        let (changed, dl) = controller.advance_idle(t2 + Duration::from_millis(5000));
        assert!(!changed);
        assert!(dl.is_none());

        // Clearing unread/attention allows idle countdown again.
        controller.sync_session(Some(meta(7, false, false)), None, t2);
        let (changed, _) = controller.advance_idle(t2 + Duration::from_millis(2500));
        assert!(changed);
        assert!(controller.is_idle());

        // Expanding clears idle and remembers session rect; closing resets to Closed.
        assert!(controller.expand());
        assert!(controller.is_expanded());
        assert!(!controller.is_idle());
        let lost = controller.sync_session(None, None, t2);
        assert!(lost.closed_or_lost);
        assert!(!controller.has_live_session());
        assert!(!controller.is_expanded());
        assert!(!controller.is_minimized());
    }

    #[test]
    fn scratchpad_search_lifecycle_and_auto_clear_on_minimize_and_session_loss() {
        let controller = ScratchpadController::new();
        let t0 = Instant::now();

        // Cannot open search while closed or minimized.
        assert!(controller.open_search().is_none());
        assert!(!controller.is_search_open());

        controller.request_open_on_attach();
        controller.sync_session(Some(meta(42, false, false)), None, t0);
        assert!(controller.is_expanded());

        let focus = controller.open_search().expect("open search when expanded");
        assert_eq!(focus, controller.search_focus());
        assert!(controller.is_search_open());
        let generation = controller
            .state()
            .read()
            .search
            .as_ref()
            .unwrap()
            .generation;
        assert!(controller.is_search_generation_current(generation));

        // Idempotent reopen keeps the same generation.
        assert_eq!(controller.open_search(), Some(focus));
        assert_eq!(
            controller
                .state()
                .read()
                .search
                .as_ref()
                .unwrap()
                .generation,
            generation
        );

        // Input controller accepts query text, toggles options, and publishes status.
        controller
            .state()
            .read()
            .search
            .as_ref()
            .unwrap()
            .input
            .set_text("hello");
        assert_eq!(
            controller.search_query(),
            Some((SessionId(42), "hello".into()))
        );
        assert_eq!(controller.toggle_search_case_sensitive(), Some(false));
        assert_eq!(controller.toggle_search_regex(), Some(true));
        let opts = controller.search_options().expect("search options");
        assert!(!opts.case_sensitive);
        assert!(opts.regex);
        controller.publish_search_status("1 / 3");
        assert_eq!(
            controller.state().read().search.as_ref().unwrap().status,
            "1 / 3"
        );

        // Close clears search state cleanly.
        assert!(controller.close_search());
        assert!(!controller.is_search_open());
        assert!(!controller.is_search_generation_current(generation));
        assert!(controller.search_query().is_none());
        assert!(!controller.close_search());

        // Reopen and minimize -> auto-clears search so re-expand starts clean.
        controller.open_search().expect("reopen search");
        controller
            .state()
            .read()
            .search
            .as_ref()
            .unwrap()
            .input
            .set_text("stale");
        assert!(controller.minimize(t0));
        assert!(!controller.is_search_open());
        assert!(controller.search_query().is_none());
        assert!(controller.expand());
        assert!(!controller.is_search_open());

        // Reopen and lose session -> clears search state cleanly.
        controller.open_search().expect("reopen search before loss");
        controller.sync_session(None, None, t0);
        assert!(!controller.is_search_open());
        assert!(controller.state().read().search.is_none());
    }
}
