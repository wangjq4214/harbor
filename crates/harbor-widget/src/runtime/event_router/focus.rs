//! Focus transition, reveal, notification, and keyboard traversal for [`EventRouter`].

use super::hit_test::valid_non_empty_rect;
use super::{EventInvalidation, EventRouter};
use crate::fiber::{FiberArena, FiberId};
use crate::input::event::{FocusEvent, UiEvent};
use crate::input::event_ctx::EventCtx;
use crate::layout::{Point, Rect};
use crate::view::EnsureVisibleResult;

impl EventRouter {
    pub(crate) fn transition_focus(
        &mut self,
        arena: &FiberArena,
        next: Option<FiberId>,
    ) -> EventInvalidation {
        self.transition_focus_with_visibility(arena, next, false)
    }

    pub(super) fn transition_focus_with_visibility(
        &mut self,
        arena: &FiberArena,
        next: Option<FiberId>,
        next_visible: bool,
    ) -> EventInvalidation {
        self.transition_focus_inner(arena, next, next_visible, 0)
    }

    pub(super) fn transition_focus_inner(
        &mut self,
        arena: &FiberArena,
        next: Option<FiberId>,
        next_visible: bool,
        focus_depth: u8,
    ) -> EventInvalidation {
        let previous = self.input.focused;
        let previous_visible = self.input.focus_visible;
        if previous == next && previous_visible == next_visible {
            return EventInvalidation::NONE;
        }
        self.input.focused = next;
        self.input.focus_visible = next_visible;
        if previous.map(|id| Self::resolve_focused_event_target(arena, id))
            != next.map(|id| Self::resolve_focused_event_target(arena, id))
        {
            self.retire_ime();
            for press in &mut self.consumed_shortcuts {
                press.editor = None;
            }
            self.last_focus_scope = next.and_then(|target| Self::focus_scope_for(arena, target));
            let mut inv =
                self.notify_focus_transition(arena, previous, next, next_visible, focus_depth);
            if self.ensure_focus_visible(arena) {
                inv.merge(EventInvalidation::LAYOUT);
            }
            inv
        } else if let Some(fiber) = next {
            self.notify_focus(
                arena,
                fiber,
                FocusEvent::VisibilityChanged(next_visible),
                focus_depth,
            )
        } else {
            EventInvalidation::NONE
        }
    }

    /// Retries a reveal that was requested before committed target geometry existed.
    pub(crate) fn retry_pending_focus_visibility(&mut self, arena: &FiberArena) -> bool {
        let Some(pending) = self.pending_reveal else {
            return false;
        };
        if self.input.focused != Some(pending) || !arena.contains(pending) {
            self.pending_reveal = None;
            return false;
        }
        self.ensure_focus_visible(arena)
    }

    fn ensure_focus_visible(&mut self, arena: &FiberArena) -> bool {
        let Some(target) = self.input.focused else {
            self.pending_reveal = None;
            return false;
        };
        if !self.layout_available {
            self.pending_reveal = Some(target);
            return false;
        }
        let Some(mut target_rect) = arena.get(target).and_then(|fiber| fiber.layout_rect) else {
            self.pending_reveal = Some(target);
            return false;
        };
        if !valid_non_empty_rect(target_rect) {
            self.pending_reveal = Some(target);
            return false;
        }

        let path = Self::build_ancestor_path(arena, Some(target));
        let mut changed = false;
        let mut unavailable = false;
        for ancestor in path.iter().take(path.len().saturating_sub(1)).rev() {
            let Some(entry) = arena.get(*ancestor) else {
                unavailable = true;
                break;
            };
            let Some(view) = entry.view.as_ref() else {
                continue;
            };
            // Geometry above a Portal belongs to the declaring tree, not to
            // the escaped presentation. Revealing it must not scroll that tree.
            if view.is_portal() {
                break;
            }
            let Some(rect) = entry.layout_rect else {
                unavailable = true;
                continue;
            };
            let result = view
                .as_scrollable()
                .map_or(EnsureVisibleResult::NotApplicable, |scrollable| {
                    scrollable.ensure_visible(rect, &mut target_rect)
                });
            match result {
                EnsureVisibleResult::NotApplicable => {}
                EnsureVisibleResult::Resolved(moved) => {
                    if moved {
                        self.pending_layout_fibers.push(*ancestor);
                    }
                    changed |= moved;
                }
                EnsureVisibleResult::Unavailable => unavailable = true,
            }
        }
        self.pending_reveal = unavailable.then_some(target);
        changed
    }

    fn notify_focus_transition(
        &mut self,
        arena: &FiberArena,
        previous: Option<FiberId>,
        next: Option<FiberId>,
        focus_visible: bool,
        focus_depth: u8,
    ) -> EventInvalidation {
        let mut inv = if previous != next {
            if let Some(prev) = previous {
                self.pending_paint_fibers.push(prev);
            }
            if let Some(next_id) = next {
                self.pending_paint_fibers.push(next_id);
            }
            EventInvalidation::PAINT
        } else {
            EventInvalidation::NONE
        };
        if let Some(fiber) = previous {
            inv.merge(self.notify_focus(arena, fiber, FocusEvent::Lost, focus_depth));
        }
        if let Some(fiber) = next {
            let gained = if focus_visible {
                FocusEvent::GainedVisible
            } else {
                FocusEvent::Gained
            };
            inv.merge(self.notify_focus(arena, fiber, gained, focus_depth));
        }
        inv
    }

