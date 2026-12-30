use super::external_clip::ExternalDrawInvocation;
use crate::decoration::ClipBehavior;
use crate::layout::Rect;
use crate::renderer::Viewport;
use crate::renderer::backdrop::BackdropRenderer;
use crate::scene::SceneDelta;
use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawContext, ExternalDrawId, LensCaptureMarker, Primitive,
    ScissorRect,
};
use hashbrown::HashMap;
use std::sync::Arc;

pub(super) fn scene_item_bounds(
    item: &crate::scene::SceneItem,
    viewport: &Viewport,
) -> ScissorRect {
    let t = item.transform;
    let is_identity = t.is_identity();
    let rect = match &item.primitive {
        Primitive::Quad { rect, .. }
        | Primitive::Border { rect, .. }
        | Primitive::OuterShadow { rect, .. }
        | Primitive::Icon { rect, .. }
        | Primitive::ProgressiveBlur { rect, .. } => {
            if is_identity {
                *rect
            } else {
                t.transform_rect(*rect)
            }
        }
        Primitive::External { rect, .. } => *rect,
        Primitive::Glass {
            rect,
            melt,
            soft,
            spec,
            ..
        } => {
            let eff_rect = if is_identity {
                *rect
            } else {
                t.transform_rect(*rect)
            };
            let scale_s = if is_identity { 1.0 } else { t.min_scale() };
            let side = eff_rect.size().width.min(eff_rect.size().height);
            let recipe = spec.inner().resolve_recipe(side);
            let (out, _) = crate::glass::expanded_outset(
                &recipe,
                *melt * scale_s,
                *soft * scale_s,
                viewport.scale_factor,
            );
            out.expand_rect(eff_rect)
        }
        Primitive::Text { origin, text, .. } => {
            // Conservative upper bound for text run damage checks.
            let est_w = (text.chars().count() as f32 * 24.0).max(24.0);
            let base = Rect::from_min_size(*origin, crate::layout::Size::new(est_w, 48.0));
            if is_identity {
                base
            } else {
                t.transform_rect(base)
            }
        }
    };
    let mut scissor =
        ExternalDrawContext::compute_scissor(rect, viewport.scale_factor, viewport.physical_size);
    for clip in &item.clips {
        if clip.behavior() != ClipBehavior::None {
            scissor = scissor.intersect(&ExternalDrawContext::compute_scissor(
                clip.rect(),
                viewport.scale_factor,
                viewport.physical_size,
            ));
        }
    }
    scissor
}

#[derive(Default)]
pub(super) struct BackdropDamageTracker {
    prev_item_bounds: HashMap<u64, ScissorRect>,
    prev_clear_bits: Option<[u64; 4]>,
    removed_rects: Vec<ScissorRect>,
    dirty_ids: hashbrown::HashSet<u64>,
    damage_below: Vec<(usize, ScissorRect)>,
    backdrop_indices: HashMap<u64, usize>,
    lens_by_scope: HashMap<u64, u64>,
}

impl BackdropDamageTracker {
    pub(super) fn clear_bounds(&mut self) {
        self.prev_item_bounds.clear();
    }

    pub(super) fn lens_item_id(&self, scope_id: u64) -> Option<u64> {
        self.lens_by_scope.get(&scope_id).copied()
    }

    pub(super) fn snapshot_delta(
        &mut self,
        viewport: &Viewport,
        encoded_viewport: Option<&Viewport>,
        clear_color: wgpu::Color,
        pending_delta: Option<&SceneDelta>,
    ) -> bool {
        let clear_bits = [
            clear_color.r.to_bits(),
            clear_color.g.to_bits(),
            clear_color.b.to_bits(),
            clear_color.a.to_bits(),
        ];
        let full_invalidate = encoded_viewport != Some(viewport)
            || self.prev_clear_bits != Some(clear_bits)
            || self.prev_item_bounds.is_empty();
        self.prev_clear_bits = Some(clear_bits);

        self.removed_rects.clear();
        self.dirty_ids.clear();
        if let Some(delta) = pending_delta {
            for id in &delta.removed {
                if let Some(&bounds) = self.prev_item_bounds.get(id) {
                    self.removed_rects.push(bounds);
                }
            }
            for item in &delta.added {
                if !item.primitive.is_backdrop() {
                    self.dirty_ids.insert(item.id);
                }
            }
            for item in &delta.modified {
                if !item.primitive.is_backdrop() {
                    self.dirty_ids.insert(item.id);
                    if let Some(&old_bounds) = self.prev_item_bounds.get(&item.id) {
                        self.removed_rects.push(old_bounds);
                    }
                }
            }
        }
        full_invalidate
    }

    pub(super) fn collect_damage_and_indices(
        &mut self,
        items: &[crate::scene::SceneItem],
        viewport: &Viewport,
        full_invalidate: bool,
        plan: &HashMap<u64, ExternalDrawInvocation>,
        external_damage: &HashMap<ExternalDrawId, Arc<ExternalDamageFn>>,
    ) {
        self.damage_below.clear();
        self.backdrop_indices.clear();
        if !full_invalidate {
            for (idx, item) in items.iter().enumerate() {
                if !item.primitive.is_backdrop() && self.dirty_ids.contains(&item.id) {
                    self.damage_below
                        .push((idx, scene_item_bounds(item, viewport)));
                }
                if let Primitive::External { draw, .. } = &item.primitive
                    && let Some(inv) = plan.get(&item.id)
                {
                    let ext_dmg = match external_damage.get(draw) {
                        Some(cb) => cb(inv.id, &inv.context),
                        None => Some(inv.scissor),
                    };
                    if let Some(r) = ext_dmg
                        && !r.is_empty()
                    {
                        self.damage_below.push((idx, r));
                    }
                }
            }
        }
        for (idx, item) in items.iter().enumerate() {
            if item.primitive.is_backdrop() {
                self.backdrop_indices.insert(item.id, idx);
            }
        }
    }

    pub(super) fn is_crop_damaged(
        &self,
        full_invalidate: bool,
        filter_id: u64,
        crop: ScissorRect,
    ) -> bool {
        if full_invalidate {
            return true;
        }
        let Some(&filter_idx) = self.backdrop_indices.get(&filter_id) else {
            return true;
        };
        if self.removed_rects.iter().any(|r| r.intersects(&crop)) {
            return true;
        }
        self.damage_below
            .iter()
            .any(|&(idx, r)| idx < filter_idx && r.intersects(&crop))
    }

    pub(super) fn update_item_bounds(
        &mut self,
        items: &[crate::scene::SceneItem],
        viewport: &Viewport,
    ) {
        self.prev_item_bounds.clear();
        if items.iter().any(|i| i.primitive.is_backdrop()) {
            for item in items {
                if !item.primitive.is_backdrop() {
                    self.prev_item_bounds
                        .insert(item.id, scene_item_bounds(item, viewport));
                }
            }
        }
    }

    pub(super) fn collect_lens_scopes(
        &mut self,
        items: &[crate::scene::SceneItem],
        backdrop: Option<&BackdropRenderer>,
    ) {
        self.lens_by_scope.clear();
        let Some(backdrop) = backdrop else {
            return;
        };
        for item in items {
            if let Some(LensCaptureMarker::Lens { scope_id }) = item.lens_capture
                && backdrop.has_lens_content(item.id)
            {
                self.lens_by_scope.insert(scope_id, item.id);
            }
        }
    }
}
