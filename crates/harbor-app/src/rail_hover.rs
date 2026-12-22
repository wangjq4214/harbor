//! Deterministic hover-dwell controller for transient tab rail flyouts and popovers.

use harbor_widget::signal::Signal;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Hover dwell/debounce delay for both opening and closing rail overlays.
pub const RAIL_HOVER_DWELL: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingTransition {
    target_visible: bool,
    deadline: Instant,
}

#[derive(Clone, Copy, Debug, Default)]
struct HoverInner {
    visible: bool,
    trigger_hovered: bool,
    overlay_hovered: bool,
    last_close_immediate: bool,
    pending: Option<PendingTransition>,
}

/// Manages trigger/overlay occupancy, `150ms` open/close dwell deadlines,
/// hold locks (active drag / group context menu), and immediate dismissal.
#[derive(Clone)]
pub struct RailHoverController {
    inner: Arc<Mutex<HoverInner>>,
    visible: Signal<bool>,
}

impl Default for RailHoverController {
    fn default() -> Self {
        Self::new()
    }
}

impl RailHoverController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HoverInner::default())),
            visible: Signal::new(false),
        }
    }

    pub fn visible_signal(&self) -> &Signal<bool> {
        &self.visible
    }

    pub fn is_visible(&self) -> bool {
        *self.visible.read()
    }

    /// Returns `true` when the most recent hide transition came from
    /// [`Self::dismiss_immediately`] rather than the normal hover dwell timer.
    pub fn last_close_immediate(&self) -> bool {
        self.inner
            .lock()
            .map(|inner| inner.last_close_immediate)
            .unwrap_or(false)
    }

    pub fn is_hovered(&self) -> bool {
        self.inner
            .lock()
            .map(|inner| inner.trigger_hovered || inner.overlay_hovered)
            .unwrap_or(false)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.pending.map(|p| p.deadline))
    }

    pub fn set_trigger_hovered(&self, hovered: bool, now: Instant, hold_open: bool) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.trigger_hovered = hovered;
            Self::reconcile_pending(&mut inner, now, hold_open);
        }
    }

    pub fn set_overlay_hovered(&self, hovered: bool, now: Instant, hold_open: bool) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.overlay_hovered = hovered;
            Self::reconcile_pending(&mut inner, now, hold_open);
        }
    }

    /// Advances the hover state machine to `now` using host deadline arbitration.
    /// Returns `(visibility_changed, next_deadline)`.
    pub fn advance(&self, now: Instant, hold_open: bool) -> (bool, Option<Instant>) {
        let (next_visible, deadline) = {
            let Ok(mut inner) = self.inner.lock() else {
                return (false, None);
            };
            if hold_open && inner.visible {
                inner.pending = None;
                return (false, None);
            }
            if let Some(pending) = inner.pending {
                if !pending.target_visible
                    && (inner.trigger_hovered || inner.overlay_hovered || hold_open)
                {
                    inner.pending = None;
                    return (false, None);
                }
                if pending.target_visible && !inner.trigger_hovered && !inner.overlay_hovered {
                    inner.pending = None;
                    return (false, None);
                }
                if now >= pending.deadline {
                    inner.pending = None;
                    if inner.visible != pending.target_visible {
                        inner.visible = pending.target_visible;
                        inner.last_close_immediate = false;
                        if !pending.target_visible {
                            inner.overlay_hovered = false;
                        }
                        (Some(pending.target_visible), None)
                    } else {
                        (None, None)
                    }
                } else {
                    (None, Some(pending.deadline))
                }
            } else if inner.visible
                && !inner.trigger_hovered
                && !inner.overlay_hovered
                && !hold_open
            {
                let deadline = now + RAIL_HOVER_DWELL;
                inner.pending = Some(PendingTransition {
                    target_visible: false,
                    deadline,
                });
                (None, Some(deadline))
            } else {
                (None, None)
            }
        };
        if let Some(visible) = next_visible {
            if *self.visible.read() != visible {
                self.visible.set(visible);
                return (true, deadline);
            }
        }
        (false, deadline)
    }

    /// Immediately dismisses any visible overlay and cancels pending transitions.
    pub fn dismiss_immediately(&self) -> bool {
        let changed = {
            let Ok(mut inner) = self.inner.lock() else {
                return false;
            };
            let was_visible = inner.visible;
            inner.visible = false;
            inner.overlay_hovered = false;
            inner.last_close_immediate = true;
            inner.pending = None;
            was_visible
        };
        if changed || *self.visible.read() {
            self.visible.set(false);
            return true;
        }
        false
    }

    fn reconcile_pending(inner: &mut HoverInner, now: Instant, hold_open: bool) {
        let hovered = inner.trigger_hovered || inner.overlay_hovered;
        if inner.visible {
            if hovered || hold_open {
                inner.pending = None;
            } else if !matches!(
                inner.pending,
                Some(PendingTransition {
                    target_visible: false,
                    ..
                })
            ) {
                inner.pending = Some(PendingTransition {
                    target_visible: false,
                    deadline: now + RAIL_HOVER_DWELL,
                });
            }
        } else if hovered {
            if !matches!(
                inner.pending,
                Some(PendingTransition {
                    target_visible: true,
                    ..
                })
            ) {
                inner.pending = Some(PendingTransition {
                    target_visible: true,
                    deadline: now + RAIL_HOVER_DWELL,
                });
            }
        } else {
            inner.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_hover_under_dwell_never_opens_and_exact_boundary_opens() {
        let hover = RailHoverController::new();
        let t0 = Instant::now();

        hover.set_trigger_hovered(true, t0, false);
        assert_eq!(
            hover.advance(t0, false),
            (false, Some(t0 + RAIL_HOVER_DWELL))
        );
        assert!(!hover.is_visible());

        // Leaving before 150ms cancels open.
        hover.set_trigger_hovered(false, t0 + Duration::from_millis(149), false);
        assert_eq!(hover.advance(t0 + RAIL_HOVER_DWELL, false), (false, None));
        assert!(!hover.is_visible());

        // Re-entering and staying until exact 150ms opens.
        let t1 = t0 + Duration::from_millis(200);
        hover.set_trigger_hovered(true, t1, false);
        assert_eq!(
            hover.advance(t1 + Duration::from_millis(149), false),
            (false, Some(t1 + RAIL_HOVER_DWELL))
        );
        assert!(!hover.is_visible());
        assert_eq!(hover.advance(t1 + RAIL_HOVER_DWELL, false), (true, None));
        assert!(hover.is_visible());
    }

    #[test]
    fn trigger_overlay_handoff_cancels_pending_close_and_exit_closes_at_dwell() {
        let hover = RailHoverController::new();
        let t0 = Instant::now();

        hover.set_trigger_hovered(true, t0, false);
        assert_eq!(hover.advance(t0 + RAIL_HOVER_DWELL, false), (true, None));
        assert!(hover.is_visible());

        // Trigger leaves, starting close countdown.
        let t1 = t0 + Duration::from_millis(200);
        hover.set_trigger_hovered(false, t1, false);
        assert_eq!(
            hover.advance(t1, false),
            (false, Some(t1 + RAIL_HOVER_DWELL))
        );

        // Pointer enters overlay before deadline -> cancels close.
        let t2 = t1 + Duration::from_millis(50);
        hover.set_overlay_hovered(true, t2, false);
        assert_eq!(hover.advance(t1 + RAIL_HOVER_DWELL, false), (false, None));
        assert!(hover.is_visible());

        // Moving back to trigger cancels close too.
        let t3 = t2 + Duration::from_millis(100);
        hover.set_overlay_hovered(false, t3, false);
        hover.set_trigger_hovered(true, t3 + Duration::from_millis(20), false);
        assert_eq!(hover.advance(t3 + RAIL_HOVER_DWELL, false), (false, None));
        assert!(hover.is_visible());

        // Exiting both closes at exact 150ms boundary.
        let t4 = t3 + Duration::from_millis(200);
        hover.set_trigger_hovered(false, t4, false);
        assert_eq!(
            hover.advance(t4 + Duration::from_millis(149), false),
            (false, Some(t4 + RAIL_HOVER_DWELL))
        );
        assert!(hover.is_visible());
        assert_eq!(hover.advance(t4 + RAIL_HOVER_DWELL, false), (true, None));
        assert!(!hover.is_visible());
    }

    #[test]
    fn hold_open_keeps_overlay_visible_until_released_then_closes_after_dwell() {
        let hover = RailHoverController::new();
        let t0 = Instant::now();

        hover.set_trigger_hovered(true, t0, false);
        assert_eq!(hover.advance(t0 + RAIL_HOVER_DWELL, false), (true, None));

        // Leave while hold_open (drag / group menu) is active.
        let t1 = t0 + Duration::from_millis(200);
        hover.set_trigger_hovered(false, t1, true);
        assert_eq!(
            hover.advance(t1 + Duration::from_secs(1), true),
            (false, None)
        );
        assert!(hover.is_visible());

        // Hold released while pointer is outside -> schedules 150ms close.
        let t2 = t1 + Duration::from_secs(2);
        assert_eq!(
            hover.advance(t2, false),
            (false, Some(t2 + RAIL_HOVER_DWELL))
        );
        assert!(hover.is_visible());
        assert_eq!(hover.advance(t2 + RAIL_HOVER_DWELL, false), (true, None));
        assert!(!hover.is_visible());
    }

    #[test]
    fn immediate_dismiss_closes_without_delay_and_cancels_pending() {
        let hover = RailHoverController::new();
        let t0 = Instant::now();

        // Cancel pending open.
        hover.set_trigger_hovered(true, t0, false);
        assert!(!hover.dismiss_immediately());
        assert_eq!(hover.advance(t0 + RAIL_HOVER_DWELL, false), (false, None));
        assert!(!hover.is_visible());

        // Dismiss open overlay immediately.
        hover.set_trigger_hovered(true, t0 + Duration::from_millis(300), false);
        assert_eq!(
            hover.advance(t0 + Duration::from_millis(450), false),
            (true, None)
        );
        assert!(hover.is_visible());
        assert!(hover.dismiss_immediately());
        assert!(hover.last_close_immediate());
        assert!(!hover.is_visible());
        assert!(!hover.dismiss_immediately());
        assert_eq!(
            hover.advance(t0 + Duration::from_secs(1), false),
            (false, None)
        );

        // A subsequent dwell open resets last_close_immediate.
        hover.set_trigger_hovered(true, t0 + Duration::from_secs(2), false);
        assert_eq!(
            hover.advance(t0 + Duration::from_secs(2) + RAIL_HOVER_DWELL, false),
            (true, None)
        );
        assert!(!hover.last_close_immediate());
    }
}
