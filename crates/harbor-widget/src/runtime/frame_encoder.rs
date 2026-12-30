//! GPU frame encoding: renderer ownership and paint-order draw batching.

use crate::decoration::ClipBehavior;
use crate::layout::Rect;
use crate::renderer::FrameTarget;
use crate::renderer::Viewport;
use crate::renderer::backdrop::{BackdropRenderer, begin_pass};
use crate::renderer::external_composite::ExternalComposite;
use crate::renderer::quad::QuadRenderer;
use crate::renderer::text_renderer::TextRenderer;
use crate::renderer::widget_text_atlas::WidgetTextAtlas;
use crate::scene::clip::RoundedClip;
use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawContext, ExternalDrawFn, ExternalDrawGpu, ExternalDrawId,
    ExternalDrawMode, LensCaptureMarker, Primitive, ScissorRect,
};
use crate::scene::{SceneDelta, SceneGraph};
use crate::signal::RuntimeId;
#[cfg(test)]
use crate::text::GlyphFn;
use crate::text::{TextMetrics, TextRunCache};
use hashbrown::HashMap;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Encoder-facing decision for one external SceneItem.
enum ExternalClipPlan {
    Skip,
    Draw {
        scissor: ScissorRect,
        apply_rounded_mask: bool,
    },
}

fn rounded_corners_intersect(rect: ScissorRect, clip: &RoundedClip, viewport: &Viewport) -> bool {
    if clip.behavior() == ClipBehavior::None {
        return false;
    }
    let radii = clip.radii().as_array();
    if radii.iter().all(|&r| r <= 0.0) {
        return false;
    }
    let bounds = clip.rect();
    let scale = viewport.scale_factor;
    let phys = viewport.physical_size;
    let corner_rects = [
        Rect::from_min_size(bounds.min, crate::layout::Size::new(radii[0], radii[0])),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.max.x - radii[1], bounds.min.y),
            crate::layout::Size::new(radii[1], radii[1]),
        ),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.max.x - radii[2], bounds.max.y - radii[2]),
            crate::layout::Size::new(radii[2], radii[2]),
        ),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.min.x, bounds.max.y - radii[3]),
            crate::layout::Size::new(radii[3], radii[3]),
        ),
    ];
    corner_rects.into_iter().enumerate().any(|(i, corner)| {
        radii[i] > 0.0
            && rect.intersects(&ExternalDrawContext::compute_scissor(corner, scale, phys))
    })
}

impl ExternalClipPlan {
    #[cfg(test)]
    fn from(rect: Rect, clips: &[RoundedClip], viewport: &Viewport) -> Self {
        Self::from_with_format(rect, clips, viewport, true)
    }

    fn from_with_format(
        rect: Rect,
        clips: &[RoundedClip],
        viewport: &Viewport,
        is_srgb: bool,
    ) -> Self {
        let mut scissor = ExternalDrawContext::compute_scissor(
            rect,
            viewport.scale_factor,
            viewport.physical_size,
        );
        if scissor.is_empty() {
            return Self::Skip;
        }
        for clip in clips {
            if clip.behavior() == ClipBehavior::None {
                continue;
            }
            let clip_scissor = ExternalDrawContext::compute_scissor(
                clip.rect(),
                viewport.scale_factor,
                viewport.physical_size,
            );
            scissor = scissor.intersect(&clip_scissor);
            if scissor.is_empty() {
                return Self::Skip;
            }
        }
        let mut apply_rounded_mask = false;
        for clip in clips {
            if clip.behavior() == ClipBehavior::None {
                continue;
            }
            let has_radius = clip.radii().as_array().iter().any(|&r| r > 0.0);
            if has_radius && (is_srgb || rounded_corners_intersect(scissor, clip, viewport)) {
                apply_rounded_mask = true;
            }
        }
        Self::Draw {
            scissor,
            apply_rounded_mask,
        }
    }
}

/// Callback arguments plus clip scissor for one external SceneItem.
///
/// Ancestor clips may shrink `scissor` and set `apply_rounded_mask`; they must
/// not rewrite the draw id, allocation context, or Live/Retain mode.
struct ExternalDrawInvocation {
    id: ExternalDrawId,
    context: ExternalDrawContext,
    mode: ExternalDrawMode,
    scissor: ScissorRect,
    apply_rounded_mask: bool,
    mask_slot: u32,
}

