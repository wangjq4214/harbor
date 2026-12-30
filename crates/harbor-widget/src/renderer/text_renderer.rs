use crate::layout::{Point, Rect, Size};
use crate::renderer::{ClipBuffer, GPU_CLIP_WGSL, GpuClip, Viewport};
use crate::scene::SceneGraph;
use crate::scene::primitive::Color;
use crate::text::{GlyphLayout, TextRunCache};
use std::borrow::Cow;

// ── WGSL Shader ─────────────────────────────────────────────────────────────

const TEXT_SHADER: &str = r#"
struct VertexInput {
    @location(0) pos: vec2<f32>,
}

struct InstanceInput {
    @location(1) rect: vec4<f32>,
    @location(2) uv_rect: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) logical_origin: vec2<f32>,
    @location(5) logical_size: vec2<f32>,
    @location(6) clip_index: u32,
}

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
    @interpolate(flat) @location(3) logical_origin: vec2<f32>,
    @interpolate(flat) @location(4) clip_index: u32,
}

@group(0) @binding(0) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(1) var glyph_sampler: sampler;
@group(1) @binding(0) var<storage, read> clips: array<GpuClip>;

@vertex
fn vs_main(vert: VertexInput, inst: InstanceInput) -> VertexOutput {
    let unit = vert.pos + vec2<f32>(0.5, 0.5);
    let x = inst.rect.x + unit.x * inst.rect.z;
    let y = inst.rect.y + unit.y * inst.rect.w;
    let tx = vert.pos.x + 0.5;
    let ty = vert.pos.y + 0.5;
    let u = inst.uv_rect.x + tx * (inst.uv_rect.z - inst.uv_rect.x);
    let v = inst.uv_rect.y + ty * (inst.uv_rect.w - inst.uv_rect.y);

    return VertexOutput(
        vec4<f32>(x, y, 0.0, 1.0),
        vec2<f32>(u, v),
        inst.color,
        unit * inst.logical_size,
        inst.logical_origin,
        inst.clip_index,
    );
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var clip_alpha = 1.0;
    if in.clip_index != 0u {
        let clip = clips[in.clip_index];
        if clip.clip_meta.x > 0u {
            let local_rect0 = vec4<f32>(clip.rect0.xy - in.logical_origin, clip.rect0.zw);
            clip_alpha *= rounded_clip_coverage(in.local, local_rect0, clip.radii0, clip.clip_meta.y);
        }
        if clip.clip_meta.x > 1u {
            let local_rect1 = vec4<f32>(clip.rect1.xy - in.logical_origin, clip.rect1.zw);
            clip_alpha *= rounded_clip_coverage(in.local, local_rect1, clip.radii1, clip.clip_meta.z);
        }
    }
    if clip_alpha <= 0.0 {
        discard;
    }
    let sampled = textureSample(glyph_atlas, glyph_sampler, in.uv);
    return vec4<f32>(in.color.rgb, in.color.a * sampled.r * clip_alpha);
}
"#;

// ── Instance Data (GPU layout) ──────────────────────────────────────────────

/// Compact glyph instance (`80 B` vs `144 B` prior): keeps linear `f32` color
/// and replaces inline 80-byte clip payload with a 4-byte `clip_index`.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlyphInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    logical_origin: [f32; 2],
    logical_size: [f32; 2],
    clip_index: u32,
    _pad: [u32; 3],
}

// ── TextRenderer ────────────────────────────────────────────────────────────

/// GPU renderer for textured glyph quads.
///
/// Owns a textured-quad pipeline (sampling a glyph atlas), deduplicated clip
/// storage buffer, unit-quad vertex/index buffers, reusable staging Vec, and a
/// dynamic glyph instance buffer.
pub struct TextRenderer {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    clip_layout: wgpu::BindGroupLayout,
    clip_buffer: ClipBuffer,
    clip_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u32,
    staging: Vec<GlyphInstance>,
    /// Maps SceneItem id → `(start_instance, count)`.
    id_to_offset: std::collections::BTreeMap<u64, (u32, u32)>,
    /// Maps SceneItem id → conservative logical bounding rect covering all placed glyphs.
    id_to_bounds: std::collections::HashMap<u64, Rect>,
}

