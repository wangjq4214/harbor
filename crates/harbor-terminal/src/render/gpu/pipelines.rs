use super::vertices::{ColoredInstance, PackedColoredVertex, TexturedInstance, TexturedVertex};
use super::viewport_uniform::create_viewport_bind_group_layout;

const COLORED_INSTANCE_SHADER: &str = r#"
struct Viewport {
    surface_size: vec2<f32>,
    origin: vec2<f32>,
    line_height: f32,
    rows: u32,
    cols: u32,
    ring_head: u32,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    flags: vec4<u32>,
}
@group(0) @binding(0) var<uniform> vp: Viewport;
struct InstanceInput {
    @location(0) rect: vec4<f32>, // x0, y0, x1, y1 (allocation-relative pixels)
    @location(1) color: vec4<f32>,
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) is_backdrop_slot: u32,
}
fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}
fn linear_to_srgb(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        12.92 * clamped,
        1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055,
        clamped > vec3<f32>(0.0031308),
    );
}
fn rounded_clip_alpha(pos: vec2<f32>) -> f32 {
    if vp.flags.x == 0u {
        return 1.0;
    }
    let rect = vp.clip_rect;
    let r = vp.clip_radii;
    let max_r = max(max(r.x, r.y), max(r.z, r.w));
    if pos.x >= rect.x + max_r && pos.x <= rect.z - max_r && pos.y >= rect.y + max_r && pos.y <= rect.w - max_r {
        return 1.0;
    }
    let half = (rect.zw - rect.xy) * 0.5;
    let center = (rect.xy + rect.zw) * 0.5;
    let p = pos - center;
    var radius = r.x;
    if p.x >= 0.0 && p.y < 0.0 {
        radius = r.y;
    } else if p.x >= 0.0 && p.y >= 0.0 {
        radius = r.z;
    } else if p.x < 0.0 && p.y >= 0.0 {
        radius = r.w;
    }
    let q = abs(p) - half + vec2<f32>(radius);
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    if vp.flags.z != 0u {
        return select(0.0, 1.0, dist <= 0.0);
    }
    return clamp(0.5 - dist, 0.0, 1.0);
}
fn vs_common(vid: u32, iid: u32, in: InstanceInput, linearize_color: bool) -> VertexOutput {
    var corners = array<vec2<f32>, 4>(
        vec2<f32>(in.rect.x, in.rect.y),
        vec2<f32>(in.rect.x, in.rect.w),
        vec2<f32>(in.rect.z, in.rect.y),
        vec2<f32>(in.rect.z, in.rect.w),
    );
    let px = corners[vid] + vp.origin;
    let ndc = vec2<f32>(
        px.x / vp.surface_size.x * 2.0 - 1.0,
        1.0 - px.y / vp.surface_size.y * 2.0,
    );
    var out: VertexOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    if linearize_color {
        out.color = vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a);
    } else {
        out.color = in.color;
    }
    out.is_backdrop_slot = select(0u, 1u, iid == 0u);
    return out;
}
@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
    in: InstanceInput,
) -> VertexOutput {
    return vs_common(vid, iid, in, false);
}
@vertex
fn vs_main_srgb(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
    in: InstanceInput,
) -> VertexOutput {
    return vs_common(vid, iid, in, true);
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    let alpha = in.color.a * clip_alpha;
    if vp.flags.y != 0u && in.is_backdrop_slot != 0u && alpha < 1.0 {
        if alpha <= 0.0 {
            discard;
        }
        let srgb_premul = linear_to_srgb(in.color.rgb) * alpha;
        return vec4<f32>(srgb_to_linear(srgb_premul) / alpha, alpha);
    }
    return vec4<f32>(in.color.rgb, alpha);
}
"#;

