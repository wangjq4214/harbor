mod clip_mask;

use self::clip_mask::ClipMaskResources;
use crate::layout::Rect;
use crate::renderer::{ClipBuffer, GPU_CLIP_WGSL, GpuClip, Viewport, finite_difference};
#[cfg(test)]
use crate::scene::clip::RoundedClip;
use crate::scene::primitive::Primitive;
use crate::scene::{SceneDelta, SceneItem};
use bytemuck::Zeroable;
use std::borrow::Cow;
use wgpu::util::DeviceExt;

const QUAD_SHADER: &str = include_str!("quad.wgsl");

/// Storage layout matches GradientPaint in WGSL (all members 16-byte aligned).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct GradientPaint {
    endpoints: [f32; 4],
    colors: [[f32; 4]; 8],
    offsets: [[f32; 4]; 2],
    meta: [u32; 4],
}

impl GradientPaint {
    fn for_primitive(primitive: &Primitive) -> Self {
        let mut data = Self::zeroed();
        let paint = match primitive {
            Primitive::Quad { paint, .. } | Primitive::Border { paint, .. } => paint,
            _ => return data,
        };
        if let crate::Paint::LinearGradient(gradient) = paint {
            data.endpoints = [
                gradient.start().x,
                gradient.start().y,
                gradient.end().x,
                gradient.end().y,
            ];
            for (i, stop) in gradient.stops().iter().enumerate() {
                let c = stop.color();
                data.colors[i] = [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
                data.offsets[i / 4][i % 4] = stop.offset();
            }
            data.meta[0] = gradient.stops().len() as u32;
        }
        data
    }
}

/// Compact storage-backed quad instance (`144 B` vs `208 B` prior).
/// Read from `@group(0) @binding(1)` via a 4-byte per-instance `slot: u32`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    color: [f32; 4],
    /// Corner order is top-left, top-right, bottom-right, bottom-left.
    radii: [f32; 4],
    shape_rect: [f32; 4],
    occluder_rect: [f32; 4],
    occluder_radii: [f32; 4],
    logical_geom: [f32; 4],
    params: [f32; 2],
    mode: u32,
    clip_index: u32,
    paint_slot: u32,
    _pad: [u32; 3],
}

const MODE_SOLID: u32 = 0;
const MODE_SHADOW: u32 = 1;
const MODE_LINEAR_GRADIENT: u32 = 1 << 16;
const INITIAL_INSTANCE_CAPACITY: u32 = 256;
const INITIAL_PAINT_CAPACITY: u32 = 8;

struct QuadSpec {
    rect: Rect,
    shape_rect: Rect,
    occluder_rect: Rect,
    color: crate::scene::primitive::Color,
    radii: [f32; 4],
    occluder_radii: [f32; 4],
    border_width: f32,
    blur_radius: f32,
    mode: u32,
}

impl QuadSpec {
    fn from_rect(
        rect: Rect,
        color: crate::scene::primitive::Color,
        radii: [f32; 4],
        border_width: f32,
        mode: u32,
    ) -> Self {
        Self {
            rect,
            shape_rect: rect,
            occluder_rect: rect,
            color,
            radii,
            occluder_radii: [0.0; 4],
            border_width,
            blur_radius: 0.0,
            mode,
        }
    }
}