#[cfg(test)]
fn plan_external_draw(
    id: impl Into<ExternalDrawId>,
    rect: Rect,
    clips: &[RoundedClip],
    viewport: &Viewport,
    eligible: bool,
    commit: bool,
) -> Option<ExternalDrawInvocation> {
    plan_external_draw_for_format(id, rect, clips, viewport, eligible, commit, true, false)
}

fn single_rounded_clip_phys(
    clips: &[RoundedClip],
    viewport: &Viewport,
) -> Option<Option<crate::scene::primitive::ExternalRoundedClip>> {
    let mut found: Option<crate::scene::primitive::ExternalRoundedClip> = None;
    let scale = viewport.scale_factor;
    for clip in clips {
        if clip.behavior() == ClipBehavior::None {
            continue;
        }
        let radii = clip.radii().as_array();
        if radii.iter().any(|&r| r > 0.0) {
            if found.is_some() {
                return None; // More than 1 active rounded clip: fall back to ExternalComposite.
            }
            let r = clip.rect();
            found = Some(crate::scene::primitive::ExternalRoundedClip {
                rect: [
                    r.min.x * scale,
                    r.min.y * scale,
                    r.max.x * scale,
                    r.max.y * scale,
                ],
                radii: radii.map(|v| v * scale),
                hard_edge: clip.behavior() == ClipBehavior::HardEdge,
            });
        }
    }
    Some(found)
}

#[allow(clippy::too_many_arguments)]
fn plan_external_draw_for_format(
    id: impl Into<ExternalDrawId>,
    rect: Rect,
    clips: &[RoundedClip],
    viewport: &Viewport,
    eligible: bool,
    commit: bool,
    is_srgb: bool,
    self_clipped: bool,
) -> Option<ExternalDrawInvocation> {
    let id = id.into();
    match ExternalClipPlan::from_with_format(rect, clips, viewport, is_srgb) {
        ExternalClipPlan::Skip => None,
        ExternalClipPlan::Draw {
            scissor,
            mut apply_rounded_mask,
        } => {
            let mut rounded_clip = None;
            if self_clipped
                && apply_rounded_mask
                && let Some(single) = single_rounded_clip_phys(clips, viewport)
            {
                apply_rounded_mask = false;
                rounded_clip = single;
            }
            Some(ExternalDrawInvocation {
                id,
                context: ExternalDrawContext::new(rect, viewport.clone())
                    .with_rounded_clip(rounded_clip),
                mode: ExternalDrawMode::from_eligibility(eligible, commit),
                scissor,
                apply_rounded_mask,
                mask_slot: 0,
            })
        }
    }
}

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