pub(in crate::render) fn create_colored_instance_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    viewport_layout: &wgpu::BindGroupLayout,
    label: &str,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(COLORED_INSTANCE_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(viewport_layout)],
        immediate_size: 0,
    });
    let vs_entry = if format.is_srgb() {
        "vs_main_srgb"
    } else {
        "vs_main"
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[Some(ColoredInstance::layout())],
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
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

const GLYPH_INSTANCE_SHADER: &str = r#"
struct Viewport {
    surface_size: vec2<f32>,
    origin: vec2<f32>,
    line_height: f32,
    rows: u32,
    cols: u32,
    ring_head: u32,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    flags: vec4<u32>,
}
struct InstanceInput {
    @location(0) rect: vec4<f32>,    // x0, y0, x1, y1 (row-relative y, allocation-relative x)
    @location(1) uv_rect: vec4<f32>, // u0, v0, u1, v1 (Unorm16x4)
    @location(2) color: vec4<f32>,   // Unorm8x4
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tex_coords: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
}
@group(0) @binding(0) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(1) var glyph_sampler: sampler;
@group(1) @binding(0) var<uniform> vp: Viewport;
fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}
fn rounded_clip_alpha(pos: vec2<f32>) -> f32 {
    if vp.flags.x == 0u {
        return 1.0;
    }
    let rect = vp.clip_rect;
    let r = vp.clip_radii;
    let max_r = max(max(r.x, r.y), max(r.z, r.w));
    if pos.x >= rect.x + max_r && pos.x <= rect.z - max_r && pos.y >= rect.y + max_r && pos.y <= rect.w - max_r {
        return 1.0;
    }
    let half = (rect.zw - rect.xy) * 0.5;
    let center = (rect.xy + rect.zw) * 0.5;
    let p = pos - center;
    var radius = r.x;
    if p.x >= 0.0 && p.y < 0.0 {
        radius = r.y;
    } else if p.x >= 0.0 && p.y >= 0.0 {
        radius = r.z;
    } else if p.x < 0.0 && p.y >= 0.0 {
        radius = r.w;
    }
    let q = abs(p) - half + vec2<f32>(radius);
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    if vp.flags.z != 0u {
        return select(0.0, 1.0, dist <= 0.0);
    }
    return clamp(0.5 - dist, 0.0, 1.0);
}
fn vs_common(vid: u32, iid: u32, in: InstanceInput, linearize_color: bool) -> VertexOutput {
    let corners = array<vec2<f32>, 4>(
        vec2<f32>(in.rect.x, in.rect.y),
        vec2<f32>(in.rect.x, in.rect.w),
        vec2<f32>(in.rect.z, in.rect.y),
        vec2<f32>(in.rect.z, in.rect.w),
    );
    let uvs = array<vec2<f32>, 4>(
        vec2<f32>(in.uv_rect.x, in.uv_rect.y),
        vec2<f32>(in.uv_rect.x, in.uv_rect.w),
        vec2<f32>(in.uv_rect.z, in.uv_rect.y),
        vec2<f32>(in.uv_rect.z, in.uv_rect.w),
    );
    var row_offset_y = 0.0;
    if vp.rows > 0u && vp.cols > 0u {
        let phys_row = iid / vp.cols;
        let display_row = (phys_row + vp.rows - vp.ring_head) % vp.rows;
        row_offset_y = f32(display_row) * vp.line_height;
    }
    let px = corners[vid] + vp.origin + vec2<f32>(0.0, row_offset_y);
    let ndc = vec2<f32>(
        px.x / vp.surface_size.x * 2.0 - 1.0,
        1.0 - px.y / vp.surface_size.y * 2.0,
    );
    var out: VertexOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.tex_coords = uvs[vid];
    if linearize_color {
        out.color = vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a);
    } else {
        out.color = in.color;
    }
    return out;
}
@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
    in: InstanceInput,
) -> VertexOutput {
    return vs_common(vid, iid, in, false);
}
@vertex
fn vs_main_srgb(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
    in: InstanceInput,
) -> VertexOutput {
    return vs_common(vid, iid, in, true);
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    var raw_alpha = textureSample(glyph_atlas, glyph_sampler, in.tex_coords).r;
    if vp.flags.w != 0u && raw_alpha > 0.0 && raw_alpha < 1.0 {
        let fg_luma = dot(in.color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let perceptual_luma = pow(clamp(fg_luma, 0.0, 1.0), 1.0 / 2.2);
        let gamma = mix(0.64, 1.50, perceptual_luma);
        raw_alpha = pow(raw_alpha, gamma);
    }
    let alpha = raw_alpha * clip_alpha;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;

pub(in crate::render) fn create_glyph_instance_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    viewport_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("terminal glyph instance shader"),
        source: wgpu::ShaderSource::Wgsl(GLYPH_INSTANCE_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terminal glyph instance layout"),
        bind_group_layouts: &[Some(bind_group_layout), Some(viewport_layout)],
        immediate_size: 0,
    });
    let vs_entry = if format.is_srgb() {
        "vs_main_srgb"
    } else {
        "vs_main"
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("terminal glyph instance pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[Some(TexturedInstance::layout())],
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
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Shared WGSL rounded-clip helper bound at `@group(1) @binding(0)` for textured/scrollbar shaders.
pub(in crate::render) const ROUNDED_CLIP_GROUP_1_WGSL: &str = r#"
struct ClipViewport {
    surface_size: vec2<f32>,
    origin: vec2<f32>,
    line_height: f32,
    rows: u32,
    cols: u32,
    ring_head: u32,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    flags: vec4<u32>,
}
@group(1) @binding(0) var<uniform> vp: ClipViewport;
fn rounded_clip_alpha(pos: vec2<f32>) -> f32 {
    if vp.flags.x == 0u {
        return 1.0;
    }
    let rect = vp.clip_rect;
    let r = vp.clip_radii;
    let max_r = max(max(r.x, r.y), max(r.z, r.w));
    if pos.x >= rect.x + max_r && pos.x <= rect.z - max_r && pos.y >= rect.y + max_r && pos.y <= rect.w - max_r {
        return 1.0;
    }
    let half = (rect.zw - rect.xy) * 0.5;
    let center = (rect.xy + rect.zw) * 0.5;
    let p = pos - center;
    var radius = r.x;
    if p.x >= 0.0 && p.y < 0.0 {
        radius = r.y;
    } else if p.x >= 0.0 && p.y >= 0.0 {
        radius = r.z;
    } else if p.x < 0.0 && p.y >= 0.0 {
        radius = r.w;
    }
    let q = abs(p) - half + vec2<f32>(radius);
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    if vp.flags.z != 0u {
        return select(0.0, 1.0, dist <= 0.0);
    }
    return clamp(0.5 - dist, 0.0, 1.0);
}
"#;

/// WGSL for untextured per-vertex color quads (`ColoredVertex` layout).
const COLORED_QUAD_SHADER: &str = r#"
struct Viewport {
    surface_size: vec2<f32>,
    origin: vec2<f32>,
    line_height: f32,
    rows: u32,
    cols: u32,
    ring_head: u32,
    clip_rect: vec4<f32>,
    clip_radii: vec4<f32>,
    flags: vec4<u32>,
}
@group(0) @binding(0) var<uniform> vp: Viewport;
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}
fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}
fn rounded_clip_alpha(pos: vec2<f32>) -> f32 {
    if vp.flags.x == 0u {
        return 1.0;
    }
    let rect = vp.clip_rect;
    let r = vp.clip_radii;
    let max_r = max(max(r.x, r.y), max(r.z, r.w));
    if pos.x >= rect.x + max_r && pos.x <= rect.z - max_r && pos.y >= rect.y + max_r && pos.y <= rect.w - max_r {
        return 1.0;
    }
    let half = (rect.zw - rect.xy) * 0.5;
    let center = (rect.xy + rect.zw) * 0.5;
    let p = pos - center;
    var radius = r.x;
    if p.x >= 0.0 && p.y < 0.0 {
        radius = r.y;
    } else if p.x >= 0.0 && p.y >= 0.0 {
        radius = r.z;
    } else if p.x < 0.0 && p.y >= 0.0 {
        radius = r.w;
    }
    let q = abs(p) - half + vec2<f32>(radius);
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    if vp.flags.z != 0u {
        return select(0.0, 1.0, dist <= 0.0);
    }
    return clamp(0.5 - dist, 0.0, 1.0);
}
@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}
@vertex
fn vs_main_srgb(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a);
    return out;
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * clip_alpha);
}
"#;

