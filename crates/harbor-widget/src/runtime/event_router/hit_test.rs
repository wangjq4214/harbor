//! Hit testing, modal blocking, ancestor path checks, and event handler invocation.

use super::EventRouter;
use crate::decoration::ClipBehavior;
use crate::fiber::{FiberArena, FiberId};
use crate::input::event::UiEvent;
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{Point, Rect};
use crate::scene::VisualTransform;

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
        Self::hit_test_ordinary_with_transform(arena, fiber, point, VisualTransform::IDENTITY)
    }

    fn hit_test_ordinary_with_transform(
        arena: &FiberArena,
        fiber: FiberId,
        screen_point: Point,
        current_transform: VisualTransform,
    ) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        let rect = entry.layout_rect?;
        let view = entry.view.as_ref();
        if view.is_some_and(|view| view.ignores_pointer()) {
            return None;
        }
        let next_transform = match view.and_then(|view| view.visual_transform(rect)) {
            Some(local) if !local.is_identity() => current_transform.compose(local),
            _ => current_transform,
        };
        let local_space_point = if next_transform.is_identity() {
            Some(screen_point)
        } else {
            next_transform.inverse_transform_point(screen_point)
        };
        if view
            .and_then(|view| view.descendant_clip(rect))
            .is_some_and(|clip| {
                clip.behavior() != ClipBehavior::None
                    && local_space_point.is_none_or(|pt| !clip.contains(pt))
            })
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
            if let Some(hit) =
                Self::hit_test_ordinary_with_transform(arena, *child, screen_point, next_transform)
            {
                return Some(hit);
            }
        }
        // Invariant: ExternalSurface primitives bypass visual transforms during paint.
        let is_external = view.is_some_and(|view| view.external_draw_id().is_some());
        let hit_point = if is_external {
            screen_point
        } else {
            local_space_point?
        };
        if !rect.contains(hit_point) {
            return None;
        }
        let local_point = Point::new(hit_point.x - rect.min.x, hit_point.y - rect.min.y);
        let local_rect = Rect::from_min_size(Point::ZERO, rect.size());
        view.filter(|view| view.hit_test(local_point, local_rect))
            .map(|_| fiber)
    }

    fn accumulated_visual_transform(arena: &FiberArena, fiber: FiberId) -> VisualTransform {
        let mut transform = VisualTransform::IDENTITY;
        let mut current = Some(fiber);
        while let Some(id) = current {
            let Some(entry) = arena.get(id) else {
                break;
            };
            if let (Some(view), Some(rect)) = (entry.view.as_ref(), entry.layout_rect)
                && let Some(local) = view.visual_transform(rect)
                && !local.is_identity()
            {
                transform = local.compose(transform);
            }
            if entry.view.as_ref().is_some_and(|view| view.is_portal()) {
                break;
            }
            current = entry.parent;
        }
        transform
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
            if !matches!(event, UiEvent::Pointer(_) | UiEvent::PointerBoundary(_))
                || view.external_draw_id().is_some()
            {
                return view.handle_event(event, ctx, rect);
            }
            let transform = Self::accumulated_visual_transform(arena, fiber);
            if transform.is_identity() {
                return view.handle_event(event, ctx, rect);
            }
            match event {
                UiEvent::Pointer(pointer) => {
                    if let Some(inv_pos) = transform.inverse_transform_point(pointer.position) {
                        let mut transformed = pointer.clone();
                        transformed.position = inv_pos;
                        view.handle_event(&UiEvent::Pointer(transformed), ctx, rect)
                    } else {
                        view.handle_event(event, ctx, rect)
                    }
                }
                UiEvent::PointerBoundary(boundary) => {
                    if let Some(pos) = boundary.position
                        && let Some(inv_pos) = transform.inverse_transform_point(pos)
                    {
                        let mut transformed = boundary.clone();
                        transformed.position = Some(inv_pos);
                        view.handle_event(&UiEvent::PointerBoundary(transformed), ctx, rect)
                    } else {
                        view.handle_event(event, ctx, rect)
                    }
                }
                _ => unreachable!("non-pointer events returned early"),
            }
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
