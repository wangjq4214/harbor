use crate::renderer::Viewport;
use crate::renderer::text_renderer::TextRenderer;
use crate::renderer::widget_text_atlas::WidgetTextAtlas;
use crate::scene::{SceneDelta, SceneGraph};
use crate::signal::RuntimeId;
#[cfg(test)]
use crate::text::GlyphFn;
use crate::text::{TextMetrics, TextRunCache};
use std::cell::RefCell;
use std::rc::Rc;

/// Owns UI text atlas, run cache, and text renderer state for [`super::FrameEncoder`].
pub(super) struct TextEncodeResources {
    #[cfg(test)]
    pub(super) text_renderer: Option<TextRenderer>,
    #[cfg(not(test))]
    text_renderer: Option<TextRenderer>,
    text_run_cache: TextRunCache,
    #[cfg(test)]
    pub(super) text_atlas: Option<Rc<RefCell<WidgetTextAtlas>>>,
    #[cfg(not(test))]
    text_atlas: Option<Rc<RefCell<WidgetTextAtlas>>>,
    #[cfg(test)]
    pub(super) prepared_atlas_revision: Option<u64>,
    #[cfg(not(test))]
    prepared_atlas_revision: Option<u64>,
    #[cfg(test)]
    pub(super) prepared_raster_scale: Option<f32>,
    #[cfg(not(test))]
    prepared_raster_scale: Option<f32>,
    prepared_metrics_stamp: Option<u64>,
    #[cfg(test)]
    pub(super) text_scene_dirty: bool,
    #[cfg(not(test))]
    text_scene_dirty: bool,
    text_instances_dirty: bool,
}

impl TextEncodeResources {
    pub(super) fn new() -> Self {
        Self {
            text_renderer: None,
            text_run_cache: TextRunCache::new(),
            text_atlas: None,
            prepared_atlas_revision: None,
            prepared_raster_scale: None,
            prepared_metrics_stamp: None,
            text_scene_dirty: true,
            text_instances_dirty: false,
        }
    }

    pub(super) fn renderer(&self) -> Option<&TextRenderer> {
        self.text_renderer.as_ref()
    }

    pub(super) fn init_text_renderer(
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

    pub(super) fn init_text_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: harbor_text::FontBook,
    ) {
        let atlas = Rc::new(RefCell::new(WidgetTextAtlas::new(device, queue, fonts)));
        self.bind_text_atlas(device, format, atlas);
    }

    pub(super) fn inherit_text_resources(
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

    pub(super) fn advance_width(&self, ch: char, scale: f32, fallback: f32) -> f32 {
        self.text_atlas
            .as_ref()
            .map(|atlas| atlas.borrow_mut().advance_width(ch, scale, fallback))
            .unwrap_or(fallback)
    }

    pub(super) fn mark_text_scene_dirty(&mut self) {
        self.text_scene_dirty = true;
    }

    pub(super) fn has_cached_text_run(&self, id: u64) -> bool {
        self.text_run_cache
            .get(crate::scene::primitive::TextRunId::new(id))
            .is_some()
    }

    pub(super) fn prepare_text(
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

    pub(super) fn release_text_owner(&mut self, owner: RuntimeId) {
        if let Some(atlas) = &self.text_atlas {
            atlas.borrow_mut().release_owner(owner);
        }
    }

    /// Replaces the shared UI `FontBook` on the widget atlas and invalidates cached
    /// text runs so the next prepare pass rebinds the new atlas and re-lays out runs.
    pub(super) fn replace_text_fonts(&mut self, fonts: harbor_text::FontBook) {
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

    pub(super) fn cached_text_run_count(&self) -> usize {
        self.text_run_cache.len()
    }

    pub(super) fn update_if_dirty(
        &mut self,
        queue: &wgpu::Queue,
        scene_graph: &SceneGraph,
        viewport: &Viewport,
        non_empty_delta: Option<&SceneDelta>,
        viewport_changed: bool,
    ) {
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
            tr.update(queue, scene_graph, &self.text_run_cache, viewport);
            self.text_instances_dirty = false;
        }
    }

    #[cfg(test)]
    pub(super) fn text_run_cache(&mut self) -> &mut TextRunCache {
        &mut self.text_run_cache
    }

    #[cfg(test)]
    pub(super) fn text_instances_dirty(&self) -> bool {
        self.text_instances_dirty
    }

    #[cfg(test)]
    pub(super) fn mark_text_instances_uploaded(&mut self) {
        self.text_instances_dirty = false;
    }

    #[cfg(test)]
    pub(super) fn prepare_text_runs(
        &mut self,
        scene_graph: &SceneGraph,
        metrics: &TextMetrics,
        atlas_revision: u64,
        glyph_fn: &GlyphFn<'_>,
    ) {
        self.prepare_text_runs_at_scale(scene_graph, metrics, atlas_revision, 1.0, glyph_fn);
    }

    #[cfg(test)]
    pub(super) fn prepare_text_runs_at_scale(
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
}