impl TextRenderer {
    #[cfg(test)]
    pub(crate) fn resource_handles(
        &self,
    ) -> (wgpu::RenderPipeline, wgpu::BindGroup, [wgpu::Buffer; 3]) {
        (
            self.pipeline.clone(),
            self.bind_group.clone(),
            [
                self.vertex_buffer.clone(),
                self.index_buffer.clone(),
                self.instance_buffer.clone(),
            ],
        )
    }

    fn create_clip_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("widget-text-clips"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bind_group_layout: &wgpu::BindGroupLayout,
        bind_group: &wgpu::BindGroup,
    ) -> Self {
        let (vertex_buffer, index_buffer) =
            crate::renderer::create_unit_quad_buffers(device, "widget-text");

        let instance_capacity = 1024u32;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget-text-instance"),
            size: (instance_capacity as u64) * std::mem::size_of::<GlyphInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let clip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widget-text-clip-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<GpuClip>() as u64),
                },
                count: None,
            }],
        });
        let clip_buffer = ClipBuffer::new(device, "widget-text-clips");
        let clip_group = Self::create_clip_group(device, &clip_layout, clip_buffer.buffer());

        let shader_source = format!(
            "{}\n{GPU_CLIP_WGSL}\n{TEXT_SHADER}",
            super::ROUNDED_CLIP_WGSL
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("widget-text-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(shader_source)),
        });

        let vertex_buffer_layout = wgpu::VertexBufferLayout {
            array_stride: 2 * std::mem::size_of::<f32>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            }],
        };

        let instance_buffer_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GlyphInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(GlyphInstance, rect) as u64,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(GlyphInstance, uv) as u64,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(GlyphInstance, color) as u64,
                    shader_location: 3,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: std::mem::offset_of!(GlyphInstance, logical_origin) as u64,
                    shader_location: 4,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: std::mem::offset_of!(GlyphInstance, logical_size) as u64,
                    shader_location: 5,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32,
                    offset: std::mem::offset_of!(GlyphInstance, clip_index) as u64,
                    shader_location: 6,
                },
            ],
        };

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("widget-text-layout"),
            bind_group_layouts: &[Some(bind_group_layout), Some(&clip_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("widget-text-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_buffer_layout), Some(instance_buffer_layout)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        TextRenderer {
            device: device.clone(),
            pipeline,
            bind_group: bind_group.clone(),
            clip_layout,
            clip_buffer,
            clip_group,
            vertex_buffer,
            index_buffer,
            instance_buffer,
            instance_capacity,
            staging: Vec::new(),
            id_to_offset: std::collections::BTreeMap::new(),
            id_to_bounds: std::collections::HashMap::new(),
        }
    }

    pub fn set_bind_group(&mut self, bind_group: &wgpu::BindGroup) {
        self.bind_group = bind_group.clone();
    }

    /// Rebuilds text instance offsets from the retained scene into a single staging
    /// buffer and uploads all glyphs in **one** `queue.write_buffer` call.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        scene_graph: &SceneGraph,
        run_cache: &TextRunCache,
        viewport: &Viewport,
    ) {
        let required = scene_graph
            .items()
            .iter()
            .filter_map(|item| run_cache.get(item.id))
            .try_fold(0u32, |total, run| {
                let count = u32::try_from(run.glyphs.len()).ok()?;
                total.checked_add(count)
            })
            .expect("widget text glyph count exceeds u32 capacity");
        self.ensure_instance_capacity(required);

        self.id_to_offset.clear();
        self.id_to_bounds.clear();
        self.staging.clear();
        self.staging.reserve(required as usize);
        self.clip_buffer.reset();

        for item in scene_graph.items() {
            if let Some((_, origin, color, _)) = item.primitive.text_run()
                && let Some(run_data) = run_cache.get(item.id)
            {
                let count = u32::try_from(run_data.glyphs.len())
                    .expect("widget text run glyph count exceeds u32 capacity");
                if count == 0 {
                    continue;
                }
                let start = self.staging.len() as u32;
                let clip_index = self
                    .clip_buffer
                    .intern_deferred(GpuClip::from_clips(&item.clips));
                self.push_run_instances(
                    run_data.glyphs.as_slice(),
                    origin,
                    color,
                    clip_index,
                    item.transform,
                    viewport,
                );
                self.id_to_offset.insert(item.id, (start, count));
                let mut min_x = f32::INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for g in &self.staging[start as usize..] {
                    min_x = min_x.min(g.logical_origin[0]);
                    min_y = min_y.min(g.logical_origin[1]);
                    max_x = max_x.max(g.logical_origin[0] + g.logical_size[0]);
                    max_y = max_y.max(g.logical_origin[1] + g.logical_size[1]);
                }
                if min_x.is_finite() && max_x >= min_x && max_y >= min_y {
                    self.id_to_bounds.insert(
                        item.id,
                        Rect {
                            min: Point::new(min_x, min_y),
                            max: Point::new(max_x, max_y),
                        },
                    );
                }
            }
        }

        if self
            .clip_buffer
            .flush_all(&self.device, queue, "widget-text-clips")
        {
            self.clip_group =
                Self::create_clip_group(&self.device, &self.clip_layout, self.clip_buffer.buffer());
        }
        if !self.staging.is_empty() {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.staging),
            );
        }
    }

    /// Returns `true` when `item_id` currently owns a prepared glyph range.
    pub(crate) fn contains_item_id(&self, item_id: u64) -> bool {
        self.id_to_offset.contains_key(&item_id)
    }

    /// Returns `(start, end)` instance range for a prepared text item.
    pub(crate) fn range_of(&self, item_id: u64) -> Option<(u32, u32)> {
        self.id_to_offset
            .get(&item_id)
            .map(|&(start, count)| (start, start + count))
    }
    /// Returns the logical bounding rectangle covering a prepared text item's glyphs.
    pub(crate) fn bounds_of(&self, item_id: u64) -> Option<Rect> {
        self.id_to_bounds.get(&item_id).copied()
    }

    /// Draws a contiguous range of glyph instances `[start, end)` in one draw call.
    pub(crate) fn encode_range<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        end: u32,
    ) {
        if start >= end {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, &self.clip_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, start..end);
    }

    /// Encodes a single text run draw call into the RenderPass.
    pub fn encode_item<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, item_id: u64) {
        if let Some((start, end)) = self.range_of(item_id) {
            self.encode_range(pass, start, end);
        }
    }

    // ── Internal helpers ─────────────────────────────────────────────────

    fn ensure_instance_capacity(&mut self, required: u32) {
        let new_capacity = grown_instance_capacity(self.instance_capacity, required);
        if new_capacity == self.instance_capacity {
            return;
        }
        self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget-text-instance"),
            size: u64::from(new_capacity) * std::mem::size_of::<GlyphInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.instance_capacity = new_capacity;
    }

    fn push_run_instances(
        &mut self,
        glyphs: &[GlyphLayout],
        origin: Point,
        color: Color,
        clip_index: u32,
        transform: crate::scene::VisualTransform,
        viewport: &Viewport,
    ) {
        let color_arr = color.to_array();
        if transform.is_identity() {
            // Identity fast path: zero transform math, pixel-snapped glyph origins.
            for g in glyphs {
                let glyph_origin = snap_origin_to_physical_pixel_grid(
                    Point::new(origin.x + g.origin.x, origin.y + g.origin.y),
                    viewport.scale_factor,
                );
                let dp_rect = Rect::from_min_size(glyph_origin, Size::new(g.width, g.height));
                let ndc = viewport.dp_rect_to_ndc(&dp_rect);
                self.staging.push(GlyphInstance {
                    rect: ndc,
                    uv: [g.uv_left, g.uv_top, g.uv_right, g.uv_bottom],
                    color: color_arr,
                    logical_origin: [glyph_origin.x, glyph_origin.y],
                    logical_size: [g.width, g.height],
                    clip_index,
                    _pad: [0; 3],
                });
            }
            return;
        }
        for g in glyphs {
            let raw_rect = Rect::from_min_size(
                Point::new(origin.x + g.origin.x, origin.y + g.origin.y),
                Size::new(g.width, g.height),
            );
            let dp_rect = transform.transform_rect(raw_rect);
            let dp_size = dp_rect.size();
            let ndc = viewport.dp_rect_to_ndc(&dp_rect);
            self.staging.push(GlyphInstance {
                rect: ndc,
                uv: [g.uv_left, g.uv_top, g.uv_right, g.uv_bottom],
                color: color_arr,
                logical_origin: [dp_rect.min.x, dp_rect.min.y],
                logical_size: [dp_size.width, dp_size.height],
                clip_index,
                _pad: [0; 3],
            });
        }
    }
}

