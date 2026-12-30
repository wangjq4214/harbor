//! GPU frame encoding: renderer ownership and paint-order draw batching.

mod damage;
mod external_clip;
#[cfg(test)]
mod tests;
mod text_resources;

use self::damage::{BackdropDamageTracker, scene_item_bounds};
#[cfg(test)]
use self::external_clip::{ExternalClipPlan, plan_external_draw};
use self::external_clip::{ExternalDrawInvocation, plan_external_draw_for_format};
use self::text_resources::TextEncodeResources;
#[cfg(test)]
use crate::decoration::ClipBehavior;
use crate::layout::Rect;
use crate::renderer::FrameTarget;
use crate::renderer::Viewport;
use crate::renderer::backdrop::{BackdropRenderer, begin_pass};
use crate::renderer::external_composite::ExternalComposite;
use crate::renderer::quad::QuadRenderer;
use crate::renderer::text_renderer::TextRenderer;
#[cfg(test)]
use crate::scene::clip::RoundedClip;
use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawFn, ExternalDrawGpu, ExternalDrawId, LensCaptureMarker,
    Primitive, ScissorRect,
};
use crate::scene::{SceneDelta, SceneGraph};
use crate::signal::RuntimeId;
#[cfg(test)]
use crate::text::GlyphFn;
use crate::text::TextMetrics;
#[cfg(test)]
use crate::text::TextRunCache;
use hashbrown::HashMap;
use std::sync::Arc;

/// Scene graph inputs required to encode one GPU frame.
pub(crate) struct EncodeScene<'a> {
    pub(crate) scene_graph: &'a SceneGraph,
    pub(crate) pending_delta: &'a mut Option<SceneDelta>,
    pub(crate) external_draws: &'a HashMap<ExternalDrawId, Arc<ExternalDrawFn<'static>>>,
    pub(crate) external_damage: &'a HashMap<ExternalDrawId, Arc<ExternalDamageFn>>,
    pub(crate) external_eligible: &'a HashMap<ExternalDrawId, bool>,
    pub(crate) external_self_clipped: &'a hashbrown::HashSet<ExternalDrawId>,
    pub(crate) auto_tone_darkness: &'a HashMap<u64, f32>,
    pub(crate) commit: bool,
}

struct FramePassState {
    start: usize,
    load: wgpu::LoadOp<wgpu::Color>,
    pending_composites: Vec<(ScissorRect, u32)>,
    dirty_backdrop_dests: Vec<ScissorRect>,
    completed_batched_filters: hashbrown::HashSet<u64>,
    captured_lens_scopes: hashbrown::HashSet<u64>,
}

impl FramePassState {
    fn new(clear_color: wgpu::Color) -> Self {
        Self {
            start: 0,
            load: wgpu::LoadOp::Clear(clear_color),
            pending_composites: Vec::new(),
            dirty_backdrop_dests: Vec::new(),
            completed_batched_filters: hashbrown::HashSet::new(),
            captured_lens_scopes: hashbrown::HashSet::new(),
        }
    }
}

/// Owns GPU renderers and encodes a paint-ordered scene into a render pass.
///
/// Lifecycle: created empty with the Runtime; renderers are initialized once a
/// wgpu Device is available; encode runs each frame after the tree paint pass.
pub(crate) struct FrameEncoder {
    renderer: Option<QuadRenderer>,
    backdrop: Option<BackdropRenderer>,
    external_composite: Option<ExternalComposite>,
    text: TextEncodeResources,
    encoded_viewport: Option<Viewport>,
    damage: BackdropDamageTracker,
}

struct FrameSliceInputs<'a, 'scene> {
    gpu: ExternalDrawGpu<'a>,
    view: &'a wgpu::TextureView,
    viewport: &'a Viewport,
    scene: &'a EncodeScene<'scene>,
    plan: &'a HashMap<u64, ExternalDrawInvocation>,
}

impl FrameEncoder {
    pub(crate) fn new() -> Self {
        Self {
            renderer: None,
            backdrop: None,
            external_composite: None,
            text: TextEncodeResources::new(),
            encoded_viewport: None,
            damage: BackdropDamageTracker::default(),
        }
    }

