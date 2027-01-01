//! Owns registered external surfaces, schedules, IME providers, and sync eligibility.

use std::sync::Arc;
use std::time::Instant;

use hashbrown::{HashMap, HashSet};

use crate::effects::{ControlFlowEffect, ImeEffect, RuntimeEffects};
use crate::fiber::{FiberArena, FiberId};
use crate::renderer::Viewport;
use crate::runtime::event_router::EventRouter;
use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawContext, ExternalDrawFn, ExternalDrawId, ExternalImeFn,
    ExternalScheduleFn,
};
use crate::view::ExternalRegistrations;

#[derive(Default)]
pub(super) struct ExternalRegistry {
    by_fiber: HashMap<FiberId, ExternalRegistrations>,
    pub(super) draws: HashMap<ExternalDrawId, Arc<ExternalDrawFn<'static>>>,
    pub(super) schedules: HashMap<ExternalDrawId, Arc<ExternalScheduleFn>>,
    ime: HashMap<ExternalDrawId, Arc<ExternalImeFn>>,
    pub(super) damage: HashMap<ExternalDrawId, Arc<ExternalDamageFn>>,
    pub(super) self_clipped: HashSet<ExternalDrawId>,
    ime_active: bool,
    /// Tracks per-draw present eligibility for synchronized output.
    pub(super) eligible: HashMap<ExternalDrawId, bool>,
}

impl ExternalRegistry {
    pub(super) fn replace_fiber(&mut self, id: FiberId, regs: ExternalRegistrations) {
        self.by_fiber.insert(id, regs);
    }

    pub(super) fn remove_fiber(&mut self, id: FiberId) -> bool {
        self.by_fiber.remove(&id).is_some()
    }

    fn insert_registrations(&mut self, regs: &ExternalRegistrations) -> bool {
        let mut has_conflict = false;
        for (id, handler) in &regs.draws {
            has_conflict |= self.draws.insert(*id, Arc::clone(handler)).is_some();
        }
        for (id, schedule) in &regs.schedules {
            has_conflict |= self.schedules.insert(*id, Arc::clone(schedule)).is_some();
        }
        for (id, provider) in &regs.ime {
            has_conflict |= self.ime.insert(*id, Arc::clone(provider)).is_some();
        }
        for (id, provider) in &regs.damage {
            has_conflict |= self.damage.insert(*id, Arc::clone(provider)).is_some();
        }
        for &id in &regs.self_clipped {
            self.self_clipped.insert(id);
        }
        has_conflict
    }

    pub(super) fn rebuild_maps(
        &mut self,
        arena: &FiberArena,
        root_id: Option<FiberId>,
        scratch: &mut Vec<FiberId>,
    ) {
        self.draws.clear();
        self.schedules.clear();
        self.ime.clear();
        self.damage.clear();
        self.self_clipped.clear();
        let mut has_conflict = false;
        let by_fiber = std::mem::take(&mut self.by_fiber);
        for regs in by_fiber.values() {
            has_conflict |= self.insert_registrations(regs);
        }
        if has_conflict && let Some(root_id) = root_id {
            self.draws.clear();
            self.schedules.clear();
            self.ime.clear();
            self.damage.clear();
            self.self_clipped.clear();
            scratch.clear();
            scratch.push(root_id);
            while let Some(fiber_id) = scratch.pop() {
                if let Some(regs) = by_fiber.get(&fiber_id) {
                    let _ = self.insert_registrations(regs);
                }
                if let Some(fiber) = arena.get(fiber_id) {
                    scratch.extend(fiber.children.iter().rev().copied());
                }
            }
        }
        self.by_fiber = by_fiber;
    }

    pub(super) fn collect_schedule(&mut self, now: Instant) -> RuntimeEffects {
        let mut redraw_now = false;
        let mut earliest: Option<Instant> = None;
        let mut has_deferred_externals = false;
        self.eligible.clear();

        for (id, schedule) in &self.schedules {
            let demand = schedule(*id, now);
            self.eligible.insert(*id, demand.ordinary_present_eligible);
            if !demand.ordinary_present_eligible {
                has_deferred_externals = true;
            }
            if demand.ordinary_present_eligible {
                redraw_now |= demand.redraw_now;
            }
            earliest = match (earliest, demand.deadline) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (None, Some(right)) => Some(right),
                (left, None) => left,
            };
        }

        RuntimeEffects {
            has_deferred_externals,
            request_redraw: redraw_now,
            control_flow: earliest.map(ControlFlowEffect::WaitUntil),
            ..RuntimeEffects::default()
        }
    }

    pub(super) fn collect_focused_ime(
        &mut self,
        arena: &FiberArena,
        events: &EventRouter,
        viewport: Option<&Viewport>,
    ) -> RuntimeEffects {
        let ime = (|| {
            let target = events.focused_event_target(arena)?;
            let fiber = arena.get(target)?;
            if let Some(ime) = fiber.view.as_ref()?.focused_ime(fiber.layout_rect()?) {
                return Some(ime);
            }
            let draw_id = fiber.view.as_ref()?.external_draw_id()?;
            let provider = self.ime.get(&draw_id)?;
            let rect = fiber.layout_rect()?;
            let viewport = viewport.cloned()?;
            let context = ExternalDrawContext::new(rect, viewport);
            provider(draw_id, &context)
        })();

        let active = ime
            .as_ref()
            .is_some_and(|effect| effect.allowed == Some(true));
        let ime = if ime.is_none() && self.ime_active {
            Some(ImeEffect::set_allowed(false))
        } else {
            ime
        };
        self.ime_active = active;
        RuntimeEffects {
            ime,
            ..RuntimeEffects::default()
        }
    }
}