fn snap_origin_to_physical_pixel_grid(origin: Point, scale_factor: f32) -> Point {
    let scale_factor = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    Point::new(
        (origin.x * scale_factor).round() / scale_factor,
        (origin.y * scale_factor).round() / scale_factor,
    )
}

fn grown_instance_capacity(current: u32, required: u32) -> u32 {
    if required <= current {
        current
    } else {
        required.checked_next_power_of_two().unwrap_or(required)
    }
}

#[cfg(test)]
mod tests {
    use super::{GlyphInstance, grown_instance_capacity, snap_origin_to_physical_pixel_grid};
    use crate::layout::Point;

    #[test]
    fn glyph_instance_is_compacted_to_80_bytes() {
        assert_eq!(std::mem::size_of::<GlyphInstance>(), 80);
    }

    #[test]
    fn instance_capacity_grows_to_cover_large_text_scenes() {
        assert_eq!(grown_instance_capacity(1024, 1024), 1024);
        assert_eq!(grown_instance_capacity(1024, 1025), 2048);
        assert_eq!(
            grown_instance_capacity(1 << 31, (1 << 31) + 1),
            (1 << 31) + 1
        );
    }

    #[test]
    fn glyph_origins_snap_to_fractional_physical_pixel_grid() {
        let snapped = snap_origin_to_physical_pixel_grid(Point::new(10.2, 3.6), 1.25);

        assert!((snapped.x * 1.25 - 13.0).abs() < f32::EPSILON);
        assert!((snapped.y * 1.25 - 5.0).abs() < f32::EPSILON);
    }