    fn notify_focus(
        &mut self,
        arena: &FiberArena,
        fiber: FiberId,
        event: FocusEvent,
        focus_depth: u8,
    ) -> EventInvalidation {
        if !self.window_focused {
            return EventInvalidation::NONE;
        }
        let fiber = Self::resolve_focused_event_target(arena, fiber);
        let mut ctx = EventCtx::new();
        if let Some(entry) = arena.get(fiber)
            && let Some(view) = entry.view.clone()
        {
            ctx.set_current_fiber(fiber);
            view.handle_event(
                &UiEvent::Focus(event),
                &mut ctx,
                entry
                    .layout_rect
                    .unwrap_or_else(|| Rect::from_min_size(Point::ZERO, crate::layout::Size::ZERO)),
            );
        }
        self.finish_event_with_depth(arena, ctx, focus_depth + 1)
    }

    pub(super) fn focus_scope_for(arena: &FiberArena, target: FiberId) -> Option<FiberId> {
        let path = Self::build_ancestor_path(arena, Some(target));
        path.iter()
            .rev()
            .copied()
            .find(|fiber| {
                arena
                    .get(*fiber)
                    .and_then(|fiber| fiber.view.as_ref())
                    .is_some_and(|view| view.is_focus_scope())
            })
            .or_else(|| path.first().copied())
    }

    pub(crate) fn focused_event_target(&self, arena: &FiberArena) -> Option<FiberId> {
        self.input
            .focused
            .map(|target| Self::resolve_focused_event_target(arena, target))
    }

    pub(super) fn resolve_focused_event_target(arena: &FiberArena, mut target: FiberId) -> FiberId {
        loop {
            let Some(fiber) = arena.get(target) else {
                return target;
            };
            if !fiber
                .view
                .as_ref()
                .is_some_and(|view| view.delegates_focused_events())
            {
                return target;
            }
            match fiber.children.as_slice() {
                [child] => target = *child,
                _ => return target,
            }
        }
    }

    pub(super) fn navigate_focus(
        &mut self,
        arena: &FiberArena,
        root: FiberId,
        forward: bool,
    ) -> EventInvalidation {
        let active_modal = Self::active_modal_scope(arena, root);
        let (scope, current) = match active_modal {
            Some(modal) => {
                if Self::is_descendant_of(arena, self.input.focused, modal) {
                    (
                        self.input
                            .focused
                            .and_then(|focused| Self::focus_scope_for(arena, focused))
                            .unwrap_or(modal),
                        self.input.focused,
                    )
                } else {
                    (modal, None)
                }
            }
            None => (
                self.input
                    .focused
                    .and_then(|focused| Self::focus_scope_for(arena, focused))
                    .unwrap_or(root),
                self.input.focused,
            ),
        };
        let next = Self::find_next_focusable(arena, scope, current, forward);
        self.transition_focus_with_visibility(arena, next, true)
    }

    pub(super) fn find_next_focusable(
        arena: &FiberArena,
        scope: FiberId,
        current: Option<FiberId>,
        forward: bool,
    ) -> Option<FiberId> {
        let mut candidates = Vec::new();
        Self::collect_focusable(arena, scope, &mut candidates);
        candidates.sort_by_key(|(_, order, source_order)| (*order, *source_order));
        let candidates: Vec<_> = candidates.into_iter().map(|(id, _, _)| id).collect();
        if candidates.is_empty() {
            return None;
        }
        let index = current.and_then(|current| candidates.iter().position(|id| *id == current));
        let next = match index {
            Some(index) if forward => (index + 1) % candidates.len(),
            Some(index) => (index + candidates.len() - 1) % candidates.len(),
            None if forward => 0,
            None => candidates.len() - 1,
        };
        Some(candidates[next])
    }

    fn collect_focusable(arena: &FiberArena, id: FiberId, out: &mut Vec<(FiberId, i32, usize)>) {
        let Some(fiber) = arena.get(id) else {
            return;
        };
        let view = fiber.view.as_ref();
        if let Some(metadata) = view.and_then(|view| view.focus_metadata()) {
            if metadata.enabled && metadata.participates_in_tab_traversal {
                out.push((id, metadata.order, out.len()));
            }
            // A node-level Focus wrapper owns one logical tab stop and merely
            // delegates delivery to its child. Disabled wrappers suppress that
            // logical stop rather than exposing a focusable descendant.
            if view.is_some_and(|view| view.delegates_focused_events()) {
                return;
            }
        }
        for child in &fiber.children {
            Self::collect_focusable(arena, *child, out);
        }
    }

    pub(crate) fn find_first_focusable(arena: &FiberArena, fiber: FiberId) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        if let Some(view) = entry.view.as_ref()
            && let Some(metadata) = view.focus_metadata()
        {
            if metadata.enabled {
                return Some(fiber);
            }
            if view.delegates_focused_events() {
                return None;
            }
        }
        for child in &entry.children {
            if let Some(found) = Self::find_first_focusable(arena, *child) {
                return Some(found);
            }
        }
        None
    }

    pub(super) fn find_by_focus_handle(
        arena: &FiberArena,
        fiber: FiberId,
        handle: u64,
    ) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        if let Some(view) = entry.view.as_ref()
            && let Some(metadata) = view.focus_metadata()
            && view.delegates_focused_events()
        {
            return (metadata.enabled && metadata.handle == Some(handle)).then_some(fiber);
        }
        if entry
            .view
            .as_ref()
            .and_then(|view| view.focus_metadata())
            .is_some_and(|metadata| metadata.enabled && metadata.handle == Some(handle))
        {
            return Some(fiber);
        }
        for child in &entry.children {
            if let Some(found) = Self::find_by_focus_handle(arena, *child, handle) {
                return Some(found);
            }
        }
        None
    }
}
