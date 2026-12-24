use super::{DirtyFlags, FiberArena, FiberId};
use crate::scene::SceneItem;
use crate::scene::clip::RoundedClip;
use crate::text::TextMetrics;
use crate::view::PaintPhase;

// ── Paint cache & scratch ────────────────────────────────────────────────────

/// Cached painted output for a clean fiber subtree under a specific clip chain.
pub(crate) struct CachedPaint {
    clips: Vec<RoundedClip>,
    items: Vec<SceneItem>,
}

/// Reusable scratch buffers shared across paint passes inside a `Runtime`.
#[derive(Default)]
pub(crate) struct PaintScratch {
    items: Vec<SceneItem>,
    clip_stack: Vec<RoundedClip>,
}

impl PaintScratch {
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.clip_stack.clear();
    }

    pub(crate) fn take_items(&mut self) -> Vec<SceneItem> {
        let cap = self.items.len().max(self.items.capacity());
        std::mem::replace(&mut self.items, Vec::with_capacity(cap))
    }

    pub(crate) fn return_items(&mut self, mut items: Vec<SceneItem>) {
        items.clear();
        self.items = items;
    }
}

// ── Paint ────────────────────────────────────────────────────────────────────

/// Walks the fiber tree as before-child primitives, descendants, then
/// after-child primitives. Each local phase owns an independent stable scene
/// identity list so descendant changes cannot perturb after-child identities.
#[cfg(test)]
pub(crate) fn paint_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    base_order: u32,
    next_scene_id: &mut u64,
    metrics: &TextMetrics,
) -> Vec<SceneItem> {
    let portals = super::portal_roots(arena, id);
    let mut scratch = PaintScratch::default();
    paint_fiber_with_scratch(
        arena,
        id,
        &portals,
        base_order,
        next_scene_id,
        metrics,
        false,
        &mut scratch,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_fiber_with_scratch(
    arena: &mut FiberArena,
    id: FiberId,
    portals: &[FiberId],
    base_order: u32,
    next_scene_id: &mut u64,
    metrics: &TextMetrics,
    use_cache: bool,
    scratch: &mut PaintScratch,
) -> Vec<SceneItem> {
    scratch.items.clear();
    scratch.clip_stack.clear();
    let mut order = base_order;

    if portals.first() != Some(&id) {
        paint_fiber_into(
            arena,
            id,
            &mut order,
            next_scene_id,
            metrics,
            use_cache,
            &mut scratch.clip_stack,
            &mut scratch.items,
        );
    }
    for &portal in portals {
        let root_clip = arena
            .get(portal)
            .and_then(|f| f.layout_rect())
            .and_then(|rect| {
                RoundedClip::new(
                    rect,
                    crate::BorderRadius::default(),
                    crate::ClipBehavior::HardEdge,
                )
                .ok()
            });
        let pushed = if let Some(clip) = root_clip {
            scratch.clip_stack.push(clip);
            true
        } else {
            false
        };
        paint_fiber_into(
            arena,
            portal,
            &mut order,
            next_scene_id,
            metrics,
            use_cache,
            &mut scratch.clip_stack,
            &mut scratch.items,
        );
        if pushed {
            scratch.clip_stack.pop();
        }
    }
    scratch.take_items()
}

#[allow(clippy::too_many_arguments)]
fn paint_fiber_into(
    arena: &mut FiberArena,
    id: FiberId,
    order: &mut u32,
    next_scene_id: &mut u64,
    metrics: &TextMetrics,
    use_cache: bool,
    clip_stack: &mut Vec<RoundedClip>,
    out: &mut Vec<SceneItem>,
) {
    // Clean-subtree cache hit: reuse emitted items with rebased paint_order.
    if use_cache
        && let Some(fiber) = arena.get(id)
        && !fiber.flags.contains(DirtyFlags::PAINT_DIRTY)
        && let Some(cached) = fiber.cached_paint.as_ref()
        && cached.clips.as_slice() == clip_stack.as_slice()
    {
        out.reserve(cached.items.len());
        for item in &cached.items {
            let mut rebased = item.clone();
            rebased.paint_order = *order;
            *order += 1;
            out.push(rebased);
        }
        return;
    }

    let start_len = out.len();
    let (before_primitives, after_primitives, descendant_clip, child_count) = {
        let Some(fiber) = arena.get(id) else {
            return;
        };
        let count = fiber.children.len();
        match (&fiber.view, fiber.layout_rect) {
            (Some(view), Some(rect)) => (
                view.paint_primitives_with_slots_for_phase(
                    PaintPhase::BeforeChildren,
                    rect,
                    metrics,
                ),
                view.paint_primitives_with_slots_for_phase(
                    PaintPhase::AfterChildren,
                    rect,
                    metrics,
                ),
                view.descendant_clip(rect),
                count,
            ),
            _ => (Vec::new(), Vec::new(), None, count),
        }
    };

    if !before_primitives.is_empty() {
        append_scene_items(
            out,
            &mut arena
                .get_mut(id)
                .expect("fiber was present during paint")
                .scene_item_slots,
            before_primitives,
            clip_stack,
            order,
            next_scene_id,
        );
    }

    let pushed_clip = if let Some(clip) = descendant_clip {
        clip_stack.push(clip);
        true
    } else {
        false
    };
    for child_index in 0..child_count {
        let Some(child_id) = arena
            .get(id)
            .and_then(|fiber| fiber.children.get(child_index).copied())
        else {
            break;
        };
        if arena
            .get(child_id)
            .and_then(|f| f.view.as_ref())
            .is_some_and(|v| v.is_portal())
        {
            continue;
        }
        paint_fiber_into(
            arena,
            child_id,
            order,
            next_scene_id,
            metrics,
            use_cache,
            clip_stack,
            out,
        );
    }
    if pushed_clip {
        clip_stack.pop();
    }

    if !after_primitives.is_empty() {
        append_scene_items(
            out,
            &mut arena
                .get_mut(id)
                .expect("fiber was present during paint")
                .after_scene_item_slots,
            after_primitives,
            clip_stack,
            order,
            next_scene_id,
        );
    }

    if use_cache && let Some(fiber) = arena.get_mut(id) {
        fiber.cached_paint = Some(CachedPaint {
            clips: clip_stack.clone(),
            items: out[start_len..].to_vec(),
        });
        fiber.flags.remove(DirtyFlags::PAINT_DIRTY);
    }
}

fn append_scene_items(
    items: &mut Vec<SceneItem>,
    slots: &mut Vec<(u32, u64)>,
    primitives: Vec<(u32, crate::scene::primitive::Primitive)>,
    clips: &[RoundedClip],
    order: &mut u32,
    next_scene_id: &mut u64,
) {
    for (slot, primitive) in primitives {
        let id = if let Some((_, id)) = slots
            .iter()
            .find(|(existing_slot, _)| *existing_slot == slot)
        {
            *id
        } else {
            let id = *next_scene_id;
            *next_scene_id = next_scene_id
                .checked_add(1)
                .expect("scene item ID allocator exhausted");
            slots.push((slot, id));
            id
        };
        items.push(SceneItem {
            id,
            primitive,
            clips: if clips.is_empty() {
                Vec::new()
            } else {
                clips.to_vec()
            },
            paint_order: *order,
        });
        *order += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Point, Rect, Size};
    use crate::scene::primitive::{Color, Primitive};

    #[test]
    fn omitted_paint_slots_keep_their_ids_when_restored() {
        let primitive = Primitive::quad(
            Rect::from_min_size(Point::ZERO, Size::new(10.0, 10.0)),
            Color::RED,
            0.0,
        );
        let mut slots = Vec::new();
        let mut next_id = 1;
        for (keys, expected_ids) in [
            (vec![2, 7], vec![1, 2]),
            (vec![7], vec![2]),
            (vec![7, 2], vec![2, 1]),
        ] {
            let mut items = Vec::new();
            let mut order = 10;
            append_scene_items(
                &mut items,
                &mut slots,
                keys.into_iter()
                    .map(|key| (key, primitive.clone()))
                    .collect(),
                &[],
                &mut order,
                &mut next_id,
            );
            assert_eq!(
                items.iter().map(|item| item.id).collect::<Vec<_>>(),
                expected_ids
            );
            assert_eq!(
                items
                    .iter()
                    .map(|item| item.paint_order)
                    .collect::<Vec<_>>(),
                (10..order).collect::<Vec<_>>()
            );
            assert!(items.iter().all(|item| item.clips.is_empty()));
            assert_eq!(next_id, 3);
        }
    }
}
