//! `Auto Tone` hysteresis registry, transition ticking, and descendant tone propagation.

use std::time::Instant;

use hashbrown::{HashMap, HashSet};

use super::{RuntimeId, mark_dirty_for};
use crate::GlassTone;
use crate::effects::{ControlFlowEffect, RuntimeEffects};
use crate::fiber::{FiberArena, FiberId};
use crate::glass::{AutoToneState, is_auto_tone_eligible};
use crate::scene::SceneGraph;
use crate::scene::primitive::Primitive;

struct AutoToneEntry {
    fiber_id: FiberId,
    state: AutoToneState,
}

/// Tracks eligible `Auto Tone` glass surfaces across frames so `Runtime` can feed
/// asynchronous GPU luminance readings into hysteresis state machines, tick `0.3 s`
/// `darkness` transitions, and propagate resolved `GlassTone` to descendants.
#[derive(Default)]
pub(super) struct AutoToneRegistry {
    entries: HashMap<u64, AutoToneEntry>,
    darkness_map: HashMap<u64, f32>,
    was_polling: bool,
    traverse_scratch: Vec<FiberId>,
}

impl AutoToneRegistry {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.darkness_map.clear();
        self.was_polling = false;
        self.traverse_scratch.clear();
    }

    pub(super) fn darkness_map(&self) -> &HashMap<u64, f32> {
        &self.darkness_map
    }

    pub(super) fn state(&self, surface_id: u64) -> Option<(GlassTone, f32)> {
        self.entries
            .get(&surface_id)
            .map(|entry| (entry.state.tone(), entry.state.darkness()))
    }

    pub(super) fn metered_surface_ids(&self) -> Vec<u64> {
        self.entries.keys().copied().collect()
    }

    pub(super) fn any_transitioning(&self) -> bool {
        self.entries.values().any(|e| e.state.is_transitioning())
    }

    pub(super) fn tick(&mut self, arena: &FiberArena, now: Instant) -> (bool, bool) {
        let mut changed = false;
        let mut any_active = false;
        for (&surface_id, entry) in &mut self.entries {
            let reduced_motion = arena
                .get(entry.fiber_id)
                .is_some_and(|fiber| fiber.theme.reduced_motion);
            if entry.state.tick(now, reduced_motion) {
                changed = true;
                self.darkness_map.insert(surface_id, entry.state.darkness());
            }
            if entry.state.is_transitioning() {
                any_active = true;
            }
        }
        (changed, any_active)
    }

    pub(super) fn update_poll_state(&mut self, active: bool) -> bool {
        let settled_edge = self.was_polling && !active;
        self.was_polling = active;
        settled_edge
    }

    pub(super) fn apply_readings(
        &mut self,
        runtime_id: RuntimeId,
        arena: &mut FiberArena,
        readings: &[(u64, f32)],
    ) -> RuntimeEffects {
        let mut effects = RuntimeEffects::default();
        if readings.is_empty() {
            return effects;
        }
        let mut flipped_fibers: Vec<(FiberId, GlassTone)> = Vec::new();
        for &(surface_id, luma) in readings {
            let Some(entry) = self.entries.get_mut(&surface_id) else {
                continue;
            };
            let reduced_motion = arena
                .get(entry.fiber_id)
                .is_some_and(|fiber| fiber.theme.reduced_motion);
            let flipped = entry.state.apply_luma(luma, reduced_motion);
            self.darkness_map.insert(surface_id, entry.state.darkness());
            if flipped {
                flipped_fibers.push((entry.fiber_id, entry.state.tone()));
                effects.request_redraw = true;
            }
        }
        for (fiber_id, new_tone) in flipped_fibers {
            self.propagate_glass_tone(runtime_id, arena, fiber_id, new_tone);
        }
        if self.any_transitioning() {
            effects.request_redraw = true;
            effects.control_flow = Some(ControlFlowEffect::Poll);
        }
        effects
    }

    pub(super) fn sync_from_scene(
        &mut self,
        runtime_id: RuntimeId,
        arena: &mut FiberArena,
        glass_owners: &[(u64, FiberId)],
        scene_graph: &SceneGraph,
    ) {
        if glass_owners.is_empty() && self.entries.is_empty() {
            return;
        }
        let mut owner_by_item: HashMap<u64, FiberId> = HashMap::with_capacity(glass_owners.len());
        for &(item_id, fiber_id) in glass_owners {
            owner_by_item.insert(item_id, fiber_id);
        }
        let mut live_ids: HashSet<u64> = HashSet::with_capacity(glass_owners.len());
        let mut flipped_fibers: Vec<(FiberId, GlassTone)> = Vec::new();
        for item in scene_graph.items() {
            let Primitive::Glass { rect, spec, .. } = &item.primitive else {
                continue;
            };
            let inner_spec = spec.inner();
            let shortest_side = rect.size().width.min(rect.size().height);
            if !is_auto_tone_eligible(inner_spec.appearance, shortest_side, inner_spec.tint) {
                continue;
            }
            let Some(&fiber_id) = owner_by_item.get(&item.id) else {
                continue;
            };
            live_ids.insert(item.id);
            let (reduced_motion, fiber_tone) = arena
                .get(fiber_id)
                .map(|f| (f.theme.reduced_motion, f.resolved_auto_tone))
                .unwrap_or((false, None));
            let entry = self.entries.entry(item.id).or_insert_with(|| {
                let mut state = AutoToneState::new(inner_spec.dark);
                if let Some(existing_tone) = fiber_tone {
                    state.force_tone(existing_tone, true);
                }
                AutoToneEntry { fiber_id, state }
            });
            entry.fiber_id = fiber_id;
            if entry.state.set_base_dark(inner_spec.dark, reduced_motion) {
                flipped_fibers.push((fiber_id, entry.state.tone()));
            }
            self.darkness_map.insert(item.id, entry.state.darkness());
        }
        self.entries.retain(|id, _| live_ids.contains(id));
        self.darkness_map.retain(|id, _| live_ids.contains(id));
        for (fiber_id, new_tone) in flipped_fibers {
            self.propagate_glass_tone(runtime_id, arena, fiber_id, new_tone);
        }
    }

    fn propagate_glass_tone(
        &mut self,
        runtime_id: RuntimeId,
        arena: &mut FiberArena,
        root_glass_fiber: FiberId,
        new_tone: GlassTone,
    ) {
        if let Some(fiber) = arena.get_mut(root_glass_fiber) {
            fiber.resolved_auto_tone = Some(new_tone);
            fiber.glass_tone = Some(new_tone);
        } else {
            return;
        }
        self.traverse_scratch.clear();
        if let Some(fiber) = arena.get(root_glass_fiber) {
            self.traverse_scratch.extend_from_slice(&fiber.children);
        }
        while let Some(child_id) = self.traverse_scratch.pop() {
            let Some(child) = arena.get_mut(child_id) else {
                continue;
            };
            // Stop at nested glass surfaces that establish their own GlassTone.
            if child
                .view
                .as_ref()
                .is_some_and(|v| v.glass_appearance().is_some())
            {
                continue;
            }
            if child.glass_tone != Some(new_tone) {
                child.glass_tone = Some(new_tone);
                if child.component.is_some() {
                    mark_dirty_for(runtime_id, child_id);
                }
            }
            self.traverse_scratch.extend_from_slice(&child.children);
        }
    }
}