    pub(crate) fn init_renderer(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        self.renderer = Some(QuadRenderer::new(device, format));
        self.backdrop = None;
        self.external_composite = None;
    }

    #[cfg(feature = "winit")]
    pub(crate) fn prewarm_backdrop_renderer(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) {
        let backdrop = self
            .backdrop
            .get_or_insert_with(|| BackdropRenderer::new(device, format));
        backdrop.prewarm_glass(device);
    }

    #[cfg(test)]
    pub(crate) fn init_text_renderer(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        bind_group: &wgpu::BindGroup,
    ) {
        self.text
            .init_text_renderer(device, format, bind_group_layout, bind_group);
    }

    pub(crate) fn init_text_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: harbor_text::FontBook,
    ) {
        self.text.init_text_resources(device, queue, format, fonts);
    }

    pub(crate) fn inherit_text_resources(
        &mut self,
        parent: &Self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) {
        self.text
            .inherit_text_resources(&parent.text, device, format);
    }

    pub(crate) fn advance_width(&self, ch: char, scale: f32, fallback: f32) -> f32 {
        self.text.advance_width(ch, scale, fallback)
    }

    pub(crate) fn mark_text_scene_dirty(&mut self) {
        self.text.mark_text_scene_dirty();
    }

    pub(crate) fn has_cached_text_run(&self, id: u64) -> bool {
        self.text.has_cached_text_run(id)
    }

    pub(crate) fn prepare_text(
        &mut self,
        scene_graph: &SceneGraph,
        metrics: &TextMetrics,
        owner: RuntimeId,
        raster_scale: f32,
        metrics_stamp: u64,
        queue: &wgpu::Queue,
    ) {
        self.text.prepare_text(
            scene_graph,
            metrics,
            owner,
            raster_scale,
            metrics_stamp,
            queue,
        );
    }

    pub(crate) fn release_text_owner(&mut self, owner: RuntimeId) {
        self.text.release_text_owner(owner);
    }

    /// Replaces the shared UI `FontBook` on the widget atlas and invalidates cached
    /// text runs so the next prepare pass rebinds the new atlas and re-lays out runs.
    pub(crate) fn replace_text_fonts(&mut self, fonts: harbor_text::FontBook) {
        self.text.replace_text_fonts(fonts);
    }

    pub(crate) fn cached_text_run_count(&self) -> usize {
        self.text.cached_text_run_count()
    }

    #[cfg(test)]
    pub(crate) fn text_run_cache(&mut self) -> &mut TextRunCache {
        self.text.text_run_cache()
    }

    #[cfg(test)]
    pub(crate) fn text_instances_dirty(&self) -> bool {
        self.text.text_instances_dirty()
    }

    #[cfg(test)]
    pub(crate) fn mark_text_instances_uploaded(&mut self) {
        self.text.mark_text_instances_uploaded();
    }

    /// Prepares cached glyph layouts from the current retained scene.
    ///
    /// Scene item IDs are cache keys. A changed atlas revision invalidates every
    /// run because a repack may have changed all previously cached UVs.
    #[cfg(test)]
    pub(crate) fn prepare_text_runs(
        &mut self,
        scene_graph: &SceneGraph,
        metrics: &TextMetrics,
        atlas_revision: u64,
        glyph_fn: &GlyphFn<'_>,
    ) {
        self.text
            .prepare_text_runs(scene_graph, metrics, atlas_revision, glyph_fn);
    }

    #[cfg(test)]
    pub(crate) fn prepare_text_runs_at_scale(
        &mut self,
        scene_graph: &SceneGraph,
        metrics: &TextMetrics,
        atlas_revision: u64,
        raster_scale: f32,
        glyph_fn: &GlyphFn<'_>,
    ) {
        self.text.prepare_text_runs_at_scale(
            scene_graph,
            metrics,
            atlas_revision,
            raster_scale,
            glyph_fn,
        );
    }

    /// Encodes ordinary scenes into a caller-owned render pass.
    pub(crate) fn offscreen_vram_bytes(&self) -> u64 {
        self.backdrop
            .as_ref()
            .map_or(0, BackdropRenderer::vram_bytes)
            + self
                .external_composite
                .as_ref()
                .map_or(0, ExternalComposite::vram_bytes)
    }

    /// Releases transient offscreen targets and cached backdrop outputs (e.g. on minimize).
    pub(crate) fn trim_offscreen_resources(&mut self) {
        if let Some(backdrop) = &mut self.backdrop {
            backdrop.trim();
        }
        if let Some(composite) = &mut self.external_composite {
            composite.release_scratch();
        }
        self.damage.clear_bounds();
    }

    /// Initiates non-blocking `map_async` on any staged lowest-mip luminance readbacks
    /// recorded during the most recent [`Self::encode_frame`] call.
    pub(crate) fn begin_luminance_readbacks(&self) {
        if let Some(backdrop) = &self.backdrop {
            backdrop.begin_luminance_readbacks();
        }
    }

    /// Polls completed asynchronous luminance readbacks without blocking (`PollType::Poll`).
    pub(crate) fn poll_luminance_readings(&self, device: &wgpu::Device) -> Vec<(u64, f32)> {
        self.backdrop.as_ref().map_or_else(Vec::new, |backdrop| {
            backdrop.poll_luminance_readings(device)
        })
    }

    /// Returns `true` when at least one lowest-mip luminance readback is still in flight.
    pub(crate) fn has_pending_luminance_readbacks(&self) -> bool {
        self.backdrop
            .as_ref()
            .is_some_and(BackdropRenderer::has_pending_luminance_readbacks)
    }

    pub(crate) fn encode<'a>(
        &'a mut self,
        gpu: ExternalDrawGpu<'a>,
        pass: &mut wgpu::RenderPass<'a>,
        viewport: Viewport,
        mut scene: EncodeScene<'_>,
    ) {
        assert!(
            !scene
                .scene_graph
                .items()
                .iter()
                .any(|item| item.primitive.is_backdrop()),
            "BackdropFilter requires Runtime::encode_frame"
        );
        let plan = self.prepare(gpu, &viewport, &mut scene, false);
        self.encode_items(
            gpu,
            pass,
            &viewport,
            &scene,
            scene.scene_graph.items(),
            &plan,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_lens_content_capture(
        &self,
        slice_inputs: &FrameSliceInputs<'_, '_>,
        encoder: &mut wgpu::CommandEncoder,
        items: &[crate::scene::SceneItem],
        index: usize,
        scope_id: u64,
        lens_item_id: u64,
        copy_source: Option<&wgpu::Texture>,
        state: &mut FramePassState,
    ) {
        // Flush pure background behind the control before capturing the lens pyramid
        // and rasterizing foreground labels/icons into the pooled `uContent` scratch texture.
        self.flush_frame_slice(
            slice_inputs,
            encoder,
            &mut state.load,
            &items[state.start..index],
            &mut state.pending_composites,
        );
        if let Some(backdrop) = &self.backdrop
            && let Some(content_view) = backdrop.lens_content_view()
            && let Some((crop, _, _)) = backdrop.filter_region(lens_item_id)
        {
            backdrop.capture_glass_pyramid(encoder, lens_item_id, copy_source);
            let content_items: Vec<crate::scene::SceneItem> = items
                .iter()
                .filter(|cand| cand.lens_capture == Some(LensCaptureMarker::Content { scope_id }))
                .cloned()
                .collect();
            let mut content_pass = begin_pass(
                encoder,
                content_view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            content_pass.set_scissor_rect(crop.x, crop.y, crop.width, crop.height);
            self.encode_items(
                slice_inputs.gpu,
                &mut content_pass,
                slice_inputs.viewport,
                slice_inputs.scene,
                &content_items,
                slice_inputs.plan,
            );
            state.captured_lens_scopes.insert(scope_id);
        }
        state.start = index;
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_lens_glass(
        &self,
        slice_inputs: &FrameSliceInputs<'_, '_>,
        encoder: &mut wgpu::CommandEncoder,
        items: &[crate::scene::SceneItem],
        index: usize,
        item_id: u64,
        scope_id: u64,
        target: &FrameTarget<'_>,
        state: &mut FramePassState,
    ) {
        self.flush_frame_slice(
            slice_inputs,
            encoder,
            &mut state.load,
            &items[state.start..index],
            &mut state.pending_composites,
        );
        if let Some(backdrop) = &self.backdrop {
            if !state.captured_lens_scopes.contains(&scope_id) {
                if let Some(content_view) = backdrop.lens_content_view() {
                    let _clear_pass = begin_pass(
                        encoder,
                        content_view,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    );
                }
                backdrop.capture_glass_pyramid(encoder, item_id, target.copy_source);
            }
            backdrop.composite_glass_with_prepared_pyramid(
                slice_inputs.gpu.device(),
                encoder,
                item_id,
                target.view,
            );
            if let Some((_, dest, _)) = backdrop.filter_region(item_id) {
                state.dirty_backdrop_dests.push(dest);
            }
        }
        state.start = index + 1;
    }

    fn encode_dirty_backdrop_batch(
        &self,
        slice_inputs: &FrameSliceInputs<'_, '_>,
        encoder: &mut wgpu::CommandEncoder,
        items: &[crate::scene::SceneItem],
        index: usize,
        target: &FrameTarget<'_>,
        state: &mut FramePassState,
    ) {
        // Cache miss or damaged: flush the open main pass once, then batch any following
        // independent dirty backdrop filters before resuming the main pass.
        self.flush_frame_slice(
            slice_inputs,
            encoder,
            &mut state.load,
            &items[state.start..index],
            &mut state.pending_composites,
        );
        let mut deferred_items_bounds: Vec<ScissorRect> = Vec::new();
        let mut batch_dests: Vec<ScissorRect> = Vec::new();
        if let Some(backdrop) = &self.backdrop {
            let mut scan = index;
            while scan < items.len() {
                let cand = &items[scan];
                if cand.primitive.is_backdrop() {
                    let Some((crop, dest, _)) = backdrop.filter_region(cand.id) else {
                        scan += 1;
                        continue;
                    };
                    let cand_cached = backdrop.has_cached_output(cand.id)
                        && !state
                            .dirty_backdrop_dests
                            .iter()
                            .any(|d| d.intersects(&crop))
                        && !batch_dests.iter().any(|d| d.intersects(&crop));
                    if cand_cached {
                        deferred_items_bounds.push(dest);
                        scan += 1;
                        continue;
                    }
                    if scan > index
                        && (deferred_items_bounds.iter().any(|b| b.intersects(&crop))
                            || batch_dests.iter().any(|d| d.intersects(&crop)))
                    {
                        break;
                    }
                    backdrop.filter(
                        slice_inputs.gpu.device(),
                        encoder,
                        cand.id,
                        target.copy_source,
                        target.view,
                    );
                    if backdrop.wants_cache_populate(cand.id) {
                        backdrop.mark_cache_populated(cand.id);
                    }
                    batch_dests.push(dest);
                    state.dirty_backdrop_dests.push(dest);
                    state.completed_batched_filters.insert(cand.id);
                } else {
                    deferred_items_bounds.push(scene_item_bounds(cand, slice_inputs.viewport));
                }
                scan += 1;
            }
        }
        state.start = index;
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_masked_external(
        &self,
        slice_inputs: &FrameSliceInputs<'_, '_>,
        encoder: &mut wgpu::CommandEncoder,
        items: &[crate::scene::SceneItem],
        index: usize,
        invocation: &ExternalDrawInvocation,
        cb: &ExternalDrawFn<'static>,
        scratch_view: &wgpu::TextureView,
        state: &mut FramePassState,
    ) {
        let overlaps_pending = state
            .pending_composites
            .iter()
            .any(|(prev_s, _)| prev_s.intersects(&invocation.scissor));
        if state.start < index || overlaps_pending {
            self.flush_frame_slice(
                slice_inputs,
                encoder,
                &mut state.load,
                &items[state.start..index],
                &mut state.pending_composites,
            );
        }
        let scratch_load = if state.pending_composites.is_empty() {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        {
            let mut ext_pass = begin_pass(encoder, scratch_view, scratch_load);
            ext_pass.set_viewport(
                0.0,
                0.0,
                slice_inputs.viewport.physical_size.0 as f32,
                slice_inputs.viewport.physical_size.1 as f32,
                0.0,
                1.0,
            );
            ext_pass.set_scissor_rect(
                invocation.scissor.x,
                invocation.scissor.y,
                invocation.scissor.width,
                invocation.scissor.height,
            );
            cb(
                invocation.id,
                &invocation.context,
                slice_inputs.gpu,
                &mut ext_pass,
                invocation.mode,
            );
        }
        state
            .pending_composites
            .push((invocation.scissor, invocation.mask_slot));
        state.start = index + 1;
    }

    pub(crate) fn encode_frame(
        &mut self,
        gpu: ExternalDrawGpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        target: FrameTarget<'_>,
        viewport: Viewport,
        mut scene: EncodeScene<'_>,
    ) {
        if !viewport.is_drawable() {
            return;
        }
        let full_invalidate = self.damage.snapshot_delta(
            &viewport,
            self.encoded_viewport.as_ref(),
            target.clear_color,
            scene.pending_delta.as_ref(),
        );

        let plan = self.prepare(gpu, &viewport, &mut scene, true);
        let items = scene.scene_graph.items();
        if self.backdrop.is_none() && items.iter().any(|i| i.primitive.is_backdrop()) {
            self.backdrop = Some(BackdropRenderer::new(gpu.device(), gpu.target_format()));
        }
        if let Some(backdrop) = &mut self.backdrop {
            self.damage.collect_damage_and_indices(
                items,
                &viewport,
                full_invalidate,
                &plan,
                scene.external_damage,
            );
            let damage = &self.damage;
            backdrop.prepare(
                gpu.device(),
                gpu.queue(),
                &viewport,
                items,
                target.copy_source.is_some(),
                scene.auto_tone_darkness,
                |filter_id, crop| damage.is_crop_damaged(full_invalidate, filter_id, crop),
            );
        }
        self.damage.update_item_bounds(items, &viewport);
        self.damage
            .collect_lens_scopes(items, self.backdrop.as_ref());

        let view = self
            .backdrop
            .as_ref()
            .and_then(BackdropRenderer::view)
            .unwrap_or(target.view);
        let mut state = FramePassState::new(target.clear_color);
        let slice_inputs = FrameSliceInputs {
            gpu,
            view,
            viewport: &viewport,
            scene: &scene,
            plan: &plan,
        };
        let mut index = 0usize;
        while index < items.len() {
            let item = &items[index];
            if let Some(LensCaptureMarker::Content { scope_id }) = item.lens_capture
                && let Some(lens_item_id) = self.damage.lens_item_id(scope_id)
                && !state.captured_lens_scopes.contains(&scope_id)
            {
                self.encode_lens_content_capture(
                    &slice_inputs,
                    encoder,
                    items,
                    index,
                    scope_id,
                    lens_item_id,
                    target.copy_source,
                    &mut state,
                );
                index += 1;
                continue;
            }
            if item.primitive.is_backdrop() {
                if let Some(LensCaptureMarker::Lens { scope_id }) = item.lens_capture
                    && self
                        .backdrop
                        .as_ref()
                        .is_some_and(|b| b.has_lens_content(item.id))
                {
                    self.encode_lens_glass(
                        &slice_inputs,
                        encoder,
                        items,
                        index,
                        item.id,
                        scope_id,
                        &target,
                        &mut state,
                    );
                    index += 1;
                    continue;
                }
                if state.completed_batched_filters.contains(&item.id) {
                    index += 1;
                    continue;
                }
                let is_cached = self
                    .backdrop
                    .as_ref()
                    .is_some_and(|b| b.has_cached_output(item.id));
                let dest_overlaps_dirty = self
                    .backdrop
                    .as_ref()
                    .and_then(|b| b.filter_region(item.id))
                    .is_some_and(|(crop, _, _)| {
                        state
                            .dirty_backdrop_dests
                            .iter()
                            .any(|d| d.intersects(&crop))
                    });
                if is_cached && !dest_overlaps_dirty {
                    // Cache hit: keep the active main RenderPass open and blit inside encode_items!
                    index += 1;
                    continue;
                }
                self.encode_dirty_backdrop_batch(
                    &slice_inputs,
                    encoder,
                    items,
                    index,
                    &target,
                    &mut state,
                );
                index += 1;
                continue;
            } else if let Primitive::External { draw, .. } = &item.primitive
                && let (Some(invocation), Some(cb)) =
                    (plan.get(&item.id), scene.external_draws.get(draw))
                && invocation.apply_rounded_mask
                && let Some(scratch_view) = self
                    .external_composite
                    .as_ref()
                    .and_then(ExternalComposite::scratch_view)
            {
                self.encode_masked_external(
                    &slice_inputs,
                    encoder,
                    items,
                    index,
                    invocation,
                    cb.as_ref(),
                    scratch_view,
                    &mut state,
                );
            }
            index += 1;
        }
        self.flush_frame_slice(
            &slice_inputs,
            encoder,
            &mut state.load,
            &items[state.start..],
            &mut state.pending_composites,
        );
        if let Some(backdrop) = &self.backdrop {
            backdrop.present(encoder, target.view);
        }
    }

    fn flush_frame_slice(
        &self,
        inputs: &FrameSliceInputs<'_, '_>,
        encoder: &mut wgpu::CommandEncoder,
        load: &mut wgpu::LoadOp<wgpu::Color>,
        items: &[crate::scene::SceneItem],
        pending_composites: &mut Vec<(ScissorRect, u32)>,
    ) {
        if !matches!(*load, wgpu::LoadOp::Clear(_))
            && pending_composites.is_empty()
            && items.is_empty()
        {
            return;
        }
        let mut pass = begin_pass(encoder, inputs.view, *load);
        *load = wgpu::LoadOp::Load;
        if !pending_composites.is_empty()
            && let Some(external_composite) = &self.external_composite
        {
            for (scissor, mask_slot) in pending_composites.drain(..) {
                pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
                external_composite.encode(&mut pass, mask_slot);
            }
            pass.set_scissor_rect(
                0,
                0,
                inputs.viewport.physical_size.0,
                inputs.viewport.physical_size.1,
            );
        }
        if !items.is_empty() {
            self.encode_items(
                inputs.gpu,
                &mut pass,
                inputs.viewport,
                inputs.scene,
                items,
                inputs.plan,
            );
        }
    }

    fn prepare(
        &mut self,
        gpu: ExternalDrawGpu<'_>,
        viewport: &Viewport,
        scene: &mut EncodeScene<'_>,
        use_offscreen_external_masks: bool,
    ) -> HashMap<u64, ExternalDrawInvocation> {
        let Some(renderer) = &mut self.renderer else {
            return HashMap::new();
        };
        let queue = gpu.queue();
        let viewport_changed = self.encoded_viewport.as_ref() != Some(viewport);
        let delta = scene.pending_delta.take();
        let non_empty_delta = delta.as_ref().filter(|d| !d.is_empty());
        if let Some(delta) = non_empty_delta {
            renderer.update(queue, delta, viewport);
        }
        let raw_items = scene.scene_graph.items();
        if non_empty_delta.is_some() {
            renderer.sync_paint_order(queue, raw_items);
        }
        if viewport_changed {
            renderer.refresh_viewport(queue, raw_items, viewport);
        }
        self.text.update_if_dirty(
            queue,
            scene.scene_graph,
            viewport,
            non_empty_delta,
            viewport_changed,
        );
        self.encoded_viewport = Some(viewport.clone());

        let mut external_invocations = HashMap::new();
        let mut clip_masks = Vec::new();
        for item in raw_items {
            let Primitive::External { draw, rect } = &item.primitive else {
                continue;
            };
            if !scene.external_draws.contains_key(draw) {
                continue;
            }
            let eligible = scene.external_eligible.get(draw).copied().unwrap_or(true);
            let self_clipped = scene.external_self_clipped.contains(draw);
            let Some(mut invocation) = plan_external_draw_for_format(
                *draw,
                *rect,
                &item.clips,
                viewport,
                eligible,
                scene.commit,
                gpu.target_format().is_srgb(),
                self_clipped,
            ) else {
                continue;
            };
            if invocation.apply_rounded_mask {
                invocation.mask_slot = clip_masks.len() as u32;
                clip_masks.push((item.clips.as_slice(), *rect));
            }
            external_invocations.insert(item.id, invocation);
        }
        if use_offscreen_external_masks {
            if !clip_masks.is_empty() {
                let external_composite = self.external_composite.get_or_insert_with(|| {
                    ExternalComposite::new(gpu.device(), gpu.target_format())
                });
                external_composite.prepare(queue, viewport, &clip_masks);
            } else if let Some(external_composite) = &mut self.external_composite {
                external_composite.release_scratch();
            }
        } else {
            renderer.upload_clip_masks(queue, &clip_masks, viewport);
        }
        external_invocations
    }

    fn encode_items<'a>(
        &'a self,
        gpu: ExternalDrawGpu<'a>,
        pass: &mut wgpu::RenderPass<'a>,
        viewport: &Viewport,
        scene: &EncodeScene<'_>,
        items: &[crate::scene::SceneItem],
        plan: &HashMap<u64, ExternalDrawInvocation>,
    ) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        let mut quad_run = PaintOrderQuadRun::default();
        let mut deferred_texts: Vec<(u32, u32, Option<Rect>)> = Vec::new();
        let flush_deferred_texts =
            |tr: &'a TextRenderer,
             pass: &mut wgpu::RenderPass<'a>,
             deferred: &mut Vec<(u32, u32, Option<Rect>)>| {
                if deferred.is_empty() {
                    return;
                }
                let mut batch = TextRunBatch::default();
                for (start, end, _) in deferred.drain(..) {
                    batch.extend(tr, pass, start, end);
                }
                batch.flush(tr, pass);
            };
        for item in items {
            match &item.primitive {
                Primitive::External { draw, .. } => {
                    quad_run.flush(renderer, pass);
                    if let Some(tr) = self.text.renderer() {
                        flush_deferred_texts(tr, pass, &mut deferred_texts);
                    }
                    if let (Some(invocation), Some(cb)) =
                        (plan.get(&item.id), scene.external_draws.get(draw))
                    {
                        pass.set_scissor_rect(
                            invocation.scissor.x,
                            invocation.scissor.y,
                            invocation.scissor.width,
                            invocation.scissor.height,
                        );
                        cb(
                            invocation.id,
                            &invocation.context,
                            gpu,
                            pass,
                            invocation.mode,
                        );
                        if invocation.apply_rounded_mask {
                            pass.set_scissor_rect(
                                invocation.scissor.x,
                                invocation.scissor.y,
                                invocation.scissor.width,
                                invocation.scissor.height,
                            );
                            renderer.encode_clip_mask(pass, invocation.mask_slot);
                        }
                        pass.set_scissor_rect(
                            0,
                            0,
                            viewport.physical_size.0,
                            viewport.physical_size.1,
                        );
                    }
                }
                Primitive::Text { .. } => {
                    if let Some(tr) = self.text.renderer()
                        && let Some((start, end)) = tr.range_of(item.id)
                    {
                        deferred_texts.push((start, end, tr.bounds_of(item.id)));
                    }
                }
                primitive if primitive.is_backdrop() => {
                    quad_run.flush(renderer, pass);
                    if let Some(tr) = self.text.renderer() {
                        flush_deferred_texts(tr, pass, &mut deferred_texts);
                    }
                    if let Some(backdrop) = &self.backdrop
                        && backdrop.has_cached_output(item.id)
                    {
                        backdrop.encode_cached_in_pass(pass, item.id, viewport.physical_size);
                    }
                }
                _ => {
                    if let Some(order_idx) = renderer.paint_order_of(item.id) {
                        // Only flush deferred texts when this quad visually overlaps one of them,
                        // allowing interleaved non-overlapping sibling quads & labels to batch.
                        let overlaps_text = !deferred_texts.is_empty() && {
                            match item_quad_bounds(item) {
                                Some(qb) => deferred_texts.iter().any(|(_, _, tb)| match tb {
                                    Some(tb) => rects_overlap(qb, *tb),
                                    None => true,
                                }),
                                None => true,
                            }
                        };
                        if overlaps_text {
                            quad_run.flush(renderer, pass);
                            if let Some(tr) = self.text.renderer() {
                                flush_deferred_texts(tr, pass, &mut deferred_texts);
                            }
                        }
                        quad_run.extend(renderer, pass, order_idx);
                    } else {
                        quad_run.flush(renderer, pass);
                        if let Some(tr) = self.text.renderer() {
                            flush_deferred_texts(tr, pass, &mut deferred_texts);
                        }
                    }
                }
            }
        }
        quad_run.flush(renderer, pass);
        if let Some(tr) = self.text.renderer() {
            flush_deferred_texts(tr, pass, &mut deferred_texts);
        }
    }
}

fn item_quad_bounds(item: &crate::scene::SceneItem) -> Option<Rect> {
    let raw = match &item.primitive {
        Primitive::Quad { rect, .. }
        | Primitive::Icon { rect, .. }
        | Primitive::Border { rect, .. }
        | Primitive::OuterShadow { rect, .. } => *rect,
        _ => return None,
    };
    let transformed = item.transform.transform_rect(raw);
    if !transformed.min.x.is_finite()
        || !transformed.min.y.is_finite()
        || !transformed.max.x.is_finite()
        || !transformed.max.y.is_finite()
    {
        return None;
    }
    // Pad by 1 dp to cover anti-aliased edge coverage strictly.
    Some(Rect {
        min: crate::layout::Point::new(transformed.min.x - 1.0, transformed.min.y - 1.0),
        max: crate::layout::Point::new(transformed.max.x + 1.0, transformed.max.y + 1.0),
    })
}

#[inline]
fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.min.x < b.max.x && a.max.x > b.min.x && a.min.y < b.max.y && a.max.y > b.min.y
}

#[derive(Default)]
struct PaintOrderQuadRun {
    start: Option<u32>,
    count: u32,
}

impl PaintOrderQuadRun {
    fn flush<'a>(&mut self, renderer: &'a QuadRenderer, pass: &mut wgpu::RenderPass<'a>) {
        if let Some(start) = self.start.take() {
            renderer.encode_paint_order_range(pass, start, self.count);
        }
        self.count = 0;
    }

    fn extend<'a>(
        &mut self,
        renderer: &'a QuadRenderer,
        pass: &mut wgpu::RenderPass<'a>,
        order_idx: u32,
    ) {
        if let Some(start) = self.start
            && start + self.count == order_idx
        {
            self.count += 1;
            return;
        }
        self.flush(renderer, pass);
        self.start = Some(order_idx);
        self.count = 1;
    }
}

#[derive(Default)]
struct TextRunBatch {
    start: u32,
    end: u32,
    active: bool,
}

impl TextRunBatch {
    fn flush<'a>(&mut self, renderer: &'a TextRenderer, pass: &mut wgpu::RenderPass<'a>) {
        if self.active {
            renderer.encode_range(pass, self.start, self.end);
            self.active = false;
        }
    }

    fn extend<'a>(
        &mut self,
        renderer: &'a TextRenderer,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        end: u32,
    ) {
        if self.active && self.end == start {
            self.end = end;
            return;
        }
        self.flush(renderer, pass);
        self.start = start;
        self.end = end;
        self.active = start < end;
    }
}

#[cfg(test)]
#[path = "layout_resources_tests.rs"]
mod layout_resources_tests;
