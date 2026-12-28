#[cfg(test)]
mod animation_tests;
mod event_router;
mod frame_encoder;
#[cfg(test)]
mod portal_tests;
#[cfg(test)]
mod text_input_blink_tests;

use crate::animation::AnimationRegistry;
use crate::construction::IntoChildView;
use crate::effects::{
    ClipboardEffect, ControlFlowEffect, CursorEffect, ExternalInvalidation, ImeEffect,
    RuntimeEffects,
};
use crate::fiber::{
    DirtyFlags, Fiber, FiberArena, FiberId, LayoutOutcome, LayoutRequest, LayoutScratch,
    PaintRequest, PaintScratch, ReconcileChanges, layout_fiber_with_scratch,
    paint_fiber_with_scratch, propagate_dirty, rebuild_deferred_fiber, rebuild_root_fiber,
    unmount_fiber,
};
use crate::input::event::{PointerPhase, UiEvent};
#[cfg(test)]
use crate::input::event_ctx::EventCtx;
use crate::input::state::InputState;
use crate::layout::{BoxConstraints, Point, Rect, Size};
use crate::renderer::Viewport;
use crate::runtime::event_router::EventRouter;
use crate::runtime::frame_encoder::{EncodeScene, FrameEncoder};
use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawFn, ExternalDrawGpu, ExternalDrawId, ExternalImeFn,
    ExternalScheduleFn,
};
use crate::scene::{SceneDelta, SceneGraph};
use crate::signal::{RuntimeId, RuntimeScope, mark_dirty_for, remove_runtime, take_dirty};
use crate::text::TextMetrics;
#[cfg(test)]
use crate::text::TextRunCache;
use crate::text::text_metrics_equal;
#[cfg(test)]
use crate::view::BuildCx;
use crate::view::{ExternalRegistrations, View};
use hashbrown::HashMap;
use std::sync::Arc;
use std::time::Instant;

// ── Runtime ─────────────────────────────────────────────────────────────────

struct PendingLayoutNotification {
    fiber: FiberId,
    rect: Rect,
    callback: Arc<dyn Fn(Rect) + 'static>,
}

struct AutoToneEntry {
    fiber_id: FiberId,
    state: crate::glass::AutoToneState,
}

/// Tracks eligible `Auto Tone` glass surfaces across frames so `Runtime` can feed
/// asynchronous GPU luminance readings into hysteresis state machines, tick `0.3 s`
/// `darkness` transitions, and propagate resolved `GlassTone` to descendants.
#[derive(Default)]
struct AutoToneRegistry {
    entries: HashMap<u64, AutoToneEntry>,
    darkness_map: HashMap<u64, f32>,
    was_polling: bool,
}

impl AutoToneRegistry {
    fn clear(&mut self) {
        self.entries.clear();
        self.darkness_map.clear();
        self.was_polling = false;
    }

    fn any_transitioning(&self) -> bool {
        self.entries.values().any(|e| e.state.is_transitioning())
    }

    fn tick(&mut self, arena: &FiberArena, now: Instant) -> (bool, bool) {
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

    fn update_poll_state(&mut self, active: bool) -> bool {
        let settled_edge = self.was_polling && !active;
        self.was_polling = active;
        settled_edge
    }
}

/// Owns registered external surfaces, schedules, IME providers, and sync eligibility.
#[derive(Default)]
struct ExternalRegistry {
    by_fiber: HashMap<FiberId, ExternalRegistrations>,
    draws: HashMap<ExternalDrawId, Arc<ExternalDrawFn<'static>>>,
    schedules: HashMap<ExternalDrawId, Arc<ExternalScheduleFn>>,
    ime: HashMap<ExternalDrawId, Arc<ExternalImeFn>>,
    damage: HashMap<ExternalDrawId, Arc<ExternalDamageFn>>,
    ime_active: bool,
    /// Tracks per-draw present eligibility for synchronized output.
    eligible: HashMap<ExternalDrawId, bool>,
}

impl ExternalRegistry {
    fn replace_fiber(&mut self, id: FiberId, regs: ExternalRegistrations) {
        self.by_fiber.insert(id, regs);
    }

    fn remove_fiber(&mut self, id: FiberId) -> bool {
        self.by_fiber.remove(&id).is_some()
    }

    fn rebuild_maps(
        &mut self,
        arena: &FiberArena,
        root_id: Option<FiberId>,
        scratch: &mut Vec<FiberId>,
    ) {
        self.draws.clear();
        self.schedules.clear();
        self.ime.clear();
        self.damage.clear();
        let mut has_conflict = false;
        for regs in self.by_fiber.values() {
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
        }
        if has_conflict && let Some(root_id) = root_id {
            self.draws.clear();
            self.schedules.clear();
            self.ime.clear();
            self.damage.clear();
            scratch.clear();
            scratch.push(root_id);
            while let Some(fiber_id) = scratch.pop() {
                if let Some(regs) = self.by_fiber.get(&fiber_id) {
                    for (id, handler) in &regs.draws {
                        self.draws.insert(*id, Arc::clone(handler));
                    }
                    for (id, schedule) in &regs.schedules {
                        self.schedules.insert(*id, Arc::clone(schedule));
                    }
                    for (id, provider) in &regs.ime {
                        self.ime.insert(*id, Arc::clone(provider));
                    }
                    for (id, provider) in &regs.damage {
                        self.damage.insert(*id, Arc::clone(provider));
                    }
                }
                if let Some(fiber) = arena.get(fiber_id) {
                    scratch.extend(fiber.children.iter().rev().copied());
                }
            }
        }
    }