    #[test]
    fn proportional_glyph_origins_each_land_on_the_physical_pixel_grid() {
        let run_origin = Point::new(10.2, 3.6);
        let proportional_offsets = [0.0, 4.25, 13.0];

        for scale in [1.25, 1.5] {
            let origins: Vec<Point> = proportional_offsets
                .into_iter()
                .map(|offset| {
                    snap_origin_to_physical_pixel_grid(
                        Point::new(run_origin.x + offset, run_origin.y),
                        scale,
                    )
                })
                .collect();

            for origin in &origins {
                assert!((origin.x * scale - (origin.x * scale).round()).abs() < f32::EPSILON);
                assert!((origin.y * scale - (origin.y * scale).round()).abs() < f32::EPSILON);
            }
            assert!(origins.windows(2).all(|pair| pair[0].x < pair[1].x));
        }
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn text_runs_batch_contiguously_and_match_individual_draws_under_shared_clip() {
        use crate::decoration::{BorderRadius, ClipBehavior};
        use crate::layout::{Rect, Size};
        use crate::renderer::Viewport;
        use crate::scene::clip::RoundedClip;
        use crate::scene::primitive::{Color, Primitive};
        use crate::scene::{SceneGraph, SceneItem};
        use crate::text::{AtlasGlyph, AtlasUv, TextMetrics, TextRunCache};
        use harbor_text::{FaceId, FontSize, FontStyle, GlyphId, GlyphKey};

        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage6-text-atlas"),
            size: wgpu::Extent3d {
                width: 32,
                height: 32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8; 32 * 32],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(32),
            },
            wgpu::Extent3d {
                width: 32,
                height: 32,
                depth_or_array_layers: 1,
            },
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage6-text-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stage6-text-bind-group"),
            layout: &bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let mut renderer = super::TextRenderer::new(&device, format, &bind_layout, &bind_group);

        let glyph = AtlasGlyph {
            key: GlyphKey::new(
                FaceId::PRIMARY,
                GlyphId::new(0),
                FontSize::new(1.0).unwrap(),
                FontStyle::REGULAR,
            ),
            uv: AtlasUv {
                left: 0.0,
                top: 0.0,
                right: 1.0,
                bottom: 1.0,
            },
            width: 16,
            height: 16,
            bearing_x: 0,
            bearing_y: 0,
            advance_width: 16.0,
            atlas_x: 0,
            atlas_y: 0,
            has_ink: true,
        };
        let metrics = TextMetrics {
            cell_width: 16.0,
            line_height: 16.0,
            ascent: 16.0,
            underline_position: 0.0,
            underline_thickness: 1.0,
            strikethrough_position: 0.0,
            strikethrough_thickness: 1.0,
        };
        let shared_clip = RoundedClip::new(
            Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)),
            BorderRadius::all(6.0).unwrap(),
            ClipBehavior::HardEdge,
        )
        .unwrap();
        let items = vec![
            SceneItem {
                id: 1,
                primitive: Primitive::text("AB", Point::new(0.0, 0.0), Color::RED),
                clips: vec![shared_clip.clone()],
                paint_order: 0,
                transform: crate::scene::VisualTransform::IDENTITY,
                lens_capture: None,
            },
            SceneItem {
                id: 2,
                primitive: Primitive::text("C", Point::new(0.0, 16.0), Color::BLUE),
                clips: vec![shared_clip],
                paint_order: 1,
                transform: crate::scene::VisualTransform::IDENTITY,
                lens_capture: None,
            },
        ];
        let mut cache = TextRunCache::new();
        cache.upsert(1, "AB", &metrics, &|_| Some(glyph));
        cache.upsert(2, "C", &metrics, &|_| Some(glyph));
        let mut graph = SceneGraph::new();
        graph.diff(items);
        let viewport = Viewport::new(32, 32, 1.0);
        renderer.update(&queue, &graph, &cache, &viewport);

        let r1 = renderer.range_of(1).unwrap();
        let r2 = renderer.range_of(2).unwrap();
        assert_eq!(r1, (0, 2));
        assert_eq!(r2, (2, 3));
        assert_eq!(renderer.clip_buffer.active_clip_count(), 1);

        let render = |batched: bool| {
            let target =
                crate::test_gpu::readback::target(&device, "stage6-text-batch", 32, 32, format);
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let tv = target.create_view(&wgpu::TextureViewDescriptor::default());
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("stage6-text-batch-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &tv,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });
                if batched {
                    renderer.encode_range(&mut pass, r1.0, r2.1);
                } else {
                    renderer.encode_item(&mut pass, 1);
                    renderer.encode_item(&mut pass, 2);
                }
            }
            crate::test_gpu::readback::read(
                &device,
                &queue,
                encoder,
                &target,
                crate::test_gpu::readback::Rows::Tight,
            )
        };

        let individual = render(false);
        let batched = render(true);
        assert_eq!(individual, batched);
        assert_eq!(&batched[0..4], &[0, 0, 0, 0]);
        assert_eq!(
            &batched[((8 * 32 + 8) * 4) as usize..((8 * 32 + 8) * 4 + 4) as usize],
            &[0, 0, 255, 255]
        );
        assert_eq!(
            &batched[((24 * 32 + 8) * 4) as usize..((24 * 32 + 8) * 4 + 4) as usize],
            &[255, 0, 0, 255]
        );
    }
}
