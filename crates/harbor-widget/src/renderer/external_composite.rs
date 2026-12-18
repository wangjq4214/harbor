use super::{Viewport, pack_active_clips};
use crate::layout::Rect;
use crate::scene::clip::RoundedClip;
use bytemuck::{Pod, Zeroable};
use std::borrow::Cow;
use wgpu::util::DeviceExt;

const INITIAL_INSTANCE_CAPACITY: u32 = 8;

const EXTERNAL_COMPOSITE_SHADER: &str = r#"
struct VertexInput {
    @location(0) pos: vec2<f32>,
}

struct InstanceInput {
    @location(1) rect: vec4<f32>,
    @location(2) logical_size: vec2<f32>,
    @location(3) flags: u32,
    @location(4) clip_rect0: vec4<f32>,
    @location(5) clip_radii0: vec4<f32>,
    @location(6) clip_rect1: vec4<f32>,
    @location(7) clip_radii1: vec4<f32>,
    @location(8) clip_meta: vec4<u32>,
}

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) size: vec2<f32>,
    @interpolate(flat) @location(2) flags: u32,
    @location(3) clip_rect0: vec4<f32>,
    @location(4) clip_radii0: vec4<f32>,
    @location(5) clip_rect1: vec4<f32>,
    @location(6) clip_radii1: vec4<f32>,
    @interpolate(flat) @location(7) clip_meta: vec4<u32>,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;

@vertex
fn vs_main(vert: VertexInput, inst: InstanceInput) -> VertexOutput {
    let unit = vert.pos + vec2<f32>(0.5, 0.5);
    let x = inst.rect.x + unit.x * inst.rect.z;
    let y = inst.rect.y + unit.y * inst.rect.w;
    return VertexOutput(
        vec4<f32>(x, y, 0.0, 1.0),
        unit * inst.logical_size,
        inst.logical_size,
        inst.flags,
        inst.clip_rect0,
        inst.clip_radii0,
        inst.clip_rect1,
        inst.clip_radii1,
        inst.clip_meta,
    );
}