    fn collect_schedule(&mut self, now: Instant) -> RuntimeEffects {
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

    fn collect_focused_ime(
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
            let context = crate::scene::primitive::ExternalDrawContext::new(rect, viewport);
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

/// Documented fallback metrics used by [`Runtime::new`].
pub const DEFAULT_TEXT_METRICS: TextMetrics = TextMetrics {
    cell_width: 10.0,
    line_height: 20.0,
    ascent: 16.0,
    underline_position: 0.0,
    underline_thickness: 1.5,
    strikethrough_position: 0.0,
    strikethrough_thickness: 1.5,
};

/// Top-level widget tree scheduler.
///
/// Owns the fiber tree, text metrics, and text run cache lifecycle while
/// orchestrating reconcile → layout → paint cycles. Input routing and GPU
/// encoding are delegated to internal `EventRouter` and `FrameEncoder` helpers.
pub struct Runtime {
    runtime_id: RuntimeId,
    arena: FiberArena,
    root_id: Option<FiberId>,
    root_view: Option<View>,
    text_metrics: TextMetrics,
    scene_graph: SceneGraph,
    next_scene_item_id: u64,
    pending_delta: Option<SceneDelta>,
    current_viewport: Option<Viewport>,
    externals: ExternalRegistry,
    animations: AnimationRegistry,
    auto_tones: AutoToneRegistry,
    events: EventRouter,
    encoder: FrameEncoder,
    pending_effects: RuntimeEffects,
    pending_layout_notifications: Vec<PendingLayoutNotification>,
    reconcile_changes: ReconcileChanges,
    layout_scratch: LayoutScratch,
    paint_scratch: PaintScratch,
    metrics_stamp: u64,
    geometry_stamp: u64,
    traverse_scratch: Vec<FiberId>,
    child_rects_scratch: Vec<Rect>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// Creates a Runtime with the documented fallback text metrics.
    pub fn new() -> Self {
        Self::with_text_metrics(DEFAULT_TEXT_METRICS)
    }

    /// Creates a Runtime that owns the supplied text metrics.
    pub fn with_text_metrics(text_metrics: TextMetrics) -> Self {
        Runtime {
            runtime_id: RuntimeId::new(),
            arena: FiberArena::new(),
            root_id: None,
            root_view: None,
            text_metrics,
            scene_graph: SceneGraph::new(),
            next_scene_item_id: 1,
            pending_delta: None,
            current_viewport: None,
            externals: ExternalRegistry::default(),
            animations: AnimationRegistry::default(),
            auto_tones: AutoToneRegistry::default(),
            events: EventRouter::new(),
            encoder: FrameEncoder::new(),
            pending_effects: RuntimeEffects::default(),
            pending_layout_notifications: Vec::new(),
            reconcile_changes: ReconcileChanges::default(),
            layout_scratch: LayoutScratch::default(),
            paint_scratch: PaintScratch::default(),
            metrics_stamp: 1,
            geometry_stamp: 0,
            traverse_scratch: Vec::new(),
            child_rects_scratch: Vec::new(),
        }
    }

    /// Returns the text metrics owned by this Runtime.
    pub fn text_metrics(&self) -> &TextMetrics {
        &self.text_metrics
    }

    /// Replaces this Runtime's text metrics and marks the root layout dirty.
    pub fn set_text_metrics(&mut self, text_metrics: TextMetrics) {
        if text_metrics_equal(&self.text_metrics, &text_metrics) {
            return;
        }
        self.text_metrics = text_metrics;
        self.metrics_stamp = self.metrics_stamp.wrapping_add(1);
        self.invalidate_layout();
    }

    /// Atomically replaces the shared UI `FontBook`, updates `TextMetrics`,
    /// invalidates cached text runs, and marks layout/redraw dirty even when
    /// primary metrics are unchanged (for example, when only `fallback` changed).
    pub fn reload_ui_fonts(&mut self, fonts: harbor_text::FontBook) {
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        self.encoder.replace_text_fonts(fonts);
        self.text_metrics = metrics;
        self.metrics_stamp = self.metrics_stamp.wrapping_add(1);
        self.invalidate_layout();
        self.pending_effects.merge(RuntimeEffects::request_redraw());
    }

    /// Drops the mounted tree and resets all state derived from it.
    pub(crate) fn clear_root(&mut self) {
        let _scope = RuntimeScope::enter(self.runtime_id);

        // Detach every old-generation owner before invoking unmount hooks. If a
        // hook panics, unwinding drops this detached closure environment while the
        // Runtime itself already contains only generation-neutral state.
        let old_root = self.root_id.take();
        let old_root_view = self.root_view.take();
        let mut old_arena = std::mem::take(&mut self.arena);
        let old_externals = std::mem::take(&mut self.externals);
        self.animations.clear();
        self.auto_tones.clear();
        let old_layout_notifications = std::mem::take(&mut self.pending_layout_notifications);
        self.layout_scratch.clear();
        self.paint_scratch.clear();
        self.geometry_stamp = 0;
        let mut next_events = EventRouter::new();
        next_events.retire_ime_from(&self.events);
        let old_events = std::mem::replace(&mut self.events, next_events);
        remove_runtime(self.runtime_id);
        self.encoder.release_text_owner(self.runtime_id);
        self.encoder.mark_text_scene_dirty();

        let removal = self.scene_graph.diff(Vec::new());
        if let Some(pending_delta) = &mut self.pending_delta {
            pending_delta.coalesce(removal);
        } else {
            self.pending_delta = Some(removal);
        }

        self.pending_effects = RuntimeEffects {
            request_redraw: true,
            cursor: Some(CursorEffect::reset()),
            ime: Some(ImeEffect::set_allowed(false)),
            ..RuntimeEffects::default()
        };

        let unmount_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(root_id) = old_root {
                unmount_fiber(&mut old_arena, root_id);
            }
        }))
        .is_err();
        // Remove any fibers left behind by a panicking unmount hook, then retain
        // the emptied arena so its slot generations continue rejecting stale IDs.
        old_arena.clear();
        self.arena = old_arena;

        let drop_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            drop((
                old_root_view,
                old_externals,
                old_layout_notifications,
                old_events,
            ));
        }))
        .is_err();
        if unmount_panicked || drop_panicked {
            tracing::error!("widget root teardown callback panicked after state was detached");
        }
    }

    /// Sets the root view description and performs the initial build + layout.
    ///
    /// Accepts any value converting through `IntoChildView`: a `Component` or an
    /// already-built `View` (as `view!` produces). If a previous root existed,
    /// it is torn down before the replacement is built. The description is not
    /// built here; the placeholder root Fiber, owned by the Runtime, materializes
    /// it during `rebuild_root`.
    pub fn set_root(&mut self, root: impl IntoChildView + 'static) {
        if self.root_id.is_some() || self.root_view.is_some() {
            let pending_focus_handle = self.events.pending_focus_handle();
            self.clear_root();
            self.events
                .restore_pending_focus_handle(pending_focus_handle);
        }
        let _scope = RuntimeScope::enter(self.runtime_id);

        // Create a temporary root fiber
        let root_fiber = Fiber::new(
            None,
            std::any::TypeId::of::<()>(), // placeholder, updated below
            None,
        );
        let root_id = self.arena.insert(root_fiber);
        self.root_id = Some(root_id);

        self.root_view = Some(root.into_child_view());

        // Full rebuild from root
        self.rebuild_root(root_id);

        // The first update presents this tree: arm the redraw edge without
        // rebuilding the identical tree a second time.
        self.pending_effects.merge(RuntimeEffects::request_redraw());
    }

    /// Processes dirty fibers and runs layout.
    ///
    /// Returns the platform-neutral effects produced by this update.
    /// Always folds registered external schedule demands, including clean idle
    /// turns, so hosts can wait until the next deadline without polling.
    pub fn update(&mut self, now: Instant) -> RuntimeEffects {
        let mut effects = std::mem::take(&mut self.pending_effects);
        let _ = self.animations.advance(self.runtime_id, now);
        let (darkness_changed, _) = self.auto_tones.tick(&self.arena, now);
        if darkness_changed {
            effects.request_redraw = true;
        }
        effects.merge(self.flush_pending_work());
        if let Some(cursor) = self.events.take_cursor() {
            effects.cursor = Some(cursor);
        }
        effects.merge(self.externals.collect_schedule(now));
        let animation = self.collect_focused_animation(now);
        let control_flow = match (effects.control_flow, animation.control_flow) {
            (Some(left), Some(right)) => Some(left.arbitrate(right)),
            (left, right) => left.or(right),
        };
        effects.merge(animation);
        effects.control_flow = control_flow;
        let anim_active = self.animations.anchor_and_check_active(now);
        let anim_settled_edge = self.animations.update_control_flow_state(anim_active);
        let auto_tone_polling =
            self.auto_tones.any_transitioning() || self.encoder.has_pending_luminance_readbacks();
        let auto_tone_settled_edge = self.auto_tones.update_poll_state(auto_tone_polling);
        if anim_active || auto_tone_polling {
            effects.control_flow = Some(ControlFlowEffect::Poll);
        } else if anim_settled_edge || auto_tone_settled_edge {
            effects.control_flow.get_or_insert(ControlFlowEffect::Wait);
        }
        effects.merge(self.externals.collect_focused_ime(
            &self.arena,
            &self.events,
            self.current_viewport.as_ref(),
        ));
        effects
    }

    /// Initiates non-blocking `map_async` on any lowest-mip luminance staging copies
    /// recorded during the last [`Self::encode_frame`] call. Call immediately after
    /// submitting the frame command buffer to the GPU queue.
    pub fn on_frame_submitted(&mut self) {
        self.encoder.begin_luminance_readbacks();
    }

    /// Returns `true` when at least one asynchronous GPU luminance readback is still in flight.
    pub fn has_pending_luminance_readbacks(&self) -> bool {
        self.encoder.has_pending_luminance_readbacks()
    }

    /// Polls completed asynchronous lowest-mip luminance readbacks without blocking
    /// (`wgpu::PollType::Poll`), updates `Auto Tone` hysteresis state machines, marks
    /// descendant components dirty on tone flips, and returns any resulting effects.
    pub fn poll_luminance_readings(&mut self, device: &wgpu::Device) -> RuntimeEffects {
        let readings = self.encoder.poll_luminance_readings(device);
        self.apply_luminance_readings(&readings)
    }

    /// Feeds a single measured backdrop luminance (`0.0..=1.0`) for `surface_id` into
    /// the `Auto Tone` hysteresis state machine, returning resulting effects.
    pub fn apply_luminance_reading(&mut self, surface_id: u64, luma: f32) -> RuntimeEffects {
        self.apply_luminance_readings(&[(surface_id, luma)])
    }

    /// Returns the currently resolved [`crate::GlassTone`] and `darkness` (`0.0..=1.0`)
    /// for a metered `Auto Tone` glass surface, if tracked.
    pub fn auto_tone_state(&self, surface_id: u64) -> Option<(crate::GlassTone, f32)> {
        self.auto_tones
            .entries
            .get(&surface_id)
            .map(|entry| (entry.state.tone(), entry.state.darkness()))
    }

    /// Returns all currently tracked eligible `Auto Tone` glass surface IDs.
    pub fn metered_glass_surface_ids(&self) -> Vec<u64> {
        self.auto_tones.entries.keys().copied().collect()
    }

    fn apply_luminance_readings(&mut self, readings: &[(u64, f32)]) -> RuntimeEffects {
        let mut effects = RuntimeEffects::default();
        if readings.is_empty() {
            return effects;
        }
        let mut flipped_fibers: Vec<(FiberId, crate::GlassTone)> = Vec::new();
        for &(surface_id, luma) in readings {
            let Some(entry) = self.auto_tones.entries.get_mut(&surface_id) else {
                continue;
            };
            let reduced_motion = self
                .arena
                .get(entry.fiber_id)
                .is_some_and(|fiber| fiber.theme.reduced_motion);
            let flipped = entry.state.apply_luma(luma, reduced_motion);
            self.auto_tones
                .darkness_map
                .insert(surface_id, entry.state.darkness());
            if flipped {
                flipped_fibers.push((entry.fiber_id, entry.state.tone()));
                effects.request_redraw = true;
            }
        }
        for (fiber_id, new_tone) in flipped_fibers {
            self.propagate_glass_tone(fiber_id, new_tone);
        }
        if self.auto_tones.any_transitioning() {
            effects.request_redraw = true;
            effects.control_flow = Some(ControlFlowEffect::Poll);
        }
        effects
    }

    fn propagate_glass_tone(&mut self, root_glass_fiber: FiberId, new_tone: crate::GlassTone) {
        if let Some(fiber) = self.arena.get_mut(root_glass_fiber) {
            fiber.resolved_auto_tone = Some(new_tone);
            fiber.glass_tone = Some(new_tone);
        } else {
            return;
        }
        self.traverse_scratch.clear();
        if let Some(fiber) = self.arena.get(root_glass_fiber) {
            self.traverse_scratch.extend_from_slice(&fiber.children);
        }
        while let Some(child_id) = self.traverse_scratch.pop() {
            let Some(child) = self.arena.get_mut(child_id) else {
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
                    mark_dirty_for(self.runtime_id, child_id);
                }
            }
            self.traverse_scratch.extend_from_slice(&child.children);
        }
    }

    fn sync_auto_tones(&mut self) {
        let mut owner_by_item: HashMap<u64, FiberId> = HashMap::new();
        for &(item_id, fiber_id) in self.paint_scratch.glass_owners() {
            owner_by_item.insert(item_id, fiber_id);
        }
        let mut live_ids: hashbrown::HashSet<u64> = hashbrown::HashSet::new();
        let mut flipped_fibers: Vec<(FiberId, crate::GlassTone)> = Vec::new();
        for item in self.scene_graph.items() {
            let crate::scene::primitive::Primitive::Glass { rect, spec, .. } = &item.primitive
            else {
                continue;
            };
            let inner_spec = spec.inner();
            let shortest_side = rect.size().width.min(rect.size().height);
            if !crate::glass::is_auto_tone_eligible(
                inner_spec.appearance,
                shortest_side,
                inner_spec.tint,
            ) {
                continue;
            }
            let Some(&fiber_id) = owner_by_item.get(&item.id) else {
                continue;
            };
            live_ids.insert(item.id);
            let (reduced_motion, fiber_tone) = self
                .arena
                .get(fiber_id)
                .map(|f| (f.theme.reduced_motion, f.resolved_auto_tone))
                .unwrap_or((false, None));
            let entry = self.auto_tones.entries.entry(item.id).or_insert_with(|| {
                let mut state = crate::glass::AutoToneState::new(inner_spec.dark);
                if let Some(existing_tone) = fiber_tone {
                    state.force_tone(existing_tone, true);
                }
                AutoToneEntry { fiber_id, state }
            });
            entry.fiber_id = fiber_id;
            if entry.state.set_base_dark(inner_spec.dark, reduced_motion) {
                flipped_fibers.push((fiber_id, entry.state.tone()));
            }
            self.auto_tones
                .darkness_map
                .insert(item.id, entry.state.darkness());
        }
        self.auto_tones
            .entries
            .retain(|id, _| live_ids.contains(id));
        self.auto_tones
            .darkness_map
            .retain(|id, _| live_ids.contains(id));
        for (fiber_id, new_tone) in flipped_fibers {
            self.propagate_glass_tone(fiber_id, new_tone);
        }
    }
    #[cfg(test)]
    pub(crate) fn external_schedule_ids(&self) -> Vec<ExternalDrawId> {
        self.externals.schedules.keys().copied().collect()
    }

    /// Layout invalidation is separate from the signal/external build queue:
    /// resizing or replacing metrics must not evaluate Components or registrations.
    fn invalidate_layout(&mut self) {
        if let Some(root_id) = self.root_id
            && let Some(fiber) = self.arena.get_mut(root_id)
        {
            fiber
                .flags
                .insert(DirtyFlags::LAYOUT_DIRTY | DirtyFlags::PAINT_DIRTY);
        }
    }

    /// Marks every portal subtree paint-dirty so sibling-driven portal state
    /// (such as Tooltip's shared Hover cell) never serves stale cached paint.
    fn invalidate_portal_paint(&mut self) {
        self.traverse_scratch.clear();
        self.traverse_scratch
            .extend_from_slice(self.layout_scratch.portals());
        while let Some(id) = self.traverse_scratch.pop() {
            if let Some(fiber) = self.arena.get_mut(id) {
                fiber.flags.insert(DirtyFlags::PAINT_DIRTY);
                self.traverse_scratch.extend_from_slice(&fiber.children);
            }
        }
        for i in 0..self.layout_scratch.portals().len() {
            let portal = self.layout_scratch.portals()[i];
            propagate_dirty(&mut self.arena, portal, DirtyFlags::PAINT_DIRTY);
        }
    }

    /// Paint-only invalidation skips both Component rebuild and layout.
    fn invalidate_paint(&mut self) {
        if let Some(root_id) = self.root_id
            && let Some(fiber) = self.arena.get_mut(root_id)
        {
            fiber.flags.insert(DirtyFlags::PAINT_DIRTY);
        }
        self.invalidate_portal_paint();
    }

    fn apply_reconcile_changes(&mut self) {
        let mut externals_dirty = false;
        for id in self.reconcile_changes.unmounted.drain(..) {
            self.animations.remove_fiber(id);
            externals_dirty |= self.externals.remove_fiber(id);
        }
        for id in self.reconcile_changes.cleared_externals.drain(..) {
            externals_dirty |= self.externals.remove_fiber(id);
        }
        for id in self.reconcile_changes.cleared_animations.drain(..) {
            self.animations.remove_fiber(id);
        }
        for (id, mut regs) in self.reconcile_changes.replaced.drain(..) {
            self.animations
                .replace_fiber(id, std::mem::take(&mut regs.animations));
            if regs.has_externals() {
                self.externals.replace_fiber(id, regs);
                externals_dirty = true;
            } else {
                externals_dirty |= self.externals.remove_fiber(id);
            }
        }
        if externals_dirty {
            self.externals
                .rebuild_maps(&self.arena, self.root_id, &mut self.traverse_scratch);
        }
    }

    fn collect_rebuild_targets(
        &self,
        dirty: hashbrown::HashSet<FiberId>,
        root_id: FiberId,
    ) -> Vec<FiberId> {
        let mut deferred_set = hashbrown::HashSet::new();
        for id in dirty {
            if !self.arena.contains(id) {
                continue;
            }
            let mut cursor = Some(id);
            let target = loop {
                let Some(cid) = cursor else {
                    break Some(root_id);
                };
                let Some(fiber) = self.arena.get(cid) else {
                    break None;
                };
                if cid == root_id || fiber.component.is_some() {
                    break Some(cid);
                }
                cursor = fiber.parent;
            };
            if let Some(target) = target {
                deferred_set.insert(target);
            }
        }
        if deferred_set.is_empty() {
            return Vec::new();
        }
        if deferred_set.contains(&root_id) {
            return vec![root_id];
        }
        deferred_set
            .iter()
            .copied()
            .filter(|&id| {
                let mut cursor = self.arena.get(id).and_then(|fiber| fiber.parent);
                while let Some(ancestor) = cursor {
                    if deferred_set.contains(&ancestor) {
                        return false;
                    }
                    cursor = self.arena.get(ancestor).and_then(|fiber| fiber.parent);
                }
                true
            })
            .collect()
    }

    /// Maximum cascading rebuild passes within a single `update` or `set_root`
    /// turn so build-time sibling `Signal::set` calls settle before layout and
    /// paint without risking an infinite loop from cyclic `build()` mutations.
    const MAX_REBUILD_PASSES: usize = 8;

    /// Commits geometry before either painting or routing subsequent input.
    /// Schedule providers are deliberately only polled by `update`, not here.
    fn flush_pending_work(&mut self) -> RuntimeEffects {
        let mut did_tree_work = false;
        if let Some(root_id) = self.root_id {
            let focused_handle = self.events.focused_handle(&self.arena);
            if self.settle_dirty_rebuilds(root_id, Self::MAX_REBUILD_PASSES) {
                self.events
                    .clear_dead_targets(&self.arena, self.root_id, focused_handle);
                self.layout_and_paint(root_id);
                did_tree_work = true;
            } else if self
                .arena
                .get(root_id)
                .is_some_and(|fiber| fiber.flags.contains(DirtyFlags::LAYOUT_DIRTY))
            {
                self.layout_and_paint(root_id);
                did_tree_work = true;
            } else if self
                .arena
                .get(root_id)
                .is_some_and(|fiber| fiber.flags.contains(DirtyFlags::PAINT_DIRTY))
            {
                self.run_paint_pass();
                if let Some(root) = self.arena.get_mut(root_id) {
                    root.flags.remove(DirtyFlags::PAINT_DIRTY);
                }
                did_tree_work = true;
            }
        }

        // User callbacks run only after paint and dirty settlement. Signal writes
        // performed here remain queued for the next Runtime turn.
        self.drain_layout_notifications();
        RuntimeEffects::from_redraw(did_tree_work)
    }

    /// Only the current focused target can keep a local animation deadline alive.
    fn collect_focused_animation(&mut self, now: Instant) -> RuntimeEffects {
        let focused = self.events.focused_event_target(&self.arena);
        let (repaint, deadline) = focused
            .and_then(|id| self.arena.get(id))
            .and_then(|fiber| fiber.view.as_ref())
            .map_or((false, None), |view| view.focused_animation(now));
        if repaint {
            if let Some(target) = focused {
                propagate_dirty(&mut self.arena, target, DirtyFlags::PAINT_DIRTY);
            }
            self.run_paint_pass();
        }
        RuntimeEffects {
            request_redraw: repaint,
            control_flow: deadline.map(ControlFlowEffect::WaitUntil),
            ..RuntimeEffects::default()
        }
    }

    /// Marks work originating outside the runtime as pending.
    ///
    /// The source is intentionally represented only by a marker so this core
    /// API remains independent of terminals, application events, and window
    /// systems. A host applies the returned effects just like any other turn.
    pub fn invalidate_external(&mut self, _work: ExternalInvalidation) -> RuntimeEffects {
        let Some(root_id) = self.root_id else {
            return RuntimeEffects::default();
        };

        mark_dirty_for(self.runtime_id, root_id);
        RuntimeEffects::request_redraw()
    }

    /// Notifies the runtime that external-surface content changed without
    /// invalidating the widget tree. Collects fresh external schedule demands
    /// and focused IME metadata while skipping root rebuild, layout, and paint.
    pub fn notify_external_surface(&mut self, now: Instant) -> RuntimeEffects {
        if self.root_id.is_none() {
            return RuntimeEffects::default();
        }

        let mut effects = self.externals.collect_schedule(now);
        effects.merge(self.externals.collect_focused_ime(
            &self.arena,
            &self.events,
            self.current_viewport.as_ref(),
        ));
        effects
    }

    /// Shared rebuild → reconcile → settle → layout → paint sequence.
    fn rebuild_root(&mut self, root_id: FiberId) {
        let focused_handle = self.events.focused_handle(&self.arena);
        self.rebuild_root_pass(root_id);
        let _ = self.settle_dirty_rebuilds(root_id, Self::MAX_REBUILD_PASSES - 1);

        // Resolve stale input identities before painting so fallback focus and
        // cursor state are reflected in the same frame.
        self.events
            .clear_dead_targets(&self.arena, self.root_id, focused_handle);

        self.layout_and_paint(root_id);
    }

    /// Rebuilds dirty deferred fibers across cascading passes until no new
    /// build-time signal writes remain or `max_passes` is reached.
    fn settle_dirty_rebuilds(&mut self, root_id: FiberId, max_passes: usize) -> bool {
        let mut rebuilt = false;
        for _ in 0..max_passes {
            let dirty = take_dirty(self.runtime_id);
            if dirty.is_empty() {
                break;
            }
            let targets = self.collect_rebuild_targets(dirty, root_id);
            if targets.is_empty() {
                break;
            }
            if targets.len() == 1 && targets[0] == root_id {
                self.rebuild_root_pass(root_id);
            } else {
                self.rebuild_subtrees_pass(&targets);
            }
            rebuilt = true;
        }
        rebuilt
    }

    fn rebuild_root_pass(&mut self, root_id: FiberId) {
        self.events.set_layout_available(false);
        let _scope = RuntimeScope::enter(self.runtime_id);
        let view = self
            .root_view
            .as_ref()
            .unwrap_or_else(|| panic!("rebuild_root called without a stored root description"))
            .clone();
        self.reconcile_changes.clear();
        rebuild_root_fiber(&mut self.arena, root_id, view, &mut self.reconcile_changes);
        self.apply_reconcile_changes();
    }

    /// Rebuilds only the deduplicated dirty deferred subtrees, preserving
    /// sibling fibers, external handlers, and animations.
    fn rebuild_subtrees_pass(&mut self, targets: &[FiberId]) {
        self.events.set_layout_available(false);
        let _scope = RuntimeScope::enter(self.runtime_id);
        self.reconcile_changes.clear();
        for &target_id in targets {
            let Some(component) = self
                .arena
                .get(target_id)
                .and_then(|fiber| fiber.component.clone())
            else {
                continue;
            };
            rebuild_deferred_fiber(
                &mut self.arena,
                target_id,
                component,
                &mut self.reconcile_changes,
            );
            propagate_dirty(
                &mut self.arena,
                target_id,
                DirtyFlags::LAYOUT_DIRTY | DirtyFlags::PAINT_DIRTY,
            );
        }
        self.apply_reconcile_changes();
    }

    fn layout_and_paint(&mut self, root_id: FiberId) -> LayoutOutcome {
        self.events.set_layout_available(false);
        let viewport_size = self
            .current_viewport
            .as_ref()
            .map(|v| v.logical_size)
            .unwrap_or(Size::new(800.0, 600.0));
        let constraints = BoxConstraints::loose(viewport_size);
        // Intrinsic text widths must use the same advances as paint, including DPI.
        let scale = crate::text::normalize_raster_scale(
            self.current_viewport
                .as_ref()
                .map_or(1.0, |v| v.scale_factor),
        );
        let full_text_geometry = self.geometry_stamp != self.metrics_stamp;
        self.traverse_scratch.clear();
        self.traverse_scratch.push(root_id);
        while let Some(id) = self.traverse_scratch.pop() {
            if let Some(fiber) = self.arena.get(id) {
                let needs_visit =
                    full_text_geometry || fiber.flags.contains(DirtyFlags::LAYOUT_DIRTY);
                if !needs_visit {
                    continue;
                }
                self.traverse_scratch.extend_from_slice(&fiber.children);
                if let Some(view) = &fiber.view {
                    let text_scale = view.text_scale();
                    view.prepare_text_geometry(&self.text_metrics, &mut |ch| {
                        if text_scale == 0.0 {
                            0.0
                        } else {
                            self.encoder.advance_width(
                                ch,
                                scale * text_scale,
                                self.text_metrics.cell_width,
                            ) * text_scale
                        }
                    });
                }
            }
        }
        self.geometry_stamp = self.metrics_stamp;
        let outcome = layout_fiber_with_scratch(
            &mut self.arena,
            LayoutRequest {
                id: root_id,
                constraints,
                origin: Point::ZERO,
                metrics: &self.text_metrics,
                metrics_stamp: self.metrics_stamp,
                use_cache: true,
            },
            &mut self.layout_scratch,
        );
        if outcome.committed {
            self.events.set_layout_available(true);
            self.collect_post_layout(root_id);
            self.events.retry_pending_focus_visibility(&self.arena);
        }
        self.run_paint_pass();

        // The layout transaction retains prior/fallback geometry on failure.
        // Consume this attempt even then: only a new invalidation may retry it.
        // A root pass completes work for descendants as well as the root.
        self.traverse_scratch.clear();
        self.traverse_scratch.push(root_id);
        while let Some(id) = self.traverse_scratch.pop() {
            if let Some(fiber) = self.arena.get_mut(id) {
                fiber.flags = DirtyFlags::NONE;
                self.traverse_scratch.extend_from_slice(&fiber.children);
            }
        }
        outcome
    }

    fn collect_post_layout(&mut self, root_id: FiberId) {
        self.traverse_scratch.clear();
        self.traverse_scratch.push(root_id);
        while let Some(id) = self.traverse_scratch.pop() {
            let Some(fiber) = self.arena.get(id) else {
                continue;
            };
            let rect = fiber.layout_rect;
            let view = fiber.view.clone();
            self.traverse_scratch.extend_from_slice(&fiber.children);
            let (Some(rect), Some(view)) = (rect, view) else {
                continue;
            };
            self.child_rects_scratch.clear();
            if let Some(fiber) = self.arena.get(id) {
                for &child in &fiber.children {
                    if let Some(cf) = self.arena.get(child)
                        && !cf.view.as_ref().is_some_and(|v| v.is_portal())
                        && let Some(cr) = cf.layout_rect
                    {
                        self.child_rects_scratch.push(cr);
                    }
                }
            }
            view.post_layout(rect, &self.child_rects_scratch);

            if !rect.is_valid() {
                continue;
            }
            let Some(callback) = view.layout_changed_callback() else {
                continue;
            };
            let Some(fiber) = self.arena.get_mut(id) else {
                continue;
            };
            if fiber.last_layout_notification == Some(rect) {
                continue;
            }
            fiber.last_layout_notification = Some(rect);
            self.pending_layout_notifications
                .push(PendingLayoutNotification {
                    fiber: id,
                    rect,
                    callback,
                });
        }
    }

    fn drain_layout_notifications(&mut self) {
        let notifications = std::mem::take(&mut self.pending_layout_notifications);
        for notification in notifications {
            let still_current = self
                .arena
                .get(notification.fiber)
                .is_some_and(|fiber| fiber.last_layout_notification == Some(notification.rect));
            if still_current {
                (notification.callback)(notification.rect);
            }
        }
    }

    /// Returns the viewport installed for the current frame, if any.
    pub fn current_viewport(&self) -> Option<&Viewport> {
        self.current_viewport.as_ref()
    }

    /// Initializes the GPU renderer. Must be called after a wgpu Device is
    /// available and before the first call to `encode()`.
    pub fn init_renderer(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        self.encoder.init_renderer(device, format);
    }

    #[cfg(feature = "winit")]
    pub(crate) fn prewarm_backdrop_renderer(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) {
        self.encoder.prewarm_backdrop_renderer(device, format);
    }

    /// Initializes encoder-owned Widget text resources using system default UI fonts.
    pub fn init_text_renderer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> anyhow::Result<()> {
        let fonts = harbor_text::load_system_ui_fonts()?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        self.set_text_metrics(metrics);
        self.encoder
            .init_text_resources(device, queue, format, fonts);
        Ok(())
    }

    /// Creates another Runtime with independent render buffers and shared text resources.
    pub fn create_child_runtime(&self, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let mut runtime = Self::with_text_metrics(self.text_metrics);
        runtime.init_renderer(device, format);
        runtime
            .encoder
            .inherit_text_resources(&self.encoder, device, format);
        runtime
    }

    #[cfg(test)]
    pub(crate) fn init_text_renderer_with_bind_group(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        bind_group: &wgpu::BindGroup,
    ) {
        self.encoder
            .init_text_renderer(device, format, bind_group_layout, bind_group);
    }

    /// Applies pending scene changes and encodes ordinary scenes into a pass.
    /// No-op until renderer initialization. Backdrop filters require encode_frame.
    ///
    /// `commit` live-encodes ineligible externals this pass (recovery / force).
    pub fn encode<'a>(
        &'a mut self,
        gpu: ExternalDrawGpu<'a>,
        pass: &mut wgpu::RenderPass<'a>,
        viewport: Viewport,
        commit: bool,
    ) {
        self.encoder.encode(
            gpu,
            pass,
            viewport,
            EncodeScene {
                scene_graph: &self.scene_graph,
                pending_delta: &mut self.pending_delta,
                external_draws: &self.externals.draws,
                external_damage: &self.externals.damage,
                external_eligible: &self.externals.eligible,
                auto_tone_darkness: &self.auto_tones.darkness_map,
                commit,
            },
        );
    }

    /// Encodes a full frame, including local backdrop filters, in paint order.
    /// The target is single-sampled and must match gpu.target_format() and viewport.
    /// The caller submits the encoder after this call; external callbacks run once.
    pub fn encode_frame(
        &mut self,
        gpu: ExternalDrawGpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        target: crate::renderer::FrameTarget<'_>,
        viewport: Viewport,
        commit: bool,
    ) {
        self.encoder.encode_frame(
            gpu,
            encoder,
            target,
            viewport,
            EncodeScene {
                scene_graph: &self.scene_graph,
                pending_delta: &mut self.pending_delta,
                external_draws: &self.externals.draws,
                external_damage: &self.externals.damage,
                external_eligible: &self.externals.eligible,
                auto_tone_darkness: &self.auto_tones.darkness_map,
                commit,
            },
        );
    }

    /// Resolves whether this Runtime owns at least one external draw handler.
    ///
    /// Presenters use this to select the frame clear policy: runtimes that own
    /// external draws (e.g. the main window) clear transparently, while plain
    /// widget runtimes (e.g. dialogs) keep an opaque fallback clear.
    pub fn has_external_draws(&self) -> bool {
        !self.externals.draws.is_empty()
    }

    /// Signals that the viewport has changed (e.g., due to window resize).
    ///
    /// Stores every physical/scale transition, including zero size. Marks the
    /// root fiber as LAYOUT_DIRTY only when the viewport actually changes.
    /// Returns `true` when the stored viewport changed.
    pub fn set_viewport(&mut self, viewport: Viewport) -> bool {
        if self.current_viewport.as_ref() == Some(&viewport) {
            return false;
        }
        let prev_scale_changed = self
            .current_viewport
            .as_ref()
            .is_some_and(|prev| prev.scale_factor.to_bits() != viewport.scale_factor.to_bits());
        self.current_viewport = Some(viewport);
        if prev_scale_changed {
            self.metrics_stamp = self.metrics_stamp.wrapping_add(1);
        }
        self.invalidate_layout();
        true
    }

    // ── Input ───────────────────────────────────────────────────────────

    /// Dispatches a UI event into the widget tree.
    ///
    /// Routes the event through capture → target → bubble phases,
    /// then applies any commands issued by handlers. Returns only this event's
    /// effects; prior work committed for routing is retained for the next update.
    fn apply_event_invalidation(&mut self, inv: crate::runtime::event_router::EventInvalidation) {
        let layout_fibers = self.events.take_layout_fibers();
        let paint_fibers = self.events.take_paint_fibers();
        if !layout_fibers.is_empty() {
            for fiber in layout_fibers {
                propagate_dirty(
                    &mut self.arena,
                    fiber,
                    DirtyFlags::LAYOUT_DIRTY | DirtyFlags::PAINT_DIRTY,
                );
            }
        } else if inv.layout {
            self.invalidate_layout();
        }
        if !paint_fibers.is_empty() {
            for fiber in paint_fibers {
                propagate_dirty(&mut self.arena, fiber, DirtyFlags::PAINT_DIRTY);
            }
            self.invalidate_portal_paint();
        } else if inv.paint && !inv.layout {
            self.invalidate_paint();
        }
    }

    pub fn dispatch(&mut self, event: UiEvent) -> RuntimeEffects {
        let pending = self.flush_pending_work();
        self.pending_effects.merge(pending);
        let _scope = RuntimeScope::enter(self.runtime_id);
        let inv = self.events.route_event(&self.arena, self.root_id, &event);
        self.apply_event_invalidation(inv);
        let mut effects = RuntimeEffects::from_redraw(inv.any());
        if let Some(text) = self.events.take_clipboard() {
            effects.clipboard = Some(ClipboardEffect::write(text));
        }
        if let Some(request) = self.events.take_editor_clipboard() {
            effects.clipboard = Some(ClipboardEffect::Editor(request));
        }
        if let Some(cursor) = self.events.take_cursor() {
            effects.cursor = Some(cursor);
        }
        effects.merge(self.externals.collect_focused_ime(
            &self.arena,
            &self.events,
            self.current_viewport.as_ref(),
        ));
        effects
    }

    /// Completes a tagged editor operation only while its mounted focused target is live.
    pub fn complete_clipboard(
        &mut self,
        request: u64,
        result: Result<String, crate::effects::ClipboardEffectError>,
    ) -> RuntimeEffects {
        let pending = self.flush_pending_work();
        self.pending_effects.merge(pending);
        let inv = self.events.complete_clipboard(&self.arena, request, result);
        self.apply_event_invalidation(inv);
        RuntimeEffects::from_redraw(inv.any())
    }

    /// Cancel input actions when a host gates/replaces an input-owning subtree.
    /// Consumed shortcut repeats/releases stay suppressed until release or a new
    /// native physical press, even if a modal gate drops the old release.
    pub fn cancel_active_input_ownership(&mut self, position: Point) -> RuntimeEffects {
        self.events.cancel_shortcut_actions();
        self.cancel_pointer_captures(position)
    }

    #[cfg(feature = "winit")]
    pub(crate) fn begin_key_press(&mut self, key: crate::input::event::Key) {
        self.events.begin_key_press(key);
    }

    /// Clears hover and cancels every pointer currently captured by a widget.
    ///
    /// Hosts use this at lifecycle boundaries such as window focus loss so a
    /// widget cannot observe a later button-up from a different interaction.
    pub fn cancel_pointer_captures(&mut self, position: Point) -> RuntimeEffects {
        let pointer_ids = self.events.input().captured_pointer_ids();
        // Lifecycle cancellation ends hover as well as captured presses. This
        // also dismisses hover-only help when no pointer was ever captured.
        let mut effects = self.dispatch(UiEvent::PointerBoundary(
            crate::input::event::PointerBoundaryEvent {
                pointer_id: 0,
                position: None,
                kind: crate::input::event::PointerBoundaryKind::Leave,
            },
        ));
        for pointer_id in pointer_ids {
            effects.merge(
                self.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
                    position,
                    PointerPhase::Cancel,
                    crate::input::event::PointerButton::Left,
                    pointer_id,
                ))),
            );
        }
        effects
    }

    fn run_paint_pass(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };

        let items = paint_fiber_with_scratch(
            &mut self.arena,
            PaintRequest {
                id: root_id,
                portals: self.layout_scratch.portals(),
                base_order: 0,
                metrics: &self.text_metrics,
                use_cache: true,
            },
            &mut self.next_scene_item_id,
            &mut self.paint_scratch,
        );
        let (delta, recycled) = self.scene_graph.diff_reuse(items);
        self.paint_scratch.return_items(recycled);
        self.sync_auto_tones();

        let text_dirty = delta
            .added
            .iter()
            .any(|item| item.primitive.text_run().is_some())
            || delta.modified.iter().any(|item| {
                item.primitive.text_run().is_some() || self.encoder.has_cached_text_run(item.id)
            })
            || delta
                .removed
                .iter()
                .any(|id| self.encoder.has_cached_text_run(*id));
        if text_dirty {
            self.encoder.mark_text_scene_dirty();
        }

        if let Some(pending_delta) = &mut self.pending_delta {
            pending_delta.coalesce(delta);
        } else {
            self.pending_delta = Some(delta);
        }
    }

    /// Ensures glyphs and prepares cached text runs through the frame encoder.
    ///
    /// Call after Runtime update/paint and before encoding the frame.
    pub fn prepare_text(&mut self, queue: &wgpu::Queue) {
        let raster_scale = self
            .current_viewport
            .as_ref()
            .map_or(1.0, |viewport| viewport.scale_factor);
        self.encoder.prepare_text(
            &self.scene_graph,
            &self.text_metrics,
            self.runtime_id,
            raster_scale,
            self.metrics_stamp,
            queue,
        );
    }

    #[cfg(test)]
    fn prepare_text_runs(&mut self, glyph_fn: &crate::text::GlyphFn<'_>) {
        self.encoder
            .prepare_text_runs(&self.scene_graph, &self.text_metrics, 0, glyph_fn);
    }

    // ── Accessors ──────────────────────────────────────────────────────

    /// Returns the root FiberId, if a root component has been set.
    pub fn root_id(&self) -> Option<FiberId> {
        self.root_id
    }

    /// Returns a reference to the FiberArena.
    pub fn arena(&self) -> &FiberArena {
        &self.arena
    }

    /// Returns the pending SceneDelta, if any.
    pub fn pending_delta(&self) -> Option<&SceneDelta> {
        self.pending_delta.as_ref()
    }

    /// Takes effects produced by a programmatic runtime operation before the
    /// next update turn. Hosts can apply these immediately when the runtime is
    /// otherwise idle.
    pub fn take_pending_effects(&mut self) -> RuntimeEffects {
        std::mem::take(&mut self.pending_effects)
    }

    /// Drains queued external input events produced by focusable ExternalSurface
    /// widgets during the last event dispatch.
    pub fn drain_external_input(
        &mut self,
    ) -> Vec<(
        crate::scene::primitive::ExternalDrawId,
        crate::input::event::UiEvent,
    )> {
        self.events.drain_external_input()
    }

    /// Returns a reference to the InputState.
    pub fn input(&self) -> &InputState {
        self.events.input()
    }

    /// Immediately collects the focused widget's current IME allowance and cursor area.
    pub fn sync_focused_ime(&mut self) -> RuntimeEffects {
        self.externals.collect_focused_ime(
            &self.arena,
            &self.events,
            self.current_viewport.as_ref(),
        )
    }

    /// Requests focus by stable public handle. An absent target is retained until
    /// reconciliation creates a matching enabled Focus wrapper.
    pub fn request_focus(&mut self, handle: &crate::widgets::FocusHandle) -> RuntimeEffects {
        let _scope = RuntimeScope::enter(self.runtime_id);
        let inv = self
            .events
            .request_focus_handle(&self.arena, self.root_id, handle.0);
        if inv.any() {
            self.apply_event_invalidation(inv);
            let mut effects = RuntimeEffects::request_redraw();
            effects.merge(self.sync_focused_ime());
            effects
        } else {
            RuntimeEffects::default()
        }
    }

    /// Returns the number of retained cached text runs.
    pub fn cached_text_run_count(&self) -> usize {
        self.encoder.cached_text_run_count()
    }

    #[cfg(test)]
    pub(crate) fn text_run_cache(&mut self) -> &mut TextRunCache {
        self.encoder.text_run_cache()
    }

    /// Programmatically sets the focused fiber for keyboard event routing.
    pub fn set_focus(&mut self, id: FiberId) {
        self.transition_focus(Some(id));
    }

    /// Scans the fiber tree and focuses the first focusable widget.
    /// Returns true if a focusable widget was found and focused.
    pub fn focus_first_focusable(&mut self) -> bool {
        let Some(root_id) = self.root_id else {
            return false;
        };
        if let Some(fid) = EventRouter::find_first_focusable(&self.arena, root_id) {
            self.transition_focus(Some(fid));
            true
        } else {
            false
        }
    }

    /// Clears the focused fiber.
    pub fn clear_focus(&mut self) {
        self.transition_focus(None);
    }

    /// Applies a programmatic focus transition and notifies both endpoints.
    fn transition_focus(&mut self, next: Option<FiberId>) {
        let _scope = RuntimeScope::enter(self.runtime_id);
        let inv = self.events.transition_focus(&self.arena, next);
        if inv.any() {
            self.apply_event_invalidation(inv);
            self.pending_effects.merge(RuntimeEffects::request_redraw());
            let ime = self.sync_focused_ime();
            self.pending_effects.merge(ime);
        }
    }

    /// Returns true if any modal FocusScope is currently active in the tree.
    /// The host can check this to suppress events (e.g., paste) that should
    /// be blocked while a modal is open.
    pub fn has_modal(&self) -> bool {
        let Some(root_id) = self.root_id else {
            return false;
        };
        EventRouter::tree_has_modal(&self.arena, root_id)
    }

    // ── Test / internal façades (delegate to EventRouter) ───────────────

    #[cfg(test)]
    fn route_event(&mut self, event: &UiEvent) -> bool {
        self.events
            .route_event(&self.arena, self.root_id, event)
            .any()
    }

    #[cfg(test)]
    fn route_to_single(&mut self, fiber_id: FiberId, event: &UiEvent) -> bool {
        self.events
            .route_to_single(&self.arena, fiber_id, event)
            .any()
    }

    #[cfg(test)]
    fn finish_event(&mut self, ctx: EventCtx) -> bool {
        self.events.finish_event(&self.arena, ctx).any()
    }

    #[cfg(test)]
    fn build_ancestor_path(&self, target: Option<FiberId>) -> Vec<FiberId> {
        EventRouter::build_ancestor_path(&self.arena, target)
    }

    #[cfg(test)]
    fn is_descendant_of(&self, descendant: Option<FiberId>, ancestor: FiberId) -> bool {
        EventRouter::is_descendant_of(&self.arena, descendant, ancestor)
    }

    #[cfg(test)]
    fn tree_has_modal(&self, fiber_id: FiberId) -> bool {
        EventRouter::tree_has_modal(&self.arena, fiber_id)
    }

    /// Releases transient offscreen targets and cached backdrop outputs (e.g. when minimized).
    pub fn trim_offscreen_resources(&mut self) {
        self.encoder.trim_offscreen_resources();
    }

    #[doc(hidden)]
    pub fn bench_offscreen_vram_bytes(&self) -> u64 {
        self.encoder.offscreen_vram_bytes()
    }

    #[doc(hidden)]
    pub fn bench_reconcile_only(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };
        let _scope = RuntimeScope::enter(self.runtime_id);
        let view = self
            .root_view
            .as_ref()
            .expect("bench_reconcile_only called without root view")
            .clone();
        self.reconcile_changes.clear();
        rebuild_root_fiber(&mut self.arena, root_id, view, &mut self.reconcile_changes);
        self.apply_reconcile_changes();
    }

    #[doc(hidden)]
    pub fn bench_layout_only(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };
        let viewport_size = self
            .current_viewport
            .as_ref()
            .map(|v| v.logical_size)
            .unwrap_or(Size::new(800.0, 600.0));
        let constraints = BoxConstraints::loose(viewport_size);
        let _ = layout_fiber_with_scratch(
            &mut self.arena,
            LayoutRequest {
                id: root_id,
                constraints,
                origin: Point::ZERO,
                metrics: &self.text_metrics,
                metrics_stamp: self.metrics_stamp,
                use_cache: true,
            },
            &mut self.layout_scratch,
        );
    }

    #[doc(hidden)]
    pub fn bench_paint_only(&mut self) -> Vec<crate::scene::SceneItem> {
        let Some(root_id) = self.root_id else {
            return Vec::new();
        };
        paint_fiber_with_scratch(
            &mut self.arena,
            PaintRequest {
                id: root_id,
                portals: self.layout_scratch.portals(),
                base_order: 0,
                metrics: &self.text_metrics,
                use_cache: true,
            },
            &mut self.next_scene_item_id,
            &mut self.paint_scratch,
        )
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.clear_root();
    }
}

#[cfg(test)]
mod tests;