/// Retained instanced renderer for quads, borders, shadows, paints and icons.
///
/// Prefer [crate::runtime::Runtime] for ordinary scenes: it coordinates text,
/// external draws and backdrop filters as well as quad paint order.
/// Independent consumers use [Self::update] and [Self::encode_ordered].
/// A stable internal GPU slot is not a paint-order index.
///
/// Storage lookup and range drawing are deliberately not public:
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn lookup(renderer: &QuadRenderer) { renderer.slot_of(1); }
/// ```
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn range<'a>(renderer: &'a QuadRenderer, pass: &mut wgpu::RenderPass<'a>) {
///     renderer.encode_range(pass, 0, 1);
/// }
/// ```
/// The old unordered entry is unavailable:
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn unordered<'a>(renderer: &'a QuadRenderer, pass: &mut wgpu::RenderPass<'a>) {
///     renderer.encode(pass);
/// }
/// ```
pub struct QuadRenderer {
    pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
    bind_group_layout: wgpu::BindGroupLayout,
    paint_buffer: wgpu::Buffer,
    paint_capacity: u32,
    next_paint_slot: u32,
    free_paint_slots: Vec<u32>,
    clip_buffer: ClipBuffer,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    identity_order_buffer: wgpu::Buffer,
    paint_order_buffer: wgpu::Buffer,
    paint_order_capacity: u32,
    paint_order_staging: Vec<u32>,
    paint_order_prev: Vec<u32>,
    paint_order_staging_ids: Vec<u64>,
    paint_order_prev_ids: Vec<u64>,
    paint_order_index: hashbrown::HashMap<u64, u32>,
    device: wgpu::Device,
    instance_buffer: wgpu::Buffer,
    cpu_instances: Vec<QuadInstance>,
    clip_mask: Option<ClipMaskResources>,
    instance_count: u32,
    instance_capacity: u32,
    free_slots: Vec<u32>,
    slot_meta: Vec<(u32, u32)>, // (clip_index, paint_slot)
    id_to_slot: std::collections::BTreeMap<u64, u32>,
}

impl QuadRenderer {
    /// Test-only handle snapshots prove retention, not just stable scene IDs.
    #[cfg(test)]
    pub(crate) fn resource_handles(
        &self,
    ) -> (
        wgpu::RenderPipeline,
        [wgpu::Buffer; 4],
        Option<(wgpu::RenderPipeline, wgpu::Buffer)>,
    ) {
        (
            self.pipeline.clone(),
            [
                self.vertex_buffer.clone(),
                self.index_buffer.clone(),
                self.instance_buffer.clone(),
                self.paint_buffer.clone(),
            ],
            self.clip_mask
                .as_ref()
                .map(|cm| (cm.pipeline.clone(), cm.instance_buffer.clone())),
        )
    }