fn scene_item_bounds(item: &crate::scene::SceneItem, viewport: &Viewport) -> ScissorRect {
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
struct BackdropDamageTracker {
    prev_item_bounds: HashMap<u64, ScissorRect>,
    prev_clear_bits: Option<[u64; 4]>,
    removed_rects: Vec<ScissorRect>,
    dirty_ids: hashbrown::HashSet<u64>,
    damage_below: Vec<(usize, ScissorRect)>,
    backdrop_indices: HashMap<u64, usize>,
    lens_by_scope: HashMap<u64, u64>,
}

impl BackdropDamageTracker {
    fn snapshot_delta(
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

    fn collect_damage_and_indices(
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

    fn is_crop_damaged(&self, full_invalidate: bool, filter_id: u64, crop: ScissorRect) -> bool {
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

    fn update_item_bounds(&mut self, items: &[crate::scene::SceneItem], viewport: &Viewport) {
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

    fn collect_lens_scopes(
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
    text_renderer: Option<TextRenderer>,
    text_run_cache: TextRunCache,
    text_atlas: Option<Rc<RefCell<WidgetTextAtlas>>>,
    prepared_atlas_revision: Option<u64>,
    prepared_raster_scale: Option<f32>,
    prepared_metrics_stamp: Option<u64>,
    text_scene_dirty: bool,
    text_instances_dirty: bool,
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
            text_renderer: None,
            text_run_cache: TextRunCache::new(),
            text_atlas: None,
            prepared_atlas_revision: None,
            prepared_raster_scale: None,
            prepared_metrics_stamp: None,
            text_scene_dirty: true,
            text_instances_dirty: false,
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

    pub(crate) fn init_text_renderer(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        bind_group: &wgpu::BindGroup,
    ) {
        self.text_renderer = Some(TextRenderer::new(
            device,
            format,
            bind_group_layout,
            bind_group,
        ));
    }

    pub(crate) fn init_text_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: harbor_text::FontBook,
    ) {
        let atlas = Rc::new(RefCell::new(WidgetTextAtlas::new(device, queue, fonts)));
        self.bind_text_atlas(device, format, atlas);
    }

    pub(crate) fn inherit_text_resources(
        &mut self,
        parent: &Self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) {
        let Some(atlas) = parent.text_atlas.as_ref().map(Rc::clone) else {
            return;
        };
        self.bind_text_atlas(device, format, atlas);
    }

    fn bind_text_atlas(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        atlas: Rc<RefCell<WidgetTextAtlas>>,
    ) {
        {
            let atlas_ref = atlas.borrow();
            self.init_text_renderer(
                device,
                format,
                atlas_ref.bind_group_layout(),
                atlas_ref.bind_group(),
            );
        }
        self.text_atlas = Some(atlas);
    }

    pub(crate) fn advance_width(&self, ch: char, scale: f32, fallback: f32) -> f32 {
        self.text_atlas
            .as_ref()
            .map(|atlas| atlas.borrow_mut().advance_width(ch, scale, fallback))
            .unwrap_or(fallback)
    }

    pub(crate) fn mark_text_scene_dirty(&mut self) {
        self.text_scene_dirty = true;
    }

    pub(crate) fn has_cached_text_run(&self, id: u64) -> bool {
        self.text_run_cache
            .get(crate::scene::primitive::TextRunId::new(id))
            .is_some()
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
        let Some(atlas) = self.text_atlas.as_ref().map(Rc::clone) else {
            return;
        };
        let norm_scale = crate::text::normalize_raster_scale(raster_scale);
        let current_revision = atlas.borrow().revision();
        if !self.text_scene_dirty
            && self.prepared_atlas_revision == Some(current_revision)
            && self.prepared_raster_scale == Some(norm_scale)
            && self.prepared_metrics_stamp == Some(metrics_stamp)
        {
            return;
        }
        let mut atlas = atlas.borrow_mut();
        let revision = atlas.ensure_scene_text(
            owner,
            scene_graph.items().iter().filter_map(|item| {
                item.primitive
                    .text_run()
                    .map(|(text, _, _, scale)| (text, scale))
            }),
            raster_scale,
            queue,
        );
        if self.prepared_atlas_revision != Some(revision)
            && let Some(renderer) = &mut self.text_renderer
        {
            renderer.set_bind_group(atlas.bind_group());
        }
        self.prepare_scaled_text_runs(
            scene_graph,
            metrics,
            revision,
            raster_scale,
            &|ch, text_scale| atlas.glyph(ch, raster_scale * text_scale).copied(),
        );
        self.text_scene_dirty = false;
        self.prepared_raster_scale = Some(norm_scale);
        self.prepared_metrics_stamp = Some(metrics_stamp);
    }

    pub(crate) fn release_text_owner(&mut self, owner: RuntimeId) {
        if let Some(atlas) = &self.text_atlas {
            atlas.borrow_mut().release_owner(owner);
        }
    }

    /// Replaces the shared UI `FontBook` on the widget atlas and invalidates cached
    /// text runs so the next prepare pass rebinds the new atlas and re-lays out runs.
    pub(crate) fn replace_text_fonts(&mut self, fonts: harbor_text::FontBook) {
        if let Some(atlas) = &self.text_atlas {
            atlas.borrow_mut().replace_fonts(fonts);
        }
        self.prepared_atlas_revision = None;
        self.prepared_raster_scale = None;
        self.prepared_metrics_stamp = None;
        self.text_scene_dirty = true;
        self.text_run_cache.clear();
        self.text_instances_dirty = true;
    }

    pub(crate) fn cached_text_run_count(&self) -> usize {
        self.text_run_cache.len()
    }

    #[cfg(test)]
    pub(crate) fn text_run_cache(&mut self) -> &mut TextRunCache {
        &mut self.text_run_cache
    }

    #[cfg(test)]
    pub(crate) fn text_instances_dirty(&self) -> bool {
        self.text_instances_dirty
    }

    #[cfg(test)]
    pub(crate) fn mark_text_instances_uploaded(&mut self) {
        self.text_instances_dirty = false;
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
        self.prepare_text_runs_at_scale(scene_graph, metrics, atlas_revision, 1.0, glyph_fn);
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
        self.prepare_scaled_text_runs(
            scene_graph,
            metrics,
            atlas_revision,
            raster_scale,
            &|ch, _| glyph_fn(ch),
        );
    }

    fn prepare_scaled_text_runs(
        &mut self,
        scene_graph: &SceneGraph,
        metrics: &TextMetrics,
        atlas_revision: u64,
        raster_scale: f32,
        glyph_fn: &dyn Fn(char, f32) -> Option<crate::text::AtlasGlyph>,
    ) {
        let revision_changed = self.prepared_atlas_revision != Some(atlas_revision);
        if revision_changed {
            self.text_run_cache.clear();
        }

        let mut changed = revision_changed;
        let mut live_ids = Vec::new();
        for item in scene_graph.items() {
            if let Some((text, _, _, text_scale)) = item.primitive.text_run() {
                let scaled_metrics = TextMetrics {
                    cell_width: metrics.cell_width * text_scale,
                    line_height: metrics.line_height * text_scale,
                    ascent: metrics.ascent * text_scale,
                    ..*metrics
                };
                let run_id = crate::scene::primitive::TextRunId::new(item.id);
                changed |= self.text_run_cache.upsert_at_scale(
                    run_id,
                    text,
                    &scaled_metrics,
                    raster_scale,
                    &|ch| glyph_fn(ch, text_scale),
                );
                live_ids.push(run_id);
            }
        }
        let previous_len = self.text_run_cache.len();
        self.text_run_cache.retain_live_ids(live_ids);
        changed |= self.text_run_cache.len() != previous_len;

        self.prepared_atlas_revision = Some(atlas_revision);
        self.text_instances_dirty |= changed;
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
        self.damage.prev_item_bounds.clear();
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
                && let Some(&lens_item_id) = self.damage.lens_by_scope.get(&scope_id)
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
        let text_delta_dirty = non_empty_delta.is_some_and(|delta| {
            delta
                .added
                .iter()
                .chain(delta.modified.iter())
                .any(|item| item.primitive.text_run().is_some())
                || self.text_renderer.as_ref().is_some_and(|tr| {
                    delta.removed.iter().any(|&id| tr.contains_item_id(id))
                        || delta
                            .modified
                            .iter()
                            .any(|item| tr.contains_item_id(item.id))
                })
        });
        if (text_delta_dirty || viewport_changed || self.text_instances_dirty)
            && let Some(ref mut tr) = self.text_renderer
        {
            tr.update(queue, scene.scene_graph, &self.text_run_cache, viewport);
            self.text_instances_dirty = false;
        }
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
                    if let Some(ref tr) = self.text_renderer {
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
                    if let Some(ref tr) = self.text_renderer
                        && let Some((start, end)) = tr.range_of(item.id)
                    {
                        deferred_texts.push((start, end, tr.bounds_of(item.id)));
                    }
                }
                primitive if primitive.is_backdrop() => {
                    quad_run.flush(renderer, pass);
                    if let Some(ref tr) = self.text_renderer {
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
                            if let Some(ref tr) = self.text_renderer {
                                flush_deferred_texts(tr, pass, &mut deferred_texts);
                            }
                        }
                        quad_run.extend(renderer, pass, order_idx);
                    } else {
                        quad_run.flush(renderer, pass);
                        if let Some(ref tr) = self.text_renderer {
                            flush_deferred_texts(tr, pass, &mut deferred_texts);
                        }
                    }
                }
            }
        }
        quad_run.flush(renderer, pass);
        if let Some(ref tr) = self.text_renderer {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoration::BorderRadius;
    use crate::layout::{Point, Size};

    fn clip(rect: Rect, radius: f32, behavior: ClipBehavior) -> RoundedClip {
        RoundedClip::new(rect, BorderRadius::all(radius).unwrap(), behavior).unwrap()
    }

    fn overlapping_hard_edge_clip(rect: Rect) -> [RoundedClip; 1] {
        [clip(
            Rect::from_min_size(
                Point::new(rect.min.x + 10.0, rect.min.y - 10.0),
                Size::new(20.0, rect.size().height + 20.0),
            ),
            4.0,
            ClipBehavior::HardEdge,
        )]
    }

    #[test]
    fn should_draw_without_mask_when_clips_are_empty() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 20.0), Size::new(100.0, 50.0));

        let plan = ExternalClipPlan::from(rect, &[], &viewport);

        match plan {
            ExternalClipPlan::Draw {
                scissor,
                apply_rounded_mask,
            } => {
                assert_eq!(scissor, (10, 20, 100, 50));
                assert!(!apply_rounded_mask);
            }
            ExternalClipPlan::Skip => panic!("drawable allocation must not skip"),
        }
    }

    #[test]
    fn should_ignore_none_clips_when_planning_external_mask() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));
        let clips = [clip(rect, 8.0, ClipBehavior::None)];

        let plan = ExternalClipPlan::from(rect, &clips, &viewport);

        match plan {
            ExternalClipPlan::Draw {
                apply_rounded_mask, ..
            } => assert!(!apply_rounded_mask),
            ExternalClipPlan::Skip => panic!("None clip must not skip a drawable allocation"),
        }
    }

    #[test]
    fn should_set_mask_when_hard_edge_or_anti_alias_clip_is_active() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));

        for behavior in [ClipBehavior::HardEdge, ClipBehavior::AntiAlias] {
            let clips = [clip(rect, 8.0, behavior)];
            match ExternalClipPlan::from(rect, &clips, &viewport) {
                ExternalClipPlan::Draw {
                    apply_rounded_mask, ..
                } => assert!(apply_rounded_mask),
                ExternalClipPlan::Skip => panic!("{behavior:?} clip must draw with a mask"),
            }
        }
    }

    #[test]
    fn should_skip_when_allocation_or_surface_is_empty() {
        let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));
        assert!(matches!(
            ExternalClipPlan::from(rect, &[], &Viewport::new(0, 256, 1.0)),
            ExternalClipPlan::Skip
        ));
        let empty = Rect::from_min_size(Point::ZERO, Size::ZERO);
        assert!(matches!(
            ExternalClipPlan::from(empty, &[], &Viewport::new(256, 256, 1.0)),
            ExternalClipPlan::Skip
        ));
    }

    #[test]
    fn should_skip_when_ancestor_clip_aabb_does_not_overlap_allocation() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
        let clips = [clip(
            Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
            4.0,
            ClipBehavior::HardEdge,
        )];

        assert!(matches!(
            ExternalClipPlan::from(rect, &clips, &viewport),
            ExternalClipPlan::Skip
        ));
    }

    #[test]
    fn should_intersect_scissor_with_overlapping_ancestor_clip_aabb() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = [clip(
            Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
            4.0,
            ClipBehavior::HardEdge,
        )];

        match ExternalClipPlan::from(rect, &clips, &viewport) {
            ExternalClipPlan::Draw {
                scissor,
                apply_rounded_mask,
            } => {
                assert_eq!(scissor, (20, 10, 20, 40));
                assert!(apply_rounded_mask);
            }
            ExternalClipPlan::Skip => panic!("overlapping clip AABB must remain drawable"),
        }
    }

    #[test]
    fn should_intersect_scissor_at_one_and_a_half_and_two_times_scale() {
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(20.0, 20.0));
        let clip_rect = Rect::from_min_size(Point::new(15.0, 0.0), Size::new(20.0, 40.0));
        let clips = [clip(clip_rect, 4.0, ClipBehavior::AntiAlias)];

        for (scale, expected) in [
            (2.0, (30, 20, 30, 40)),
            // Fractional clip edges round outward: 22.5 -> 22, 52.5 -> 53.
            (1.5, (22, 15, 23, 30)),
        ] {
            match ExternalClipPlan::from(rect, &clips, &Viewport::new(800, 600, scale)) {
                ExternalClipPlan::Draw { scissor, .. } => {
                    assert_eq!(scissor, expected, "scale={scale}");
                }
                ExternalClipPlan::Skip => panic!("{scale}x overlapping clip must remain drawable"),
            }
        }
    }

    #[test]
    fn should_draw_without_mask_when_none_clip_aabb_is_disjoint() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
        let clips = [clip(
            Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
            4.0,
            ClipBehavior::None,
        )];

        // Act
        let plan = ExternalClipPlan::from(rect, &clips, &viewport);

        // Assert
        match plan {
            ExternalClipPlan::Draw {
                scissor,
                apply_rounded_mask,
            } => {
                assert_eq!(scissor, (100, 100, 40, 40));
                assert!(!apply_rounded_mask);
            }
            ExternalClipPlan::Skip => panic!("None clip must not skip a drawable allocation"),
        }
    }

    #[test]
    fn should_keep_callback_id_and_geometry_when_rounded_clip_is_active() {
        // Arrange
        let viewport = Viewport::new(800, 600, 2.0);
        let rect = Rect::from_min_size(Point::new(10.0, 20.0), Size::new(40.0, 30.0));
        let clips = overlapping_hard_edge_clip(rect);
        let draw_id = 7;

        // Act
        let invocation = plan_external_draw(draw_id, rect, &clips, &viewport, true, false)
            .expect("overlapping rounded clip must remain drawable");

        // Assert
        assert_eq!(invocation.id, draw_id);
        assert_eq!(invocation.context.logical_rect, rect);
        assert_eq!(invocation.context.surface_size(), (800, 600));
        assert_eq!(invocation.context.scale_factor(), 2.0);
        assert!(invocation.apply_rounded_mask);
        assert_ne!(invocation.scissor, invocation.context.scissor_rect());
    }

    #[test]
    fn should_use_live_mode_when_eligible_and_rounded_clip_is_active() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = overlapping_hard_edge_clip(rect);

        // Act
        let invocation = plan_external_draw(1, rect, &clips, &viewport, true, false)
            .expect("overlapping rounded clip must remain drawable");

        // Assert
        assert_eq!(invocation.mode, ExternalDrawMode::Live);
    }

    #[test]
    fn should_use_retain_mode_when_ineligible_without_commit_and_rounded_clip_is_active() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = overlapping_hard_edge_clip(rect);

        // Act
        let invocation = plan_external_draw(1, rect, &clips, &viewport, false, false)
            .expect("overlapping rounded clip must remain drawable");

        // Assert
        assert_eq!(invocation.mode, ExternalDrawMode::Retain);
    }

    #[test]
    fn should_use_live_mode_when_commit_overrides_ineligible_and_rounded_clip_is_active() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = overlapping_hard_edge_clip(rect);

        // Act
        let invocation = plan_external_draw(1, rect, &clips, &viewport, false, true)
            .expect("overlapping rounded clip must remain drawable");

        // Assert
        assert_eq!(invocation.mode, ExternalDrawMode::Live);
    }

    #[test]
    fn should_omit_callback_when_clip_plan_skips() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
        let clips = [clip(
            Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
            4.0,
            ClipBehavior::HardEdge,
        )];

        // Act
        let invocation = plan_external_draw(1, rect, &clips, &viewport, true, false);

        // Assert
        assert!(invocation.is_none());
    }

    #[test]
    fn should_intersect_scissor_when_two_ancestor_clips_overlap() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = [
            clip(
                Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
                4.0,
                ClipBehavior::HardEdge,
            ),
            clip(
                Rect::from_min_size(Point::new(0.0, 20.0), Size::new(80.0, 20.0)),
                4.0,
                ClipBehavior::AntiAlias,
            ),
        ];

        // Act
        let plan = ExternalClipPlan::from(rect, &clips, &viewport);

        // Assert
        match plan {
            ExternalClipPlan::Draw {
                scissor,
                apply_rounded_mask,
            } => {
                assert_eq!(scissor, (20, 20, 20, 20));
                assert!(apply_rounded_mask);
            }
            ExternalClipPlan::Skip => panic!("nested overlapping clips must remain drawable"),
        }
    }

    #[test]
    fn non_srgb_interior_external_skips_rounded_mask_when_outside_corners() {
        let viewport = Viewport::new(800, 600, 1.0);
        let rounded_outer = [clip(
            Rect::from_min_size(Point::new(0.0, 0.0), Size::new(800.0, 600.0)),
            8.0,
            ClipBehavior::AntiAlias,
        )];
        let interior = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(200.0, 200.0));
        match ExternalClipPlan::from_with_format(interior, &rounded_outer, &viewport, false) {
            ExternalClipPlan::Draw {
                apply_rounded_mask, ..
            } => assert!(!apply_rounded_mask),
            ExternalClipPlan::Skip => panic!("interior rect must draw"),
        }
        // Corner-overlapping child still requires the mask.
        let corner = Rect::from_min_size(Point::new(0.0, 0.0), Size::new(200.0, 200.0));
        match ExternalClipPlan::from_with_format(corner, &rounded_outer, &viewport, false) {
            ExternalClipPlan::Draw {
                apply_rounded_mask, ..
            } => assert!(apply_rounded_mask),
            ExternalClipPlan::Skip => panic!("corner rect must draw"),
        }
        // sRGB surfaces retain the mask for premultiplied-alpha interior adjustment.
        match ExternalClipPlan::from_with_format(interior, &rounded_outer, &viewport, true) {
            ExternalClipPlan::Draw {
                apply_rounded_mask, ..
            } => assert!(apply_rounded_mask),
            ExternalClipPlan::Skip => panic!("sRGB interior rect must draw"),
        }
    }

    #[test]
    fn should_intersect_only_active_clips_when_none_clip_is_mixed_in() {
        // Arrange
        let viewport = Viewport::new(800, 600, 1.0);
        let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
        let clips = [
            clip(
                Rect::from_min_size(Point::ZERO, Size::new(5.0, 5.0)),
                1.0,
                ClipBehavior::None,
            ),
            clip(
                Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
                4.0,
                ClipBehavior::HardEdge,
            ),
        ];

        // Act
        let plan = ExternalClipPlan::from(rect, &clips, &viewport);

        // Assert
        match plan {
            ExternalClipPlan::Draw {
                scissor,
                apply_rounded_mask,
            } => {
                assert_eq!(scissor, (20, 10, 20, 40));
                assert!(apply_rounded_mask);
            }
            ExternalClipPlan::Skip => {
                panic!("disjoint None clip must not skip an overlapping HardEdge clip")
            }
        }
    }

    #[test]
    fn scene_item_bounds_accounts_for_visual_transform_on_quad_text_and_glass() {
        let viewport = Viewport::new(400, 400, 1.0);
        let base_rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 20.0));
        let tf = crate::scene::VisualTransform::new(
            Point::new(120.0, 110.0), // center of base_rect
            1.5,
            2.0,
            10.0,
            -5.0,
        )
        .unwrap();

        let quad_item = crate::scene::SceneItem {
            id: 1,
            primitive: Primitive::quad(base_rect, crate::scene::primitive::Color::RED, 0.0),
            clips: Vec::new(),
            paint_order: 0,
            transform: tf,
            lens_capture: None,
        };
        // Scaled width=60 (120-30..120+30) + dx=10 => x=100..160;
        // Scaled height=40 (110-20..110+20) + dy=-5 => y=85..125.
        assert_eq!(scene_item_bounds(&quad_item, &viewport), (100, 85, 60, 40));

        let glass_untransformed = crate::scene::SceneItem {
            id: 2,
            primitive: Primitive::glass(
                base_rect,
                [8.0; 4],
                crate::glass::GlassSpec::regular(true),
            ),
            clips: Vec::new(),
            paint_order: 1,
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
        };
        let glass_transformed = crate::scene::SceneItem {
            transform: tf,
            ..glass_untransformed.clone()
        };
        let b_id = scene_item_bounds(&glass_untransformed, &viewport);
        let b_tf = scene_item_bounds(&glass_transformed, &viewport);
        assert!(
            b_tf.width > b_id.width && b_tf.height > b_id.height,
            "scaled glass damage bounds must expand beyond identity bounds: id={b_id:?}, tf={b_tf:?}"
        );
    }
}
