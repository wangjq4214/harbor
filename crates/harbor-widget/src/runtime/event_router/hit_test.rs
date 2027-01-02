//! Hit testing, modal blocking, ancestor path checks, and event handler invocation.

use super::EventRouter;
use crate::decoration::ClipBehavior;
use crate::fiber::{FiberArena, FiberId};
use crate::input::event::UiEvent;
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{Point, Rect};

impl EventRouter {
    pub(crate) fn tree_has_modal(arena: &FiberArena, fiber: FiberId) -> bool {
        Self::active_modal_scope(arena, fiber).is_some()
    }

    /// Returns the topmost active modal `FocusScope` in paint/hit-test order.
    ///
    /// Portals are inspected from topmost (last declared) back to earliest,
    /// matching `hit_test_walk` and paint order; if no portal contains a modal
    /// scope, falls back to the ordinary tree rooted at `root`.
    pub(crate) fn active_modal_scope(arena: &FiberArena, root: FiberId) -> Option<FiberId> {
        for portal in crate::fiber::portal_roots(arena, root).into_iter().rev() {
            if let Some(modal) = Self::find_topmost_modal_in_subtree(arena, portal, true) {
                return Some(modal);
            }
        }
        Self::find_topmost_modal_in_subtree(arena, root, true)
    }

    fn find_topmost_modal_in_subtree(
        arena: &FiberArena,
        fiber: FiberId,
        is_subtree_root: bool,
    ) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        if !is_subtree_root && entry.view.as_ref().is_some_and(|view| view.is_portal()) {
            return None;
        }
        for child in entry.children.iter().rev() {
            if let Some(modal) = Self::find_topmost_modal_in_subtree(arena, *child, false) {
                return Some(modal);
            }
        }
        entry
            .view
            .as_ref()
            .is_some_and(|view| view.is_modal_scope())
            .then_some(fiber)
    }

    pub(crate) fn hit_test_walk(
        arena: &FiberArena,
        fiber: FiberId,
        point: Point,
    ) -> Option<FiberId> {
        for portal in crate::fiber::portal_roots(arena, fiber).into_iter().rev() {
            if Self::has_ignored_pointer_ancestor(arena, portal) {
                continue;
            }
            if arena
                .get(portal)
                .and_then(|f| f.layout_rect)
                .is_some_and(|rect| rect.contains(point))
                && let Some(hit) = Self::hit_test_ordinary(arena, portal, point)
            {
                return Some(hit);
            }
        }
        Self::hit_test_ordinary(arena, fiber, point)
    }

    fn has_ignored_pointer_ancestor(arena: &FiberArena, fiber: FiberId) -> bool {
        let mut current = arena.get(fiber).and_then(|f| f.parent);
        while let Some(id) = current {
            let Some(entry) = arena.get(id) else {
                break;
            };
            if entry
                .view
                .as_ref()
                .is_some_and(|view| view.ignores_pointer())
            {
                return true;
            }
            current = entry.parent;
        }
        false
    }

    fn hit_test_ordinary(arena: &FiberArena, fiber: FiberId, point: Point) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        let rect = entry.layout_rect?;
        if entry
            .view
            .as_ref()
            .is_some_and(|view| view.ignores_pointer())
        {
            return None;
        }
        if entry
            .view
            .as_ref()
            .and_then(|view| view.descendant_clip(rect))
            .is_some_and(|clip| clip.behavior() != ClipBehavior::None && !clip.contains(point))
        {
            return None;
        }
        for child in entry.children.iter().rev() {
            if arena
                .get(*child)
                .and_then(|f| f.view.as_ref())
                .is_some_and(|v| v.is_portal())
            {
                continue;
            }
            if let Some(hit) = Self::hit_test_ordinary(arena, *child, point) {
                return Some(hit);
            }
        }
        if !rect.contains(point) {
            return None;
        }
        let local_point = Point::new(point.x - rect.min.x, point.y - rect.min.y);
        let local_rect = Rect::from_min_size(Point::ZERO, rect.size());
        entry
            .view
            .as_ref()
            .filter(|view| view.hit_test(local_point, local_rect))
            .map(|_| fiber)
    }

    pub(crate) fn build_ancestor_path(arena: &FiberArena, target: Option<FiberId>) -> Vec<FiberId> {
        let mut path = Vec::new();
        let mut current = target;
        while let Some(fiber) = current {
            path.push(fiber);
            current = arena.get(fiber).and_then(|fiber| fiber.parent);
        }
        path.reverse();
        path
    }

    pub(crate) fn is_descendant_of(
        arena: &FiberArena,
        descendant: Option<FiberId>,
        ancestor: FiberId,
    ) -> bool {
        let mut current = descendant;
        while let Some(fiber) = current {
            if fiber == ancestor {
                return true;
            }
            current = arena.get(fiber).and_then(|fiber| fiber.parent);
        }
        false
    }

    pub(super) fn accepts_pointer_boundaries(arena: &FiberArena, fiber: FiberId) -> bool {
        arena
            .get(fiber)
            .and_then(|fiber| fiber.view.as_ref())
            .is_some_and(|view| view.accepts_pointer_boundaries())
    }

    pub(super) fn invoke_handler(
        arena: &FiberArena,
        fiber: FiberId,
        event: &UiEvent,
        ctx: &mut EventCtx,
    ) -> EventHandled {
        let rect = arena.get(fiber).and_then(|fiber| fiber.layout_rect);
        let view = arena.get(fiber).and_then(|fiber| fiber.view.clone());
        if let (Some(view), Some(rect)) = (view, rect) {
            ctx.set_current_fiber(fiber);
            view.handle_event(event, ctx, rect)
        } else {
            EventHandled::Ignored
        }
    }
}

pub(super) fn valid_non_empty_rect(rect: Rect) -> bool {
    rect.min.x.is_finite()
        && rect.min.y.is_finite()
        && rect.max.x.is_finite()
        && rect.max.y.is_finite()
        && rect.max.x > rect.min.x
        && rect.max.y > rect.min.y
}