    fn create_paint_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget-retained-gradient-paints"),
            size: capacity as u64 * std::mem::size_of::<GradientPaint>() as u64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }

    fn create_order_buffer(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u32,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(capacity.max(1)) * std::mem::size_of::<u32>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_identity_order_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        let slots: Vec<u32> = (0..capacity.max(1)).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("widget-quad-identity-order"),
            contents: bytemuck::cast_slice(&slots),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &'static str,
        paint_buffer: &wgpu::Buffer,
        instance_buffer: &wgpu::Buffer,
        clip_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: paint_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: instance_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: clip_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn create_instance_buffer(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u32,
        extra_usage: wgpu::BufferUsages,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: capacity as u64 * std::mem::size_of::<QuadInstance>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra_usage,
            mapped_at_creation: false,
        })
    }

    fn create_quad_pipeline(
        device: &wgpu::Device,
        label: &'static str,
        pipeline_layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        blend: wgpu::BlendState,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(Self::vertex_buffer_layout()),
                    Some(Self::instance_buffer_layout()),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    const VERTEX_ATTRS: [wgpu::VertexAttribute; 1] = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    }];

    const SLOT_ATTRS: [wgpu::VertexAttribute; 1] = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32,
        offset: 0,
        shader_location: 1,
    }];

    fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: 2 * std::mem::size_of::<f32>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::VERTEX_ATTRS,
        }
    }

    fn instance_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<u32>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::SLOT_ATTRS,
        }
    }

    fn create_shader(device: &wgpu::Device, is_srgb: bool) -> wgpu::ShaderModule {
        let srgb_const = if is_srgb {
            "const TARGET_IS_SRGB: bool = true;"
        } else {
            "const TARGET_IS_SRGB: bool = false;"
        };
        let shader_source = format!(
            "{srgb_const}\n{}\n{GPU_CLIP_WGSL}\n{QUAD_SHADER}",
            super::ROUNDED_CLIP_WGSL
        );
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("widget-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(shader_source)),
        })
    }

    fn create_pipeline_layout(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("widget-quad-layout"),
            bind_group_layouts: &[Some(bind_group_layout)],
            immediate_size: 0,
        })
    }

    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let (vertex_buffer, index_buffer) =
            crate::renderer::create_unit_quad_buffers(device, "widget-quad");
        let instance_capacity = INITIAL_INSTANCE_CAPACITY;
        let instance_buffer = Self::create_instance_buffer(
            device,
            "widget-quad-instance",
            instance_capacity,
            wgpu::BufferUsages::COPY_SRC,
        );
        let identity_order_buffer = Self::create_identity_order_buffer(device, instance_capacity);
        let paint_order_buffer =
            Self::create_order_buffer(device, "widget-quad-paint-order", instance_capacity);
        let shader = Self::create_shader(device, format.is_srgb());
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widget-quad-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GradientPaint>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<QuadInstance>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GpuClip>() as u64
                        ),
                    },
                    count: None,
                },
            ],
        });
        let paint_capacity = INITIAL_PAINT_CAPACITY;
        let paint_buffer = Self::create_paint_buffer(device, paint_capacity);
        let clip_buffer = ClipBuffer::new(device, "widget-quad-clips");
        let bind_group = Self::create_bind_group(
            device,
            &bind_group_layout,
            "widget-quad-bind-group",
            &paint_buffer,
            &instance_buffer,
            clip_buffer.buffer(),
        );
        let pipeline_layout = Self::create_pipeline_layout(device, &bind_group_layout);
        let pipeline = Self::create_quad_pipeline(
            device,
            "widget-quad-pipeline",
            &pipeline_layout,
            &shader,
            format,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        Self {
            pipeline,
            target_format: format,
            bind_group_layout,
            paint_buffer,
            paint_capacity,
            next_paint_slot: 1, // Slot 0 is always zeroed solid default.
            free_paint_slots: Vec::new(),
            clip_buffer,
            bind_group,
            vertex_buffer,
            index_buffer,
            identity_order_buffer,
            paint_order_buffer,
            paint_order_capacity: instance_capacity,
            paint_order_staging: Vec::new(),
            paint_order_prev: Vec::new(),
            paint_order_staging_ids: Vec::new(),
            paint_order_prev_ids: Vec::new(),
            paint_order_index: hashbrown::HashMap::new(),
            device: device.clone(),
            instance_buffer,
            cpu_instances: Vec::new(),
            clip_mask: None,
            instance_count: 0,
            instance_capacity,
            free_slots: Vec::new(),
            slot_meta: Vec::new(),
            id_to_slot: std::collections::BTreeMap::new(),
        }
    }

    fn rebuild_bind_group(&mut self) {
        self.bind_group = Self::create_bind_group(
            &self.device,
            &self.bind_group_layout,
            "widget-quad-bind-group",
            &self.paint_buffer,
            &self.instance_buffer,
            self.clip_buffer.buffer(),
        );
        self.rebuild_clip_mask_bind_group();
    }

    pub fn update(&mut self, queue: &wgpu::Queue, delta: &SceneDelta, viewport: &Viewport) {
        for &id in &delta.removed {
            self.free_slot(queue, id);
        }
        for item in &delta.added {
            let Some((instance, paint)) = self.item_to_instance(item, viewport) else {
                continue;
            };
            let Some(slot) = self.allocate_slot(queue) else {
                continue;
            };
            self.id_to_slot.insert(item.id, slot);
            self.write_item_to_slot(queue, slot, None, item, instance, paint);
        }
        for item in &delta.modified {
            if let Some((instance, paint)) = self.item_to_instance(item, viewport) {
                let existing = self.id_to_slot.get(&item.id).copied();
                let slot = match existing {
                    Some(slot) => slot,
                    None => match self.allocate_slot(queue) {
                        Some(slot) => {
                            self.id_to_slot.insert(item.id, slot);
                            slot
                        }
                        None => continue,
                    },
                };
                let old_meta =
                    existing.map(|s| self.slot_meta.get(s as usize).copied().unwrap_or((0, 0)));
                self.write_item_to_slot(queue, slot, old_meta, item, instance, paint);
            } else {
                self.free_slot(queue, item.id);
            }
        }
    }

    fn write_item_to_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: u32,
        old_meta: Option<(u32, u32)>,
        item: &SceneItem,
        mut instance: QuadInstance,
        paint: GradientPaint,
    ) {
        let old_paint = if let Some((old_clip, old_paint)) = old_meta {
            self.clip_buffer.release_retained(old_clip);
            old_paint
        } else {
            0
        };
        let (clip_index, clip_recreated) = self.clip_buffer.intern_retained(
            &self.device,
            queue,
            "widget-quad-clips",
            GpuClip::from_clips(&item.clips),
        );
        let paint_slot = if instance.mode == MODE_LINEAR_GRADIENT {
            let ps = if old_paint != 0 {
                old_paint
            } else {
                self.allocate_paint_slot(queue)
            };
            self.write_paint(queue, ps, &paint);
            ps
        } else {
            self.release_paint_slot(old_paint);
            0
        };
        if clip_recreated {
            self.rebuild_bind_group();
        }
        instance.clip_index = clip_index;
        instance.paint_slot = paint_slot;
        self.set_slot_meta(slot, (clip_index, paint_slot));
        self.write_instance(queue, slot, instance);
    }

    /// Re-uploads retained instances when viewport conversion changes without
    /// changing renderer-neutral scene primitives.
    pub fn refresh_viewport(
        &mut self,
        queue: &wgpu::Queue,
        items: &[SceneItem],
        viewport: &Viewport,
    ) {
        let mut max_written = 0usize;
        for item in items {
            if let Some(slot) = self.id_to_slot.get(&item.id).copied()
                && let Some((mut instance, _)) = self.item_to_instance(item, viewport)
            {
                let (clip_index, paint_slot) =
                    self.slot_meta.get(slot as usize).copied().unwrap_or((0, 0));
                instance.clip_index = clip_index;
                instance.paint_slot = paint_slot;
                let idx = slot as usize;
                if idx >= self.cpu_instances.len() {
                    self.cpu_instances.resize(idx + 1, QuadInstance::zeroed());
                }
                self.cpu_instances[idx] = instance;
                max_written = max_written.max(idx + 1);
            }
        }
        if max_written > 0 {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.cpu_instances[..max_written]),
            );
        }
    }

    /// Rebuilds the dense 4-byte-per-instance paint-order indirection buffer so
    /// contiguous runs of quad primitives batch into 1 draw call regardless of
    /// `free_slots` fragmentation.
    pub(crate) fn sync_paint_order(&mut self, queue: &wgpu::Queue, items: &[SceneItem]) {
        self.paint_order_staging.clear();
        self.paint_order_staging_ids.clear();
        for item in items {
            if let Some(&slot) = self.id_to_slot.get(&item.id) {
                self.paint_order_staging.push(slot);
                self.paint_order_staging_ids.push(item.id);
            }
        }
        let needed = self.paint_order_staging.len() as u32;
        let mut grew = false;
        if needed > self.paint_order_capacity {
            let new_cap = self.paint_order_capacity.saturating_mul(2).max(needed);
            self.paint_order_buffer =
                Self::create_order_buffer(&self.device, "widget-quad-paint-order", new_cap);
            self.paint_order_capacity = new_cap;
            grew = true;
        }
        let slots_changed = grew || self.paint_order_staging != self.paint_order_prev;
        let ids_changed = self.paint_order_staging_ids != self.paint_order_prev_ids;
        if !slots_changed && !ids_changed {
            return;
        }
        if ids_changed || slots_changed {
            self.paint_order_index.clear();
            for (order_idx, &id) in self.paint_order_staging_ids.iter().enumerate() {
                self.paint_order_index.insert(id, order_idx as u32);
            }
            self.paint_order_prev_ids.clear();
            self.paint_order_prev_ids
                .extend_from_slice(&self.paint_order_staging_ids);
        }
        if slots_changed {
            self.paint_order_prev.clear();
            self.paint_order_prev
                .extend_from_slice(&self.paint_order_staging);
            if !self.paint_order_staging.is_empty() {
                queue.write_buffer(
                    &self.paint_order_buffer,
                    0,
                    bytemuck::cast_slice(&self.paint_order_staging),
                );
            }
        }
    }

    pub(crate) fn paint_order_of(&self, id: u64) -> Option<u32> {
        self.paint_order_index.get(&id).copied()
    }

    pub(crate) fn encode_paint_order_range<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        count: u32,
    ) {
        let len = self.paint_order_staging.len() as u32;
        if count == 0 || start >= len {
            return;
        }
        let end = start.saturating_add(count).min(len);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.paint_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, start..end);
    }

    /// Draws retained items in the supplied back-to-front scene paint order.
    pub fn encode_ordered<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        paint_order: impl IntoIterator<Item = u64>,
    ) {
        let mut run = QuadRun::new();
        for id in paint_order {
            if let Some(slot) = self.slot_of(id) {
                run.extend(self, pass, slot);
            } else {
                run.flush(self, pass);
            }
        }
        run.flush(self, pass);
    }

    pub(crate) fn encode_range<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        count: u32,
    ) {
        let capacity = self.instance_count.min(self.instance_capacity);
        if count != 0 && start < capacity {
            self.encode_impl(pass, start, count.min(capacity - start));
        }
    }

    fn encode_impl<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32) {
        let end = start.saturating_add(count).min(self.instance_capacity);
        if start >= end {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.identity_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, start..end);
    }

    fn build_instance(spec: &QuadSpec, viewport: &Viewport) -> QuadInstance {
        let size = spec.rect.size();
        let shape_size = spec.shape_rect.size();
        QuadInstance {
            rect: viewport.dp_rect_to_ndc(&spec.rect),
            color: spec.color.to_array(),
            radii: spec.radii,
            shape_rect: [
                finite_difference(spec.shape_rect.min.x, spec.rect.min.x),
                finite_difference(spec.shape_rect.min.y, spec.rect.min.y),
                shape_size.width,
                shape_size.height,
            ],
            occluder_rect: [
                finite_difference(spec.occluder_rect.min.x, spec.rect.min.x),
                finite_difference(spec.occluder_rect.min.y, spec.rect.min.y),
                finite_difference(spec.occluder_rect.max.x, spec.occluder_rect.min.x),
                finite_difference(spec.occluder_rect.max.y, spec.occluder_rect.min.y),
            ],
            occluder_radii: spec.occluder_radii,
            logical_geom: [spec.rect.min.x, spec.rect.min.y, size.width, size.height],
            params: [spec.border_width, spec.blur_radius],
            mode: spec.mode,
            clip_index: 0,
            paint_slot: 0,
            _pad: [0; 3],
        }
    }

    fn item_to_instance(
        &self,
        item: &SceneItem,
        viewport: &Viewport,
    ) -> Option<(QuadInstance, GradientPaint)> {
        let paint_mode = |paint: &crate::Paint| {
            if matches!(paint, crate::Paint::LinearGradient(_)) {
                MODE_LINEAR_GRADIENT
            } else {
                MODE_SOLID
            }
        };
        let t = item.transform;
        let is_identity = t.is_identity();
        let spec = match &item.primitive {
            Primitive::Icon { icon, rect, color } => {
                let rect = if is_identity {
                    *rect
                } else {
                    t.transform_rect(*rect)
                };
                QuadSpec::from_rect(rect, *color, [0.0; 4], 0.0, icon.render_mode())
            }
            Primitive::Quad {
                rect,
                paint,
                corner_radii,
            } => {
                let (rect, radii) = if is_identity {
                    (*rect, *corner_radii)
                } else {
                    (t.transform_rect(*rect), t.transform_radii(*corner_radii))
                };
                QuadSpec::from_rect(rect, paint.first_color(), radii, 0.0, paint_mode(paint))
            }
            Primitive::Border {
                rect,
                width,
                paint,
                corner_radii,
            } => {
                let (rect, radii, width) = if is_identity {
                    (*rect, *corner_radii, *width)
                } else {
                    (
                        t.transform_rect(*rect),
                        t.transform_radii(*corner_radii),
                        *width * t.min_scale(),
                    )
                };
                QuadSpec::from_rect(rect, paint.first_color(), radii, width, paint_mode(paint))
            }
            Primitive::OuterShadow {
                rect,
                shape_rect,
                occluder_rect,
                color,
                corner_radii,
                occluder_radii,
                blur_radius,
            } => {
                if is_identity {
                    QuadSpec {
                        rect: *rect,
                        shape_rect: *shape_rect,
                        occluder_rect: *occluder_rect,
                        color: *color,
                        radii: *corner_radii,
                        occluder_radii: *occluder_radii,
                        border_width: 0.0,
                        blur_radius: *blur_radius,
                        mode: MODE_SHADOW,
                    }
                } else {
                    QuadSpec {
                        rect: t.transform_rect(*rect),
                        shape_rect: t.transform_rect(*shape_rect),
                        occluder_rect: t.transform_rect(*occluder_rect),
                        color: *color,
                        radii: t.transform_radii(*corner_radii),
                        occluder_radii: t.transform_radii(*occluder_radii),
                        border_width: 0.0,
                        blur_radius: *blur_radius * t.min_scale(),
                        mode: MODE_SHADOW,
                    }
                }
            }
            _ => return None,
        };
        Some((
            Self::build_instance(&spec, viewport),
            GradientPaint::for_primitive(&item.primitive),
        ))
    }

    fn set_slot_meta(&mut self, slot: u32, meta: (u32, u32)) {
        let idx = slot as usize;
        if idx >= self.slot_meta.len() {
            self.slot_meta.resize(idx + 1, (0, 0));
        }
        self.slot_meta[idx] = meta;
    }

    fn allocate_paint_slot(&mut self, queue: &wgpu::Queue) -> u32 {
        if let Some(slot) = self.free_paint_slots.pop() {
            return slot;
        }
        if self.next_paint_slot >= self.paint_capacity {
            let new_capacity = self
                .paint_capacity
                .saturating_mul(2)
                .max(self.next_paint_slot + 1);
            let new_paints = Self::create_paint_buffer(&self.device, new_capacity);
            crate::renderer::grow_storage_buffer(
                &self.device,
                queue,
                &self.paint_buffer,
                &new_paints,
                self.paint_capacity as u64 * std::mem::size_of::<GradientPaint>() as u64,
                "widget-quad-paint-grow",
            );
            self.paint_buffer = new_paints;
            self.paint_capacity = new_capacity;
            self.rebuild_bind_group();
        }
        let slot = self.next_paint_slot;
        self.next_paint_slot += 1;
        slot
    }

    fn release_paint_slot(&mut self, slot: u32) {
        if slot != 0 {
            self.free_paint_slots.push(slot);
        }
    }

    fn write_paint(&self, queue: &wgpu::Queue, paint_slot: u32, paint: &GradientPaint) {
        queue.write_buffer(
            &self.paint_buffer,
            paint_slot as u64 * std::mem::size_of::<GradientPaint>() as u64,
            bytemuck::bytes_of(paint),
        );
    }

    fn write_instance(&mut self, queue: &wgpu::Queue, slot: u32, instance: QuadInstance) {
        let idx = slot as usize;
        if idx >= self.cpu_instances.len() {
            self.cpu_instances.resize(idx + 1, QuadInstance::zeroed());
        }
        self.cpu_instances[idx] = instance;
        queue.write_buffer(
            &self.instance_buffer,
            slot as u64 * std::mem::size_of::<QuadInstance>() as u64,
            bytemuck::bytes_of(&instance),
        );
    }

    pub(crate) fn slot_of(&self, id: u64) -> Option<u32> {
        self.id_to_slot.get(&id).copied()
    }

    fn free_slot(&mut self, queue: &wgpu::Queue, id: u64) {
        if let Some(slot) = self.id_to_slot.remove(&id) {
            if let Some(&(clip_idx, paint_slot)) = self.slot_meta.get(slot as usize) {
                self.clip_buffer.release_retained(clip_idx);
                self.release_paint_slot(paint_slot);
                self.slot_meta[slot as usize] = (0, 0);
            }
            self.free_slots.push(slot);
            if let Some(entry) = self.cpu_instances.get_mut(slot as usize) {
                *entry = QuadInstance::zeroed();
            }
            queue.write_buffer(
                &self.instance_buffer,
                slot as u64 * std::mem::size_of::<QuadInstance>() as u64,
                bytemuck::bytes_of(&QuadInstance::zeroed()),
            );
        }
    }

    fn allocate_slot(&mut self, queue: &wgpu::Queue) -> Option<u32> {
        if let Some(slot) = self.free_slots.pop() {
            return Some(slot);
        }
        if self.instance_count == self.instance_capacity {
            self.grow_instance_buffer(queue, self.instance_count.checked_add(1)?);
        }
        let slot = self.instance_count;
        self.instance_count += 1;
        Some(slot)
    }

    fn grow_instance_buffer(&mut self, queue: &wgpu::Queue, required_capacity: u32) {
        debug_assert!(required_capacity > self.instance_capacity);
        let new_capacity = self
            .instance_capacity
            .saturating_mul(2)
            .max(required_capacity);
        assert!(new_capacity > self.instance_capacity);

        let new_buffer = Self::create_instance_buffer(
            &self.device,
            "widget-quad-instance-grown",
            new_capacity,
            wgpu::BufferUsages::COPY_SRC,
        );
        crate::renderer::grow_storage_buffer(
            &self.device,
            queue,
            &self.instance_buffer,
            &new_buffer,
            self.instance_capacity as u64 * std::mem::size_of::<QuadInstance>() as u64,
            "widget-quad-instance-grow",
        );
        self.instance_buffer = new_buffer;
        let identity_capacity = self
            .clip_mask
            .as_ref()
            .map_or(new_capacity, |cm| new_capacity.max(cm.capacity));
        self.identity_order_buffer =
            Self::create_identity_order_buffer(&self.device, identity_capacity);
        self.instance_capacity = new_capacity;
        self.rebuild_bind_group();
    }
}

/// Tracks the contiguous run of quad-renderer slots being batched into one
/// draw call. A slot extends the run only while numerically adjacent to the
/// previous one; anything else flushes the open run first.
pub(crate) struct QuadRun {
    start: Option<u32>,
    count: u32,
    previous: Option<u32>,
}

impl QuadRun {
    pub(crate) fn new() -> Self {
        Self {
            start: None,
            count: 0,
            previous: None,
        }
    }

    pub(crate) fn flush<'a>(
        &mut self,
        renderer: &'a QuadRenderer,
        pass: &mut wgpu::RenderPass<'a>,
    ) {
        if let Some(start_slot) = self.start.take() {
            renderer.encode_range(pass, start_slot, self.count);
        }
        self.count = 0;
        self.previous = None;
    }

    pub(crate) fn extend<'a>(
        &mut self,
        renderer: &'a QuadRenderer,
        pass: &mut wgpu::RenderPass<'a>,
        slot: u32,
    ) {
        if self.previous != Some(slot.saturating_sub(1)) {
            self.flush(renderer, pass);
            self.start = Some(slot);
        }
        self.count += 1;
        self.previous = Some(slot);
    }
}

#[cfg(test)]
mod tests;
