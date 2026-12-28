use super::{DirtyFlags, FiberArena, FiberId};
use crate::scene::clip::RoundedClip;
use crate::scene::{LensCaptureMarker, SceneItem, VisualTransform};
use crate::text::TextMetrics;
use crate::view::PaintPhase;

// ── Paint cache & scratch ────────────────────────────────────────────────────

/// Cached painted output for a clean fiber subtree under a specific clip chain,
/// visual transform, and lens capture scope.
pub(crate) struct CachedPaint {
    clips: Vec<RoundedClip>,
    transform: VisualTransform,
    lens_scope: Option<u64>,
    items: Vec<SceneItem>,
    glass_owners: Vec<(u64, FiberId)>,
}

/// Reusable scratch buffers shared across paint passes inside a `Runtime`.
#[derive(Default)]
pub(crate) struct PaintScratch {
    items: Vec<SceneItem>,
    clip_stack: Vec<RoundedClip>,
    grouped_glass_ids: hashbrown::HashSet<u64>,
    glass_owners: Vec<(u64, FiberId)>,
}

impl PaintScratch {
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.clip_stack.clear();
        self.grouped_glass_ids.clear();
        self.glass_owners.clear();
    }

    pub(crate) fn glass_owners(&self) -> &[(u64, FiberId)] {
        &self.glass_owners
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
        PaintRequest {
            id,
            portals: &portals,
            base_order,
            metrics,
            use_cache: false,
        },
        next_scene_id,
        &mut scratch,
    )
}

pub(crate) struct PaintRequest<'a> {
    pub id: FiberId,
    pub portals: &'a [FiberId],
    pub base_order: u32,
    pub metrics: &'a TextMetrics,
    pub use_cache: bool,
}

pub(crate) fn paint_fiber_with_scratch(
    arena: &mut FiberArena,
    request: PaintRequest<'_>,
    next_scene_id: &mut u64,
    scratch: &mut PaintScratch,
) -> Vec<SceneItem> {
    let PaintRequest {
        id,
        portals,
        base_order,
        metrics,
        use_cache,
    } = request;
    scratch.items.clear();
    scratch.clip_stack.clear();
    scratch.grouped_glass_ids.clear();
    scratch.glass_owners.clear();
    let mut pass = PaintPass {
        arena,
        order: base_order,
        next_scene_id,
        metrics,
        use_cache,
        clip_stack: &mut scratch.clip_stack,
        current_transform: VisualTransform::IDENTITY,
        current_lens_scope: None,
        grouped_glass_ids: &mut scratch.grouped_glass_ids,
        glass_owners: &mut scratch.glass_owners,
        out: &mut scratch.items,
    };

    if portals.first() != Some(&id) {
        pass.paint_fiber(id);
    }
    for &portal in portals {
        let root_clip = pass
            .arena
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
            pass.clip_stack.push(clip);
            true
        } else {
            false
        };
        pass.paint_fiber(portal);
        if pushed {
            pass.clip_stack.pop();
        }
    }
    scratch.take_items()
}

struct PaintPass<'a> {
    arena: &'a mut FiberArena,
    order: u32,
    next_scene_id: &'a mut u64,
    metrics: &'a TextMetrics,
    use_cache: bool,
    clip_stack: &'a mut Vec<RoundedClip>,
    current_transform: VisualTransform,
    current_lens_scope: Option<u64>,
    grouped_glass_ids: &'a mut hashbrown::HashSet<u64>,
    glass_owners: &'a mut Vec<(u64, FiberId)>,
    out: &'a mut Vec<SceneItem>,
}