/// Builds the terminal's shared untextured colored-quad pipeline (`PackedColoredVertex`, 12 B/vert).
pub(in crate::render) fn create_colored_quad_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::RenderPipeline {
    let viewport_layout = create_viewport_bind_group_layout(device);
    create_colored_quad_pipeline_with_viewport(device, format, &viewport_layout, label)
}

pub(in crate::render) fn create_colored_quad_pipeline_with_viewport(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    viewport_layout: &wgpu::BindGroupLayout,
    label: &str,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(COLORED_QUAD_SHADER.into()),
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(viewport_layout)],
        immediate_size: 0,
    });

    let vs_entry = if format.is_srgb() {
        "vs_main_srgb"
    } else {
        "vs_main"
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(PackedColoredVertex::layout())],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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

// ── Shared GPU helpers ────────────────────────────────────────────────────

/// Bind group layout used by the text layer (texture + sampler).
pub fn create_texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("texture bind group layout"),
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
    })
}

/// Creates a standard textured quad render pipeline with the given WGSL shader and blend mode.
pub(in crate::render) fn textured_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    source: &str,
    fs_entry: &str,
    blend: wgpu::BlendState,
    label: &str,
) -> wgpu::RenderPipeline {
    textured_pipeline_with_vs(
        device,
        format,
        bind_group_layout,
        source,
        "vs_main",
        fs_entry,
        blend,
        label,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::render) fn textured_pipeline_with_vs(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    source: &str,
    vs_entry: &str,
    fs_entry: &str,
    blend: wgpu::BlendState,
    label: &str,
) -> wgpu::RenderPipeline {
    let viewport_layout = create_viewport_bind_group_layout(device);
    textured_pipeline_with_vs_and_viewport(
        device,
        format,
        bind_group_layout,
        &viewport_layout,
        source,
        vs_entry,
        fs_entry,
        blend,
        label,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::render) fn textured_pipeline_with_vs_and_viewport(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    viewport_layout: &wgpu::BindGroupLayout,
    source: &str,
    vs_entry: &str,
    fs_entry: &str,
    blend: wgpu::BlendState,
    label: &str,
) -> wgpu::RenderPipeline {
    let full_source = format!("{ROUNDED_CLIP_GROUP_1_WGSL}\n{source}");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("terminal textured shader"),
        source: wgpu::ShaderSource::Wgsl(full_source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terminal textured layout"),
        bind_group_layouts: &[Some(bind_group_layout), Some(viewport_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[Some(TexturedVertex::layout())],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Runs `f` inside `OutOfMemory`, `Internal`, and `Validation` wgpu error scopes,
/// returning an error if any GPU error is reported during resource preparation.
pub(in crate::render) fn with_error_scopes<T>(
    device: &wgpu::Device,
    label: &str,
    f: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = f();
    let mut gpu_error = None;
    for scope in [validation, internal, allocation] {
        if let Some(error) = pollster::block_on(scope.pop()) {
            gpu_error = Some(error);
        }
    }
    if let Some(error) = gpu_error {
        anyhow::bail!("{label}: {error}");
    }
    result
}