fn rounded_box_distance(point: vec2<f32>, size: vec2<f32>, radii: vec4<f32>) -> f32 {
    let half_size = size * 0.5;
    let centered = point - half_size;
    var radius = radii.x;
    if centered.x >= 0.0 {
        radius = select(radii.y, radii.z, centered.y >= 0.0);
    } else if centered.y >= 0.0 {
        radius = radii.w;
    }
    let q = abs(centered) - half_size + vec2<f32>(radius, radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn stable_distance_aa(distance: f32, point: vec2<f32>) -> f32 {
    let coordinate_width = max(fwidth(point.x) + fwidth(point.y), 0.001);
    return clamp(fwidth(distance), 0.001, coordinate_width);
}

fn rounded_clip_coverage(
    point: vec2<f32>,
    rect: vec4<f32>,
    radii: vec4<f32>,
    behavior: u32,
) -> f32 {
    if behavior == 0u {
        return 1.0;
    }
    if behavior == 3u {
        return 0.0;
    }
    let distance = rounded_box_distance(point - rect.xy, rect.zw, radii);
    if behavior == 1u {
        return select(1.0, 0.0, distance > 0.0);
    }
    let aa = stable_distance_aa(distance, point);
    return 1.0 - smoothstep(-aa, aa, distance);
}

fn to_srgb(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        12.92 * clamped,
        1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055,
        clamped > vec3<f32>(0.0031308),
    );
}

fn to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    if in.size.x <= 0.0 || in.size.y <= 0.0 {
        discard;
    }
    var clip_alpha = 1.0;
    if in.clip_meta.x > 0u {
        clip_alpha *= rounded_clip_coverage(in.local, in.clip_rect0, in.clip_radii0, in.clip_meta.y);
    }
    if in.clip_meta.x > 1u {
        clip_alpha *= rounded_clip_coverage(in.local, in.clip_rect1, in.clip_radii1, in.clip_meta.z);
    }
    if clip_alpha <= 0.0 {
        discard;
    }

    let texel = textureLoad(src_tex, vec2<i32>(in.pos.xy), 0);
    let alpha = texel.a * clip_alpha;
    // On sRGB surfaces composited with PreMultiplied alpha (e.g. DWM/DirectComposition),
    // hardware linear premultiplication encodes C_srgb * alpha^(1/2.2) > C_srgb * alpha,
    // washing out both translucent interiors and anti-aliased rounded corners.
    if in.flags != 0u && alpha < 1.0 {
        if texel.a <= 0.0 {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        let straight_linear = texel.rgb / texel.a;
        let srgb_premul = to_srgb(straight_linear) * alpha;
        return vec4<f32>(to_linear(srgb_premul), alpha);
    }
    return vec4<f32>(texel.rgb * clip_alpha, alpha);
}
"#;

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct ExternalCompositeInstance {
    rect: [f32; 4],
    logical_size: [f32; 2],
    flags: u32,
    _pad: u32,
    clip_rect0: [f32; 4],
    clip_radii0: [f32; 4],
    clip_rect1: [f32; 4],
    clip_radii1: [f32; 4],
    clip_meta: [u32; 4],
}

struct ScratchTarget {
    size: (u32, u32),
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// Offscreen rounded-clip compositor for `Primitive::External` surfaces in `encode_frame`.
///
/// Rendering masked external surfaces into an isolated scratch target before
/// compositing them with premultiplied alpha preserves underlapping shadows and
/// corrects sRGB/premultiplied-alpha edge encoding on rounded corners.
pub(crate) struct ExternalComposite {
    format: wgpu::TextureFormat,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    device: wgpu::Device,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u32,
    scratch: Option<ScratchTarget>,
}

impl ExternalComposite {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let vertices: [[f32; 2]; 4] = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("widget-external-composite-vertex"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("widget-external-composite-index"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let instance_capacity = INITIAL_INSTANCE_CAPACITY;
        let instance_buffer = Self::create_instance_buffer(device, instance_capacity);

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widget-external-composite-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("widget-external-composite-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("widget-external-composite-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(EXTERNAL_COMPOSITE_SHADER)),
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: 2 * std::mem::size_of::<f32>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            }],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ExternalCompositeInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, rect)
                        as wgpu::BufferAddress,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, logical_size)
                        as wgpu::BufferAddress,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, flags)
                        as wgpu::BufferAddress,
                    shader_location: 3,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, clip_rect0)
                        as wgpu::BufferAddress,
                    shader_location: 4,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, clip_radii0)
                        as wgpu::BufferAddress,
                    shader_location: 5,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, clip_rect1)
                        as wgpu::BufferAddress,
                    shader_location: 6,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, clip_radii1)
                        as wgpu::BufferAddress,
                    shader_location: 7,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32x4,
                    offset: std::mem::offset_of!(ExternalCompositeInstance, clip_meta)
                        as wgpu::BufferAddress,
                    shader_location: 8,
                },
            ],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("widget-external-composite-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout), Some(instance_layout)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            format,
            bind_group_layout,
            pipeline,
            vertex_buffer,
            index_buffer,
            device: device.clone(),
            instance_buffer,
            instance_capacity,
            scratch: None,
        }
    }

    fn create_instance_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget-external-composite-instance"),
            size: capacity as u64 * std::mem::size_of::<ExternalCompositeInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn ensure_instance_capacity(&mut self, required: u32) {
        if required <= self.instance_capacity {
            return;
        }
        let new_capacity = self.instance_capacity.saturating_mul(2).max(required);
        self.instance_buffer = Self::create_instance_buffer(&self.device, new_capacity);
        self.instance_capacity = new_capacity;
    }

    fn ensure_scratch(&mut self, size: (u32, u32)) {
        if self.scratch.as_ref().is_some_and(|s| s.size == size) {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("widget-external-composite-scratch"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("widget-external-composite-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        self.scratch = Some(ScratchTarget {
            size,
            _texture: texture,
            view,
            bind_group,
        });
    }

    pub(crate) fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        viewport: &Viewport,
        masks: &[(&[RoundedClip], Rect)],
    ) {
        if masks.is_empty() || !viewport.is_drawable() {
            return;
        }
        self.ensure_scratch(viewport.physical_size);
        self.ensure_instance_capacity(masks.len() as u32);
        let flags = u32::from(self.format.is_srgb());
        let instances: Vec<ExternalCompositeInstance> = masks
            .iter()
            .map(|(clips, rect)| {
                let size = rect.size();
                let packed = pack_active_clips(clips, rect.min);
                ExternalCompositeInstance {
                    rect: viewport.dp_rect_to_ndc(rect),
                    logical_size: [size.width, size.height],
                    flags,
                    _pad: 0,
                    clip_rect0: packed.clip_rect0,
                    clip_radii0: packed.clip_radii0,
                    clip_rect1: packed.clip_rect1,
                    clip_radii1: packed.clip_radii1,
                    clip_meta: packed.clip_meta,
                }
            })
            .collect();
        queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(&instances));
    }

    pub(crate) fn scratch_view(&self) -> Option<&wgpu::TextureView> {
        self.scratch.as_ref().map(|s| &s.view)
    }

    pub(crate) fn encode<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, slot: u32) {
        let Some(scratch) = &self.scratch else {
            return;
        };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &scratch.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, slot..slot + 1);
    }
}