impl PaintPass<'_> {
    fn paint_fiber(&mut self, id: FiberId) {
        // Clean-subtree cache hit: reuse emitted items with rebased paint_order.
        if self.use_cache
            && let Some(fiber) = self.arena.get(id)
            && !fiber.flags.contains(DirtyFlags::PAINT_DIRTY)
            && let Some(cached) = fiber.cached_paint.as_ref()
            && cached.clips.as_slice() == self.clip_stack.as_slice()
            && cached.transform == self.current_transform
            && cached.lens_scope == self.current_lens_scope
        {
            let is_glass_group = fiber
                .view
                .as_ref()
                .is_some_and(|v| v.glass_group_config().is_some());
            self.out.reserve(cached.items.len());
            for item in &cached.items {
                if is_glass_group
                    && matches!(
                        item.primitive,
                        crate::scene::primitive::Primitive::Glass { .. }
                    )
                {
                    self.grouped_glass_ids.insert(item.id);
                }
                let mut rebased = item.clone();
                rebased.paint_order = self.order;
                self.order += 1;
                self.out.push(rebased);
            }
            self.glass_owners.extend_from_slice(&cached.glass_owners);
            return;
        }

        let start_len = self.out.len();
        let start_owners_len = self.glass_owners.len();
        let start_order = self.order;
        let (
            before_primitives,
            after_primitives,
            descendant_clip,
            glass_group_cfg,
            local_transform,
            starts_lens_capture,
            child_count,
        ) = {
            let Some(fiber) = self.arena.get(id) else {
                return;
            };
            let count = fiber.children.len();
            match (&fiber.view, fiber.layout_rect) {
                (Some(view), Some(rect)) => (
                    view.paint_primitives_with_slots_for_phase(
                        PaintPhase::BeforeChildren,
                        rect,
                        self.metrics,
                    ),
                    view.paint_primitives_with_slots_for_phase(
                        PaintPhase::AfterChildren,
                        rect,
                        self.metrics,
                    ),
                    view.descendant_clip(rect),
                    view.glass_group_config(),
                    view.visual_transform(rect),
                    view.is_lens_content_capture(),
                    count,
                ),
                _ => (Vec::new(), Vec::new(), None, None, None, false, count),
            }
        };

        let prev_transform = self.current_transform;
        if let Some(t) = local_transform {
            self.current_transform = self.current_transform.compose(t);
        }

        let prev_lens_scope = self.current_lens_scope;
        if starts_lens_capture {
            // Allocate or reuse a stable scope ID on this LensContentCapture fiber.
            let scope_id = {
                let fiber = self
                    .arena
                    .get_mut(id)
                    .expect("fiber was present during paint");
                if let Some((_, existing)) = fiber
                    .scene_item_slots
                    .iter()
                    .find(|(slot, _)| *slot == u32::MAX)
                {
                    *existing
                } else {
                    let allocated = *self.next_scene_id;
                    *self.next_scene_id = self
                        .next_scene_id
                        .checked_add(1)
                        .expect("scene item ID allocator exhausted");
                    fiber.scene_item_slots.push((u32::MAX, allocated));
                    allocated
                }
            };
            self.current_lens_scope = Some(scope_id);
        }

        if !before_primitives.is_empty() {
            let before_start = self.out.len();
            append_scene_items(
                self.out,
                &mut self
                    .arena
                    .get_mut(id)
                    .expect("fiber was present during paint")
                    .scene_item_slots,
                before_primitives,
                self.clip_stack,
                self.current_transform,
                self.current_lens_scope,
                &mut self.order,
                self.next_scene_id,
            );
            for item in &self.out[before_start..] {
                if matches!(
                    item.primitive,
                    crate::scene::primitive::Primitive::Glass { .. }
                ) {
                    self.glass_owners.push((item.id, id));
                }
            }
        }

        let transformed_clip = descendant_clip.and_then(|clip| {
            if self.current_transform.is_identity() {
                Some(clip)
            } else {
                let tr_rect = self.current_transform.transform_rect(clip.rect());
                let tr_radii = self
                    .current_transform
                    .transform_radii(clip.radii().as_array());
                crate::BorderRadius::only(tr_radii[0], tr_radii[1], tr_radii[2], tr_radii[3])
                    .ok()
                    .and_then(|r| RoundedClip::new(tr_rect, r, clip.behavior()).ok())
            }
        });
        let pushed_clip = if let Some(clip) = transformed_clip {
            self.clip_stack.push(clip);
            true
        } else {
            false
        };
        for child_index in 0..child_count {
            let Some(child_id) = self
                .arena
                .get(id)
                .and_then(|fiber| fiber.children.get(child_index).copied())
            else {
                break;
            };
            if self
                .arena
                .get(child_id)
                .and_then(|f| f.view.as_ref())
                .is_some_and(|v| v.is_portal())
            {
                continue;
            }
            self.paint_fiber(child_id);
        }
        if pushed_clip {
            self.clip_stack.pop();
        }

        if !after_primitives.is_empty() {
            append_scene_items(
                self.out,
                &mut self
                    .arena
                    .get_mut(id)
                    .expect("fiber was present during paint")
                    .after_scene_item_slots,
                after_primitives,
                self.clip_stack,
                self.current_transform,
                self.current_lens_scope,
                &mut self.order,
                self.next_scene_id,
            );
        }

        if let Some(group_cfg) = glass_group_cfg {
            // Collect up to MAX_GLASS_SHAPES ungrouped descendant glass primitives
            // matching this group's clip stack into one merged SDF primitive,
            // suppressing redundant individual backdrop draws while leaving overflow
            // shapes (> 8) intact as individual draws.
            let mut collected_shapes = Vec::new();
            let mut remove_indices = Vec::new();
            for (offset, item) in self.out[start_len..].iter().enumerate() {
                if collected_shapes.len() >= crate::glass::MAX_GLASS_SHAPES {
                    break;
                }
                if self.grouped_glass_ids.contains(&item.id)
                    || item.clips.as_slice() != self.clip_stack.as_slice()
                {
                    continue;
                }
                if let crate::scene::primitive::Primitive::Glass {
                    rect,
                    corner_radii,
                    shapes,
                    ..
                } = &item.primitive
                {
                    if shapes.is_empty() {
                        collected_shapes.push(crate::glass::GlassShape::new(*rect, *corner_radii));
                        remove_indices.push(start_len + offset);
                    } else if collected_shapes.len() + shapes.len()
                        <= crate::glass::MAX_GLASS_SHAPES
                    {
                        collected_shapes.extend_from_slice(shapes.as_slice());
                        remove_indices.push(start_len + offset);
                    }
                }
            }
            if !collected_shapes.is_empty()
                && let Some(union_rect) = crate::glass::union_shape_bounds(&collected_shapes)
            {
                for &idx in remove_indices.iter().rev() {
                    self.out.remove(idx);
                }
                let merged_primitive = crate::scene::primitive::Primitive::glass_group(
                    union_rect,
                    collected_shapes,
                    group_cfg.melt,
                    group_cfg.soft,
                    group_cfg.spec,
                );
                let mut merged_items = Vec::with_capacity(1);
                let mut tmp_order = start_order;
                append_scene_items(
                    &mut merged_items,
                    &mut self
                        .arena
                        .get_mut(id)
                        .expect("fiber was present during paint")
                        .scene_item_slots,
                    vec![(0, merged_primitive)],
                    self.clip_stack,
                    self.current_transform,
                    self.current_lens_scope,
                    &mut tmp_order,
                    self.next_scene_id,
                );
                if let Some(merged_item) = merged_items.pop() {
                    self.grouped_glass_ids.insert(merged_item.id);
                    self.glass_owners.push((merged_item.id, id));
                    self.out.insert(start_len, merged_item);
                }
                let mut next_order = start_order;
                for item in &mut self.out[start_len..] {
                    item.paint_order = next_order;
                    next_order += 1;
                }
                self.order = next_order;
            }
        }

        self.current_transform = prev_transform;
        self.current_lens_scope = prev_lens_scope;

        if self.use_cache
            && let Some(fiber) = self.arena.get_mut(id)
        {
            fiber.cached_paint = Some(CachedPaint {
                clips: self.clip_stack.clone(),
                transform: self.current_transform,
                lens_scope: self.current_lens_scope,
                items: self.out[start_len..].to_vec(),
                glass_owners: self.glass_owners[start_owners_len..].to_vec(),
            });
            fiber.flags.remove(DirtyFlags::PAINT_DIRTY);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_scene_items(
    items: &mut Vec<SceneItem>,
    slots: &mut Vec<(u32, u64)>,
    primitives: Vec<(u32, crate::scene::primitive::Primitive)>,
    clips: &[RoundedClip],
    transform: VisualTransform,
    lens_scope: Option<u64>,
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
        // Invariant: ExternalSurface (terminal) primitives must never be visually
        // transformed or captured into a lens uContent scratch target.
        let is_external = matches!(
            primitive,
            crate::scene::primitive::Primitive::External { .. }
        );
        let item_transform = if is_external {
            VisualTransform::IDENTITY
        } else {
            transform
        };
        let lens_capture = if is_external {
            None
        } else {
            lens_scope.and_then(|scope_id| match &primitive {
                crate::scene::primitive::Primitive::Glass { spec, .. }
                    if spec.inner().lens_content.is_some() =>
                {
                    Some(LensCaptureMarker::Lens { scope_id })
                }
                p if p.is_backdrop() => None,
                _ => Some(LensCaptureMarker::Content { scope_id }),
            })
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
            transform: item_transform,
            lens_capture,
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
                VisualTransform::IDENTITY,
                None,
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
