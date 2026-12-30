//! Encoder-level local filters. Backgrounds are captured at their paint-order
//! boundary, never by replaying external callbacks or sampling an active attachment.
//!
//! Shared Mipmap blur pyramid and Liquid Glass rendering adapted from
//! Glass-HQ/liquid-glass (MIT).
//!
//! Copyright (c) 2026 Glass HQ
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

mod glass;
mod luma_meter;
mod progressive;
mod pyramid;

use self::{
    glass::{GlassParams, GlassRegion},
    luma_meter::LumaMeter,
    progressive::{ProgressiveBlurParams, ProgressiveBlurRegion},
    pyramid::{
        MipDownsampleStep, PyramidPool, build_mip_steps, pool_bounds, run_pyramid_downsample_crop,
        update_mip_steps,
    },
};
use super::Viewport;
use crate::{
    ClipBehavior,
    scene::{
        SceneItem,
        clip::RoundedClip,
        primitive::{ExternalDrawContext, ScissorRect},
    },
};
use hashbrown::HashMap;
use std::cell::RefCell;

const BYTES_PER_PIXEL: u64 = 4;
const CACHED_OUTPUT_FLAG: u32 = 16;

fn bytes_match_ignoring_cached<T: Copy + bytemuck::Pod>(
    prev: &T,
    prev_clip_meta_w: u32,
    next: T,
    clip_meta_w_mut: impl FnOnce(&mut T) -> &mut u32,
) -> bool {
    let mut cmp = next;
    *clip_meta_w_mut(&mut cmp) |= prev_clip_meta_w & CACHED_OUTPUT_FLAG;
    bytemuck::bytes_of(prev) == bytemuck::bytes_of(&cmp)
}

fn clip_destination(
    mut destination: ScissorRect,
    clips: &[RoundedClip],
    scale: f32,
    viewport_size: (u32, u32),
) -> Option<ScissorRect> {
    for clip in clips {
        if clip.behavior() != ClipBehavior::None {
            destination = destination.intersect(&ExternalDrawContext::compute_scissor(
                clip.rect(),
                scale,
                viewport_size,
            ));
        }
    }
    (!destination.is_empty()).then_some(destination)
}

fn cached_output_geometry(destination: ScissorRect) -> ((u32, u32), (u32, u32), (u32, u32)) {
    let even_origin = (destination.x & !1, destination.y & !1);
    let parity = (destination.x & 1, destination.y & 1);
    let size = (
        (parity.0 + destination.width + 1) & !1,
        (parity.1 + destination.height + 1) & !1,
    );
    (even_origin, parity, size)
}

struct SizedView {
    size: (u32, u32),
    view: wgpu::TextureView,
}

impl SizedView {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

struct CachedFilterOutput {
    size: (u32, u32),
    view: wgpu::TextureView,
    blit_group: wgpu::BindGroup,
}

impl CachedFilterOutput {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

enum FilterRegion {
    Glass(Box<GlassRegion>),
    Progressive(Box<ProgressiveBlurRegion>),
}

fn progressive_required_mips(
    max_blur_dp: f32,
    scale: f32,
    crop_size: (u32, u32),
    pyr_mips: u32,
) -> u32 {
    let cap = crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
    let blur_px = max_blur_dp * scale;
    let max_lod = if blur_px <= 1.0 {
        0.0
    } else {
        (blur_px.log2() * 0.85).max(0.0)
    };
    let needed = (max_lod.ceil() as u32) + 1;
    needed.clamp(1, cap)
}

fn union_scissor(a: ScissorRect, b: ScissorRect) -> ScissorRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.x.saturating_add(a.width).max(b.x.saturating_add(b.width));
    let bottom =
        a.y.saturating_add(a.height)
            .max(b.y.saturating_add(b.height));
    ScissorRect {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    }
}

impl FilterRegion {
    fn crop(&self) -> ScissorRect {
        match self {
            Self::Glass(r) => r.crop,
            Self::Progressive(r) => r.crop,
        }
    }

    fn destination(&self) -> ScissorRect {
        match self {
            Self::Glass(r) => r.destination,
            Self::Progressive(r) => r.destination,
        }
    }

    fn is_glass(&self) -> bool {
        matches!(self, Self::Glass(_))
    }

    fn has_lens_content(&self) -> bool {
        matches!(self, Self::Glass(r) if r.has_lens_content)
    }

    fn required_mips(&self, crop_size: (u32, u32), pyr_mips: u32) -> u32 {
        let cap = crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
        if self.meter_info().is_some() {
            return cap;
        }
        let (max_blur_dp, scale, has_bleed) = match self {
            Self::Glass(r) => (
                r.params.blur_refract[0].max(r.params.blur_refract[1]),
                r.params.viewport_meta[0],
                r.params.bleed_params[0] > 0.0 && r.params.bleed_params[1] > 0.0,
            ),
            Self::Progressive(r) => (r.params.blur_meta[0], r.params.viewport_meta[0], false),
        };
        let blur_px = max_blur_dp * scale;
        let max_lod = if blur_px <= 1.0 {
            0.0
        } else {
            (blur_px.log2() * 0.85).max(0.0)
        };
        let needed = (max_lod.ceil() as u32) + 1 + u32::from(has_bleed);
        needed.clamp(1, cap)
    }

    fn meter_info(&self) -> Option<ScissorRect> {
        match self {
            Self::Glass(r) if r.meter => Some(r.shape_scissor),
            _ => None,
        }
    }

    fn set_srgb_flag(&mut self) {
        match self {
            Self::Glass(r) => r.params.clip_meta[3] |= 2,
            Self::Progressive(r) => r.params.clip_meta[3] |= 2,
        }
    }

    fn set_pyramid_meta(&mut self, bounds: [f32; 4], max_mip: f32) {
        match self {
            Self::Glass(r) => {
                r.params.pool_bounds = bounds;
                r.params.viewport_meta[1] = max_mip;
            }
            Self::Progressive(r) => {
                r.params.pool_bounds = bounds;
                r.params.viewport_meta[1] = max_mip;
            }
        }
    }

    fn cached_flag(&self) -> u32 {
        match self {
            Self::Glass(r) => r.params.clip_meta[3] & CACHED_OUTPUT_FLAG,
            Self::Progressive(r) => r.params.clip_meta[3] & CACHED_OUTPUT_FLAG,
        }
    }

    fn set_cached_flag(&mut self, flag: u32) {
        let meta = match self {
            Self::Glass(r) => &mut r.params.clip_meta[3],
            Self::Progressive(r) => &mut r.params.clip_meta[3],
        };
        *meta = (*meta & !CACHED_OUTPUT_FLAG) | flag;
    }

    fn params_bytes(&self) -> &[u8] {
        match self {
            Self::Glass(r) => bytemuck::bytes_of(&r.params),
            Self::Progressive(r) => bytemuck::bytes_of(&r.params),
        }
    }

    fn params_size(&self) -> u64 {
        match self {
            Self::Glass(_) => std::mem::size_of::<GlassParams>() as u64,
            Self::Progressive(_) => std::mem::size_of::<ProgressiveBlurParams>() as u64,
        }
    }

    fn params_label(&self) -> &'static str {
        match self {
            Self::Glass(_) => "per-glass optics params",
            Self::Progressive(_) => "per-progressive-blur params",
        }
    }

    fn matches_ignoring_cached(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Glass(prev), Self::Glass(next)) => {
                prev.crop == next.crop
                    && prev.destination == next.destination
                    && bytes_match_ignoring_cached(
                        &prev.params,
                        prev.params.clip_meta[3],
                        next.params,
                        |p| &mut p.clip_meta[3],
                    )
            }
            (Self::Progressive(prev), Self::Progressive(next)) => {
                prev.crop == next.crop
                    && prev.destination == next.destination
                    && bytes_match_ignoring_cached(
                        &prev.params,
                        prev.params.clip_meta[3],
                        next.params,
                        |p| &mut p.clip_meta[3],
                    )
            }
            _ => false,
        }
    }
}

struct FilterEntry {
    params: wgpu::Buffer,
    pyramid_generation: u64,
    lens_content_generation: u64,
    mip_steps: Vec<MipDownsampleStep>,
    composite_group: wgpu::BindGroup,
    cached_output: Option<CachedFilterOutput>,
    cache_valid: std::cell::Cell<bool>,
    use_cache: bool,
    damaged_streak: u8,
    region: FilterRegion,
    extra_strip: Option<Box<ProgressiveStripGpu>>,
}

struct ProgressiveStripGpu {
    crop: ScissorRect,
    destination: ScissorRect,
    params: wgpu::Buffer,
    params_data: ProgressiveBlurParams,
    mip_steps: Vec<MipDownsampleStep>,
    composite_group: wgpu::BindGroup,
}

struct FilterPipelines {
    composite: wgpu::RenderPipeline,
    cached_blit: wgpu::RenderPipeline,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn create_backdrop_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    pipe_layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(pipe_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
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

fn create_filter_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    composite_entry: &str,
    blit_entry: &str,
) -> FilterPipelines {
    FilterPipelines {
        composite: create_backdrop_pipeline(device, shader, format, layout, composite_entry),
        cached_blit: create_backdrop_pipeline(device, shader, format, layout, blit_entry),
    }
}

fn create_uniform_buffer(device: &wgpu::Device, label: &str, byte_size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: byte_size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn encode_cached_blit_pass<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipeline: &'a wgpu::RenderPipeline,
    entry: &'a FilterEntry,
    viewport_size: (u32, u32),
) -> bool {
    let Some(cached) = entry.cached_output.as_ref() else {
        return false;
    };
    let scissor = entry.region.destination();
    pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &cached.blit_group, &[]);
    pass.draw(0..3, 0..1);
    pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
    true
}

fn encode_filter_composite(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    entry: &FilterEntry,
    dst_view: &wgpu::TextureView,
) {
    let destination = entry.region.destination();
    if entry.use_cache
        && let Some(cached) = entry.cached_output.as_ref()
    {
        let (_, (px, py), (cw, ch)) = cached_output_geometry(destination);
        let mut pass = begin_pass(
            encoder,
            &cached.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
        pass.set_scissor_rect(px, py, destination.width, destination.height);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
    } else {
        let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
        pass.set_scissor_rect(
            destination.x,
            destination.y,
            destination.width,
            destination.height,
        );
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(crate) struct BackdropRenderer {
    format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    blit_layout: wgpu::BindGroupLayout,
    mip_layout: wgpu::BindGroupLayout,
    glass_layout: wgpu::BindGroupLayout,
    progressive_blur_layout: wgpu::BindGroupLayout,
    mip_pipeline_layout: wgpu::PipelineLayout,
    glass_pipeline_layout: wgpu::PipelineLayout,
    progressive_blur_pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    mipmap_sampler: wgpu::Sampler,
    blit: wgpu::RenderPipeline,
    downsample_mip: Option<wgpu::RenderPipeline>,
    glass: Option<FilterPipelines>,
    progressive: Option<FilterPipelines>,
    frame: Option<FrameTarget>,
    pyramid: Option<PyramidPool>,
    lens_content: Option<SizedView>,
    lens_content_generation: u64,
    pool_generation: u64,
    recipe_cache: crate::glass::GlassRecipeCache,
    luma_meter: RefCell<LumaMeter>,
    filters: HashMap<u64, FilterEntry>,
}

struct FrameTarget {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    blit_group: wgpu::BindGroup,
}

impl FrameTarget {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * BYTES_PER_PIXEL
    }
}

struct EntryCacheSync {
    crop_damaged: bool,
}

impl BackdropRenderer {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop blit layout"),
            entries: &[texture_entry(0)],
        });
        let mip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop mip downsample layout"),
            entries: &[texture_entry(0), sampler_entry(2), uniform_entry(5)],
        });
        let glass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("liquid glass optics layout"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                sampler_entry(2),
                uniform_entry(6),
                texture_entry(8),
            ],
        });
        let progressive_blur_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("progressive blur layout"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    sampler_entry(2),
                    uniform_entry(7),
                ],
            });
        let pipeline_layout = |label, bgl| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            })
        };
        let blit_pipeline_layout = pipeline_layout("backdrop blit pipeline", &blit_layout);
        let mip_pipeline_layout = pipeline_layout("backdrop mip downsample pipeline", &mip_layout);
        let glass_pipeline_layout = pipeline_layout("liquid glass pipelines", &glass_layout);
        let progressive_blur_pipeline_layout =
            pipeline_layout("progressive blur pipelines", &progressive_blur_layout);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("local backdrop shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("backdrop.wgsl").into()),
        });
        let blit =
            create_backdrop_pipeline(device, &shader, format, &blit_pipeline_layout, "fs_blit");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("local backdrop clamp sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mipmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("liquid glass trilinear mipmap sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        Self {
            format,
            shader,
            blit_layout,
            mip_layout,
            glass_layout,
            progressive_blur_layout,
            mip_pipeline_layout,
            glass_pipeline_layout,
            progressive_blur_pipeline_layout,
            sampler,
            mipmap_sampler,
            blit,
            downsample_mip: None,
            glass: None,
            progressive: None,
            frame: None,
            pyramid: None,
            lens_content: None,
            lens_content_generation: 0,
            pool_generation: 0,
            recipe_cache: crate::glass::GlassRecipeCache::new(),
            luma_meter: RefCell::new(LumaMeter::new(format)),
            filters: HashMap::new(),
        }
    }

    fn ensure_downsample_mip(&mut self, device: &wgpu::Device) {
        if self.downsample_mip.is_none() {
            self.downsample_mip = Some(create_backdrop_pipeline(
                device,
                &self.shader,
                self.format,
                &self.mip_pipeline_layout,
                "fs_downsample_mip",
            ));
        }
    }

    fn ensure_glass_pipelines(&mut self, device: &wgpu::Device) {
        self.ensure_downsample_mip(device);
        if self.glass.is_none() {
            self.glass = Some(create_filter_pipelines(
                device,
                &self.shader,
                self.format,
                &self.glass_pipeline_layout,
                "fs_glass",
                "fs_glass_cached_blit",
            ));
        }
    }

    fn ensure_progressive_pipelines(&mut self, device: &wgpu::Device) {
        self.ensure_downsample_mip(device);
        if self.progressive.is_none() {
            self.progressive = Some(create_filter_pipelines(
                device,
                &self.shader,
                self.format,
                &self.progressive_blur_pipeline_layout,
                "fs_progressive_blur",
                "fs_progressive_blur_cached_blit",
            ));
        }
    }

    /// Compiles only the Liquid Glass and shared mipmap pipelines ahead of first glass presentation.
    #[cfg(any(feature = "winit", test))]
    pub(crate) fn prewarm_glass(&mut self, device: &wgpu::Device) {
        self.ensure_glass_pipelines(device);
    }

    fn texture(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retained local backdrop target"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage,
            view_formats: &[],
        })
    }

    fn sized_view(&self, device: &wgpu::Device, size: (u32, u32)) -> SizedView {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        SizedView {
            size,
            view: self
                .texture(device, size, usage)
                .create_view(&Default::default()),
        }
    }

    fn blit_group(&self, device: &wgpu::Device, source: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop blit bindings"),
            layout: &self.blit_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        })
    }

    fn next_generation(&mut self) -> u64 {
        self.pool_generation = self.pool_generation.wrapping_add(1);
        self.pool_generation
    }

    fn glass_group(
        &self,
        device: &wgpu::Device,
        pyramid_view: &wgpu::TextureView,
        original_view: &wgpu::TextureView,
        content_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("liquid glass optics bindings"),
            layout: &self.glass_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(pyramid_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(content_view),
                },
            ],
        })
    }

    fn progressive_blur_group(
        &self,
        device: &wgpu::Device,
        pyramid_view: &wgpu::TextureView,
        original_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("progressive blur bindings"),
            layout: &self.progressive_blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(pyramid_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn ensure_pyramid(&mut self, device: &wgpu::Device, max_crop: (u32, u32)) {
        // Quantize pyramid allocation to 256px buckets so animated glass growth
        // (e.g. CompactFlyout / HiddenPopover expansion) avoids per-frame GPU texture
        // and bind-group churn.
        let bucketed = (
            max_crop.0.max(1).div_ceil(256) * 256,
            max_crop.1.max(1).div_ceil(256) * 256,
        );
        let Some(size) =
            crate::renderer::retained_target_size(self.pyramid.as_ref().map(|p| p.size), bucketed)
        else {
            return;
        };
        let mip_count = crate::glass::pyramid_mip_levels(size.0, size.1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shared liquid glass mipmap pyramid"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let full_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("pyramid full view"),
            base_mip_level: 0,
            mip_level_count: Some(mip_count),
            ..Default::default()
        });
        let mip_views = (0..mip_count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("pyramid mip slice"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let next_gen = self.next_generation();
        self.pyramid = Some(PyramidPool {
            size,
            mip_count,
            texture,
            full_view,
            mip_views,
            generation: next_gen,
        });
    }

    pub(crate) fn trim(&mut self) {
        self.frame = None;
        self.pyramid = None;
        self.lens_content = None;
        self.luma_meter.borrow_mut().clear();
        self.filters.clear();
    }

    pub(crate) fn lens_content_view(&self) -> Option<&wgpu::TextureView> {
        self.lens_content.as_ref().map(|v| &v.view)
    }

    pub(crate) fn has_lens_content(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|entry| entry.region.has_lens_content())
    }

    pub(crate) fn begin_luminance_readbacks(&self) {
        self.luma_meter.borrow_mut().begin_pending_maps();
    }

    pub(crate) fn poll_luminance_readings(&self, device: &wgpu::Device) -> Vec<(u64, f32)> {
        self.luma_meter.borrow_mut().poll_readings(device)
    }

    pub(crate) fn has_pending_luminance_readbacks(&self) -> bool {
        self.luma_meter.borrow().has_pending()
    }

    pub(crate) fn vram_bytes(&self) -> u64 {
        let cached: u64 = self
            .filters
            .values()
            .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
            .sum();
        self.frame.as_ref().map_or(0, FrameTarget::vram_bytes)
            + self.pyramid.as_ref().map_or(0, PyramidPool::vram_bytes)
            + self.lens_content.as_ref().map_or(0, SizedView::vram_bytes)
            + cached
    }

    pub(crate) fn filter_region(&self, id: u64) -> Option<(ScissorRect, ScissorRect, bool)> {
        self.filters.get(&id).map(|f| {
            let (crop, dest) = match f.extra_strip.as_deref() {
                Some(extra) => (
                    union_scissor(f.region.crop(), extra.crop),
                    union_scissor(f.region.destination(), extra.destination),
                ),
                None => (f.region.crop(), f.region.destination()),
            };
            (crop, dest, f.cache_valid.get())
        })
    }

    fn pipelines_for(&self, region: &FilterRegion) -> Option<&FilterPipelines> {
        match region {
            FilterRegion::Glass(_) => self.glass.as_ref(),
            FilterRegion::Progressive(_) => self.progressive.as_ref(),
        }
    }

    fn record_luma_if_metered(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        pyramid: &PyramidPool,
        entry: &FilterEntry,
    ) {
        if let Some(shape_scissor) = entry.region.meter_info() {
            let lowest_mip = entry.mip_steps.len() as u32;
            self.luma_meter.borrow_mut().record_copy(
                device,
                encoder,
                id,
                pyramid,
                lowest_mip,
                entry.region.crop(),
                shape_scissor,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &Viewport,
        items: &[SceneItem],
        has_direct_copy_source: bool,
        auto_tone_darkness: &HashMap<u64, f32>,
        is_crop_damaged: impl Fn(u64, ScissorRect) -> bool,
    ) {
        let mut prepared_filters = Vec::new();
        let mut max_pyramid = (0u32, 0u32);
        let mut has_glass = false;
        let mut has_progressive = false;
        let mut needs_lens_content = false;

        for item in items {
            let darkness_override = auto_tone_darkness.get(&item.id).copied();
            let mut extra_strip_region: Option<ProgressiveBlurRegion> = None;
            let mut region = if let Some(r) =
                GlassRegion::new(item, viewport, &mut self.recipe_cache, darkness_override)
            {
                has_glass = true;
                needs_lens_content |= r.has_lens_content;
                FilterRegion::Glass(Box::new(r))
            } else if let Some(r) = ProgressiveBlurRegion::new(item, viewport) {
                has_progressive = true;
                let strips = r.decompose_vertical_strips(viewport.physical_size);
                if let Some(first) = strips.first().copied() {
                    extra_strip_region = strips.get(1).copied();
                    FilterRegion::Progressive(Box::new(first))
                } else {
                    FilterRegion::Progressive(Box::new(r))
                }
            } else {
                continue;
            };
            if self.format.is_srgb() {
                region.set_srgb_flag();
                if let Some(extra) = extra_strip_region.as_mut() {
                    extra.params.clip_meta[3] |= 2;
                }
            }
            let crop = region.crop();
            max_pyramid = (
                max_pyramid.0.max(crop.width),
                max_pyramid.1.max(crop.height),
            );
            if let Some(extra) = extra_strip_region.as_ref() {
                max_pyramid = (
                    max_pyramid.0.max(extra.crop.width),
                    max_pyramid.1.max(extra.crop.height),
                );
            }
            prepared_filters.push((item.id, region, extra_strip_region));
        }

        let live_ids: hashbrown::HashSet<u64> =
            prepared_filters.iter().map(|entry| entry.0).collect();
        self.filters.retain(|id, _| live_ids.contains(id));
        self.luma_meter.borrow_mut().retain_ids(&live_ids);

        if prepared_filters.is_empty() {
            self.frame = None;
            self.pyramid = None;
            self.lens_content = None;
            self.luma_meter.borrow_mut().clear();
            return;
        }

        if has_direct_copy_source {
            self.frame = None;
        } else if self
            .frame
            .as_ref()
            .is_none_or(|f| f.size != viewport.physical_size)
        {
            let texture = self.texture(
                device,
                viewport.physical_size,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let view = texture.create_view(&Default::default());
            let blit_group = self.blit_group(device, &view);
            self.frame = Some(FrameTarget {
                size: viewport.physical_size,
                texture,
                view,
                blit_group,
            });
        }

        if has_glass {
            self.ensure_glass_pipelines(device);
        }
        if has_progressive {
            self.ensure_progressive_pipelines(device);
        }
        self.ensure_pyramid(device, max_pyramid);

        if needs_lens_content {
            if self
                .lens_content
                .as_ref()
                .is_none_or(|c| c.size != viewport.physical_size)
            {
                self.lens_content = Some(self.sized_view(device, viewport.physical_size));
                self.lens_content_generation = self.next_generation();
            }
        } else {
            self.lens_content = None;
        }

        let (pyr_size, pyr_mips, pyr_gen) = {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live backdrop filters");
            (pyramid.size, pyramid.mip_count, pyramid.generation)
        };
        let content_gen = self.lens_content_generation;
        let format = self.format;

        for (id, mut region, mut extra_strip_region) in prepared_filters {
            let crop = region.crop();
            let crop_size = (crop.width, crop.height);
            let active_mips = region.required_mips(crop_size, pyr_mips);
            region.set_pyramid_meta(
                pool_bounds(crop_size, pyr_size),
                active_mips.saturating_sub(1) as f32,
            );
            let extra_active_mips = extra_strip_region.as_mut().map(|extra| {
                let extra_crop_size = (extra.crop.width, extra.crop.height);
                let mips = progressive_required_mips(
                    extra.params.blur_meta[0],
                    extra.params.viewport_meta[0],
                    extra_crop_size,
                    pyr_mips,
                );
                extra.params.pool_bounds = pool_bounds(extra_crop_size, pyr_size);
                extra.params.viewport_meta[1] = mips.saturating_sub(1) as f32;
                mips
            });
            let has_lens = region.has_lens_content();
            let expected_content_gen = if has_lens { content_gen } else { 0 };

            let (
                prev_cached_flag,
                existing_unchanged,
                extra_unchanged,
                rebuild_groups,
                rebuild_extra,
            ) = match self.filters.get(&id) {
                Some(f) => {
                    let extra_match = match (f.extra_strip.as_deref(), extra_strip_region.as_ref())
                    {
                        (None, None) => true,
                        (Some(prev), Some(next)) => {
                            prev.crop == next.crop
                                && prev.destination == next.destination
                                && bytes_match_ignoring_cached(
                                    &prev.params_data,
                                    prev.params_data.clip_meta[3],
                                    next.params,
                                    |p| &mut p.clip_meta[3],
                                )
                        }
                        _ => false,
                    };
                    let extra_steps_changed = match (f.extra_strip.as_deref(), extra_active_mips) {
                        (None, None) => false,
                        (Some(prev), Some(mips)) => {
                            prev.mip_steps.len() != mips.saturating_sub(1) as usize
                        }
                        _ => true,
                    };
                    let pyr_or_gen_changed = f.pyramid_generation != pyr_gen
                        || f.lens_content_generation != expected_content_gen;
                    (
                        f.region.cached_flag(),
                        !pyr_or_gen_changed && f.region.matches_ignoring_cached(&region),
                        !pyr_or_gen_changed && extra_match,
                        pyr_or_gen_changed
                            || f.region.is_glass() != region.is_glass()
                            || f.mip_steps.len() != active_mips.saturating_sub(1) as usize,
                        pyr_or_gen_changed || extra_steps_changed,
                    )
                }
                None => (0, false, false, true, extra_strip_region.is_some()),
            };
            let damage_crop = match extra_strip_region.as_ref() {
                Some(extra) => union_scissor(crop, extra.crop),
                None => crop,
            };
            let has_extra = extra_strip_region.is_some();
            let crop_damaged = !existing_unchanged
                || !extra_unchanged
                || has_lens
                || is_crop_damaged(id, damage_crop);

            if rebuild_groups {
                let params = self.filters.remove(&id).map_or_else(
                    || create_uniform_buffer(device, region.params_label(), region.params_size()),
                    |existing| {
                        if existing.region.is_glass() == region.is_glass() {
                            existing.params
                        } else {
                            create_uniform_buffer(
                                device,
                                region.params_label(),
                                region.params_size(),
                            )
                        }
                    },
                );
                let pyramid = self
                    .pyramid
                    .as_ref()
                    .expect("pyramid exists for live backdrop filters");
                let mip_steps = build_mip_steps(
                    device,
                    &self.mip_layout,
                    &self.sampler,
                    pyramid,
                    crop_size,
                    active_mips,
                );
                let composite_group = if region.is_glass() {
                    let content_view = if has_lens {
                        &self
                            .lens_content
                            .as_ref()
                            .expect("lens content target exists")
                            .view
                    } else {
                        &pyramid.mip_views[0]
                    };
                    self.glass_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        content_view,
                        &params,
                    )
                } else {
                    self.progressive_blur_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        &params,
                    )
                };
                self.filters.insert(
                    id,
                    FilterEntry {
                        params,
                        pyramid_generation: pyr_gen,
                        lens_content_generation: expected_content_gen,
                        mip_steps,
                        composite_group,
                        cached_output: None,
                        cache_valid: std::cell::Cell::new(false),
                        use_cache: false,
                        damaged_streak: 0,
                        region,
                        extra_strip: None,
                    },
                );
            } else {
                self.filters
                    .get_mut(&id)
                    .expect("backdrop filter exists")
                    .region = region;
            }

            if rebuild_groups || rebuild_extra {
                let pyramid = self
                    .pyramid
                    .as_ref()
                    .expect("pyramid exists for live backdrop filters");
                let new_extra =
                    if let (Some(extra), Some(mips)) = (extra_strip_region, extra_active_mips) {
                        let extra_params = create_uniform_buffer(
                            device,
                            "per-progressive-blur params",
                            std::mem::size_of::<ProgressiveBlurParams>() as u64,
                        );
                        let mut extra_steps = build_mip_steps(
                            device,
                            &self.mip_layout,
                            &self.sampler,
                            pyramid,
                            (extra.crop.width, extra.crop.height),
                            mips,
                        );
                        update_mip_steps(
                            queue,
                            &mut extra_steps,
                            (extra.crop.width, extra.crop.height),
                            pyr_size,
                        );
                        let extra_group = self.progressive_blur_group(
                            device,
                            &pyramid.full_view,
                            &pyramid.mip_views[0],
                            &extra_params,
                        );
                        queue.write_buffer(&extra_params, 0, bytemuck::bytes_of(&extra.params));
                        Some(Box::new(ProgressiveStripGpu {
                            crop: extra.crop,
                            destination: extra.destination,
                            params: extra_params,
                            params_data: extra.params,
                            mip_steps: extra_steps,
                            composite_group: extra_group,
                        }))
                    } else {
                        None
                    };
                self.filters
                    .get_mut(&id)
                    .expect("backdrop filter exists")
                    .extra_strip = new_extra;
            } else if let (Some(extra_gpu), Some(extra_next)) = (
                self.filters
                    .get_mut(&id)
                    .expect("backdrop filter exists")
                    .extra_strip
                    .as_deref_mut(),
                extra_strip_region,
            ) {
                extra_gpu.crop = extra_next.crop;
                extra_gpu.destination = extra_next.destination;
                extra_gpu.params_data = extra_next.params;
                if !extra_unchanged {
                    update_mip_steps(
                        queue,
                        &mut extra_gpu.mip_steps,
                        (extra_next.crop.width, extra_next.crop.height),
                        pyr_size,
                    );
                    queue.write_buffer(
                        &extra_gpu.params,
                        0,
                        bytemuck::bytes_of(&extra_gpu.params_data),
                    );
                }
            }

            let entry = self.filters.get_mut(&id).expect("backdrop filter exists");
            if !existing_unchanged {
                update_mip_steps(queue, &mut entry.mip_steps, crop_size, pyr_size);
            }
            if has_extra {
                entry.cache_valid.set(false);
                entry.use_cache = false;
                entry.damaged_streak = 0;
                entry.cached_output = None;
            } else {
                let sync = EntryCacheSync { crop_damaged };
                if sync.crop_damaged {
                    entry.cache_valid.set(false);
                    entry.use_cache = false;
                    entry.damaged_streak = entry.damaged_streak.saturating_add(1);
                    if entry.damaged_streak >= 8 {
                        entry.cached_output = None;
                    }
                } else {
                    entry.damaged_streak = 0;
                    entry.use_cache = true;
                }
                if !sync.crop_damaged && !entry.cache_valid.get() {
                    let dest = entry.region.destination();
                    let (_, _, cache_size) = cached_output_geometry(dest);
                    if dest.width > 0
                        && dest.height > 0
                        && entry
                            .cached_output
                            .as_ref()
                            .is_none_or(|c| c.size != cache_size)
                    {
                        let texture = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("backdrop filter target"),
                            size: wgpu::Extent3d {
                                width: cache_size.0,
                                height: cache_size.1,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        });
                        let view = texture.create_view(&Default::default());
                        let blit_group = if entry.region.is_glass() {
                            device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("liquid glass optics bindings"),
                                layout: &self.glass_layout,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 2,
                                        resource: wgpu::BindingResource::Sampler(
                                            &self.mipmap_sampler,
                                        ),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 6,
                                        resource: entry.params.as_entire_binding(),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 8,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                ],
                            })
                        } else {
                            device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("progressive blur bindings"),
                                layout: &self.progressive_blur_layout,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 2,
                                        resource: wgpu::BindingResource::Sampler(
                                            &self.mipmap_sampler,
                                        ),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 7,
                                        resource: entry.params.as_entire_binding(),
                                    },
                                ],
                            })
                        };
                        entry.cached_output = Some(CachedFilterOutput {
                            size: cache_size,
                            view,
                            blit_group,
                        });
                    }
                }
            }
            let new_cached_flag = if entry.use_cache && entry.cached_output.is_some() {
                CACHED_OUTPUT_FLAG
            } else {
                0
            };
            entry.region.set_cached_flag(new_cached_flag);
            if !existing_unchanged || prev_cached_flag != new_cached_flag {
                queue.write_buffer(&entry.params, 0, entry.region.params_bytes());
            }
        }
    }

    pub(crate) fn view(&self) -> Option<&wgpu::TextureView> {
        self.frame.as_ref().map(|f| &f.view)
    }

    pub(crate) fn has_cached_output(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| e.use_cache && e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn wants_cache_populate(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| e.use_cache && !e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn mark_cache_populated(&self, id: u64) {
        if let Some(entry) = self.filters.get(&id)
            && entry.cached_output.is_some()
            && entry.use_cache
        {
            entry.cache_valid.set(true);
        }
    }

    pub(crate) fn encode_cached_in_pass<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        id: u64,
        viewport_size: (u32, u32),
    ) -> bool {
        let Some(entry) = self.filters.get(&id) else {
            return false;
        };
        let Some(pipelines) = self.pipelines_for(&entry.region) else {
            return false;
        };
        encode_cached_blit_pass(pass, &pipelines.cached_blit, entry, viewport_size)
    }

    /// Captures and downsamples the backdrop Mipmap pyramid for a glass filter before
    /// foreground `uContent` items are drawn to the main target (preventing ghost labels).
    pub(crate) fn capture_glass_pyramid(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_texture: Option<&wgpu::Texture>,
    ) -> bool {
        let src_texture = match &self.frame {
            Some(frame) => &frame.texture,
            None => match target_texture {
                Some(texture) => texture,
                None => return false,
            },
        };
        let (Some(downsample_mip), Some(pyramid), Some(entry)) =
            (&self.downsample_mip, &self.pyramid, self.filters.get(&id))
        else {
            return false;
        };
        if !entry.region.is_glass() {
            return false;
        }
        run_pyramid_downsample_crop(
            encoder,
            downsample_mip,
            pyramid,
            entry.region.crop(),
            &entry.mip_steps,
            src_texture,
        );
        true
    }

    /// Composites a glass filter whose backdrop Mipmap pyramid was already captured via
    /// [`Self::capture_glass_pyramid`] and whose foreground `uContent` was rasterized.
    pub(crate) fn composite_glass_with_prepared_pyramid(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_view: &wgpu::TextureView,
    ) {
        let dst_view = match &self.frame {
            Some(frame) => &frame.view,
            None => target_view,
        };
        let (Some(glass), Some(pyramid), Some(entry)) =
            (&self.glass, &self.pyramid, self.filters.get(&id))
        else {
            return;
        };
        if !entry.region.is_glass() {
            return;
        }
        self.record_luma_if_metered(device, encoder, id, pyramid, entry);
        encode_filter_composite(encoder, &glass.composite, entry, dst_view);
    }

    pub(crate) fn filter(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_texture: Option<&wgpu::Texture>,
        target_view: &wgpu::TextureView,
    ) {
        let (src_texture, dst_view) = match &self.frame {
            Some(frame) => (&frame.texture, &frame.view),
            None => match target_texture {
                Some(texture) => (texture, target_view),
                None => return,
            },
        };
        let (Some(downsample_mip), Some(pyramid), Some(entry)) =
            (&self.downsample_mip, &self.pyramid, self.filters.get(&id))
        else {
            return;
        };
        let Some(pipelines) = self.pipelines_for(&entry.region) else {
            return;
        };
        run_pyramid_downsample_crop(
            encoder,
            downsample_mip,
            pyramid,
            entry.region.crop(),
            &entry.mip_steps,
            src_texture,
        );
        self.record_luma_if_metered(device, encoder, id, pyramid, entry);
        encode_filter_composite(encoder, &pipelines.composite, entry, dst_view);
        if let Some(extra) = entry.extra_strip.as_deref() {
            run_pyramid_downsample_crop(
                encoder,
                downsample_mip,
                pyramid,
                extra.crop,
                &extra.mip_steps,
                src_texture,
            );
            let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
            pass.set_scissor_rect(
                extra.destination.x,
                extra.destination.y,
                extra.destination.width,
                extra.destination.height,
            );
            pass.set_pipeline(&pipelines.composite);
            pass.set_bind_group(0, &extra.composite_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    pub(crate) fn present(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let Some(frame) = &self.frame else { return };
        let mut pass = begin_pass(
            encoder,
            target,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_pipeline(&self.blit);
        pass.set_bind_group(0, &frame.blit_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(crate) fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("widget scene/filter pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Point;
    use crate::layout::{Rect, Size};
    use crate::scene::primitive::Primitive;

    #[test]
    fn uniform_structs_stay_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<pyramid::MipDownsampleParams>() % 16, 0);
        assert_eq!(std::mem::size_of::<GlassParams>() % 16, 0);
        assert_eq!(std::mem::size_of::<ProgressiveBlurParams>() % 16, 0);
    }

    #[test]
    fn pool_helpers_follow_bounds() {
        assert_eq!(pool_bounds((50, 25), (100, 100)), [0.5, 0.25, 0.005, 0.005]);
        use crate::renderer::retained_target_size as pool_target_size;
        assert_eq!(pool_target_size(None, (64, 64)), Some((64, 64)));
        assert_eq!(pool_target_size(Some((100, 100)), (80, 80)), None);
        assert_eq!(
            pool_target_size(Some((100, 100)), (120, 80)),
            Some((120, 100))
        );
        assert_eq!(pool_target_size(Some((200, 200)), (50, 50)), Some((50, 50)));
    }

    #[test]
    fn glass_region_expands_destination_by_outset_and_crop_by_reach_across_scales() {
        let mut cache = crate::glass::GlassRecipeCache::new();
        let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(80.0, 64.0));
        let spec = crate::glass::GlassSpec::regular(true);
        let item = SceneItem {
            id: 42,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::glass(rect, [16.0; 4], spec),
        };
        for scale in [1.0f32, 1.5, 2.0] {
            let viewport = Viewport::new(600, 600, scale);
            let region = GlassRegion::new(&item, &viewport, &mut cache, None).unwrap();
            let shape_scissor =
                ExternalDrawContext::compute_scissor(rect, scale, viewport.physical_size);
            assert!(
                region.destination.x < shape_scissor.x && region.destination.y < shape_scissor.y,
                "destination must expand by outset at {scale}x"
            );
            assert!(
                region.destination.width > shape_scissor.width
                    && region.destination.height > shape_scissor.height,
                "destination size must include outset at {scale}x"
            );
            assert!(
                region.crop.x <= region.destination.x && region.crop.y <= region.destination.y,
                "crop must cover destination and reach at {scale}x"
            );
        }
    }

    mod gpu {
        use super::*;

        #[test]
        #[ignore]
        fn lazy_pipelines_and_prewarm_only_glass() {
            let (device, queue) = crate::test_gpu::device();
            let mut backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
            assert!(backdrop.downsample_mip.is_none());
            assert!(backdrop.glass.is_none());
            assert!(backdrop.progressive.is_none());

            backdrop.prewarm_glass(&device);
            assert!(backdrop.downsample_mip.is_some());
            assert!(backdrop.glass.is_some());
            assert!(backdrop.progressive.is_none());

            let mut lazy_backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
            let item = SceneItem {
                id: 7,
                paint_order: 0,
                clips: vec![],
                transform: crate::scene::VisualTransform::IDENTITY,
                lens_capture: None,
                primitive: Primitive::glass(
                    Rect::from_min_size(Point::new(16.0, 16.0), Size::new(80.0, 64.0)),
                    [12.0; 4],
                    crate::glass::GlassSpec::regular(true),
                ),
            };
            lazy_backdrop.prepare(
                &device,
                &queue,
                &Viewport::new(320, 240, 1.0),
                &[item],
                false,
                &HashMap::new(),
                |_, _| true,
            );
            assert!(lazy_backdrop.downsample_mip.is_some());
            assert!(lazy_backdrop.glass.is_some());
            assert!(lazy_backdrop.progressive.is_none());
        }

        fn encode_filter_frame_format(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            runtime: &mut crate::runtime::Runtime,
            viewport: Viewport,
            format: wgpu::TextureFormat,
        ) -> Vec<u8> {
            let (width, height) = viewport.physical_size;
            let target = crate::test_gpu::readback::target(
                device,
                "backdrop internal gpu",
                width,
                height,
                format,
            );
            let view = target.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            runtime.encode_frame(
                crate::scene::primitive::ExternalDrawGpu::new(device, queue, format),
                &mut encoder,
                crate::renderer::FrameTarget {
                    view: &view,
                    clear_color: wgpu::Color::TRANSPARENT,
                    copy_source: None,
                },
                viewport,
                false,
            );
            queue.submit(Some(encoder.finish()));
            let read_encoder = device.create_command_encoder(&Default::default());
            crate::test_gpu::readback::read(
                device,
                queue,
                read_encoder,
                &target,
                crate::test_gpu::readback::Rows::Tight,
            )
        }

        fn bgra(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
            let i = ((y * width + x) * 4) as usize;
            [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
        }

        #[test]
        #[ignore]
        fn glass_glow_and_zero_refraction_recipe_checks() {
            use crate::glass::{GlassGlow, GlassMaterial, GlassRecipe, GlassSpec};
            use crate::runtime::Runtime;
            use crate::{BackdropFilter, BorderRadius, Padding, SizedBox, Stack};
            use std::time::Instant;

            let (device, queue) = crate::test_gpu::device();
            let format = wgpu::TextureFormat::Bgra8Unorm;
            let viewport = Viewport::new(64, 64, 1.0);
            let mut rt = Runtime::new();
            rt.init_renderer(&device, format);
            rt.set_viewport(viewport.clone());

            let scene = |spec: GlassSpec| {
                Stack::new()
                    .push_child(
                        SizedBox::new(Size::new(64.0, 64.0))
                            .unwrap()
                            .background(crate::Color::from_srgb_u8(230, 230, 230, 255))
                            .unwrap(),
                    )
                    .push_child(
                        Padding::trbl(10.0, 0.0, 0.0, 4.0).unwrap().child(
                            SizedBox::new(Size::new(8.0, 36.0))
                                .unwrap()
                                .background(crate::Color::from_srgb_u8(240, 20, 220, 255))
                                .unwrap(),
                        ),
                    )
                    .push_child(
                        Padding::trbl(10.0, 0.0, 0.0, 12.0).unwrap().child(
                            BackdropFilter::from_spec(spec)
                                .border_radius(BorderRadius::all(14.0).unwrap())
                                .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                        ),
                    )
            };

            let base_spec = GlassSpec::regular(true);
            rt.set_root(scene(base_spec));
            rt.update(Instant::now());
            let base =
                encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
            let interior = bgra(&base, 64, 32, 28);

            let glow_spec = base_spec.glow(GlassGlow::new(Point::new(32.0, 28.0), 1.0).unwrap());
            rt.set_root(scene(glow_spec));
            rt.update(Instant::now());
            let glowing =
                encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
            let glow_center = bgra(&glowing, 64, 32, 28);
            assert!(
                glow_center[1] > interior[1] + 10,
                "pointer glow must brighten glass at pointer position: base={interior:?}, glow={glow_center:?}"
            );

            let mut no_refract = GlassRecipe::for_surface(GlassMaterial::Regular, 36.0, true);
            no_refract.refract_inner_strength = 0.0;
            no_refract.refract_outer_strength = 0.0;
            rt.set_root(scene(base_spec.recipe(no_refract)));
            rt.update(Instant::now());
            let unrefracted =
                encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
            assert_ne!(
                bgra(&base, 64, 14, 28),
                bgra(&unrefracted, 64, 14, 28),
                "dual-ray refraction must displace edge samples"
            );
        }

        #[test]
        #[ignore]
        fn lifted_lens_ucontent_refracts_foreground_independently_and_renders_chromatic_edge_fringe()
         {
            use crate::glass::{GlassSpec, LensContentSpec};
            use crate::runtime::Runtime;
            use crate::{
                BackdropFilter, BorderRadius, LensContentCapture, Padding, SizedBox, Stack,
            };
            use std::time::Instant;

            let (device, queue) = crate::test_gpu::device();
            let format = wgpu::TextureFormat::Bgra8Unorm;
            let viewport = Viewport::new(64, 64, 1.0);
            let mut rt = Runtime::new();
            rt.init_renderer(&device, format);
            rt.set_viewport(viewport.clone());

            let render_lens = |rt: &mut Runtime, lens_spec: LensContentSpec| {
                let root = Stack::new()
                    .push_child(
                        SizedBox::new(Size::new(64.0, 64.0))
                            .unwrap()
                            .background(crate::Color::from_srgb_u8(48, 48, 48, 255))
                            .unwrap(),
                    )
                    .push_child(
                        LensContentCapture::new().child(
                            Stack::new()
                                .push_child(
                                    Padding::trbl(0.0, 0.0, 0.0, 28.0).unwrap().child(
                                        SizedBox::new(Size::new(8.0, 64.0))
                                            .unwrap()
                                            .background(crate::Color::WHITE)
                                            .unwrap(),
                                    ),
                                )
                                .push_child(
                                    Padding::trbl(14.0, 0.0, 0.0, 12.0).unwrap().child(
                                        BackdropFilter::from_spec(
                                            GlassSpec::lens(true).lens_content(Some(lens_spec)),
                                        )
                                        .border_radius(BorderRadius::all(14.0).unwrap())
                                        .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                                    ),
                                ),
                        ),
                    );
                rt.set_root(root);
                rt.update(Instant::now());
                encode_filter_frame_format(&device, &queue, rt, viewport.clone(), format)
            };

            let neutral = render_lens(&mut rt, LensContentSpec::new(0.0, 1.0, 0.0, 10.0).unwrap());
            let magnified = render_lens(
                &mut rt,
                LensContentSpec::new(10.0, 1.35, 0.0, 10.0).unwrap(),
            );
            let fringed = render_lens(
                &mut rt,
                LensContentSpec::new(10.0, 1.35, 0.95, 10.0).unwrap(),
            );

            let neutral_edge = bgra(&neutral, 64, 37, 32);
            let mag_edge = bgra(&magnified, 64, 37, 32);
            assert!(
                mag_edge[1] > neutral_edge[1] + 50,
                "lifted Lens uContent must magnify/bend foreground independently of uniform backdrop: neutral={neutral_edge:?}, magnified={mag_edge:?}"
            );

            let out_px = bgra(&fringed, 64, 32, 1);
            assert!(
                out_px[0] >= 250 && out_px[0] == out_px[1] && out_px[1] == out_px[2],
                "outside foreground stripe must stay crisp white: {out_px:?}"
            );

            let max_rb_diff = |buf: &[u8]| -> u8 {
                let mut max_diff = 0u8;
                for y in 15..23 {
                    for x in 26..39 {
                        let px = bgra(buf, 64, x, y);
                        max_diff = max_diff.max(px[2].abs_diff(px[0]));
                    }
                }
                max_diff
            };
            let diff_no_fringe = max_rb_diff(&magnified);
            let diff_with_fringe = max_rb_diff(&fringed);
            assert!(
                diff_with_fringe > diff_no_fringe + 15,
                "7-tap RGB chromatic edge fringe must separate R/B channels along outer lens band: no_fringe={diff_no_fringe}, with_fringe={diff_with_fringe}"
            );

            rt.set_root(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(crate::Color::BLACK)
                    .unwrap(),
            );
            rt.update(Instant::now());
            let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
            assert_eq!(
                crate::__bench::offscreen_vram_bytes(&rt),
                0,
                "removing lens glass must release pooled uContent scratch VRAM"
            );
        }

        #[test]
        #[ignore]
        fn two_strip_progressive_blur_renders_valid_bottom_strip_on_first_frame() {
            use crate::runtime::Runtime;
            use crate::{Padding, ProgressiveBlur, SizedBox, Stack};
            use std::time::Instant;

            let (device, queue) = crate::test_gpu::device();
            let format = wgpu::TextureFormat::Bgra8Unorm;
            // Tall enough (320px) with 24dp vertical fades and 8dp max_blur so
            // `decompose_vertical_strips` splits into primary top + extra bottom strips.
            let viewport = Viewport::new(128, 320, 1.0);
            let mut rt = Runtime::new();
            rt.init_renderer(&device, format);
            rt.set_viewport(viewport.clone());

            // Alternating red/blue vertical stripes behind a tall panel with both
            // top and bottom 24dp ProgressiveBlur fades so the bottom `extra_strip`
            // must actually blur using valid MipDownsampleParams on frame 0.
            let root = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(128.0, 320.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(20, 40, 220, 255))
                        .unwrap(),
                )
                .push_child(
                    Padding::trbl(0.0, 0.0, 0.0, 64.0).unwrap().child(
                        SizedBox::new(Size::new(64.0, 320.0))
                            .unwrap()
                            .background(crate::Color::from_srgb_u8(220, 40, 20, 255))
                            .unwrap(),
                    ),
                )
                .push_child(
                    ProgressiveBlur::vertical(24.0, 24.0)
                        .unwrap()
                        .max_blur(8.0)
                        .unwrap()
                        .child(SizedBox::new(Size::new(128.0, 320.0)).unwrap()),
                );
            rt.set_root(root);
            rt.update(Instant::now());

            // Frame 0 triggers `rebuild_groups || rebuild_extra`.
            let frame0 =
                encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
            // Frame 1 exercises steady-state `extra_unchanged`.
            let frame1 = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

            for (label, buf) in [("frame0", &frame0), ("frame1", &frame1)] {
                // Sample near the bottom edge along the vertical color seam (x=62..65, y=317).
                // With valid mip downsampling, the seam blurs into a blended purple-ish
                // midtone rather than sharp unblurred blue/red or NaN corruption.
                let left = bgra(buf, 128, 62, 317);
                let right = bgra(buf, 128, 65, 317);
                assert!(
                    left[2] > 45 && right[0] > 45,
                    "{label}: bottom ProgressiveBlur strip must blend across seam (left={left:?}, right={right:?})"
                );
                assert!(
                    left[3] >= 250 && right[3] >= 250,
                    "{label}: bottom strip alpha must stay near opaque (left={left:?}, right={right:?})"
                );
            }
        }

        #[test]
        #[ignore]
        fn clamp_lod_uv_blocks_stale_pyramid_bleed_on_odd_and_thin_crops_with_dont_care() {
            use crate::glass::GlassSpec;
            use crate::runtime::Runtime;
            use crate::{BackdropFilter, BorderRadius, Padding, SizedBox, Stack};
            use std::time::Instant;

            let (device, queue) = crate::test_gpu::device();
            let format = wgpu::TextureFormat::Bgra8Unorm;
            // Odd physical width (101) so mip levels have odd dimensions (e.g. 50, 25, 12).
            let viewport = Viewport::new(101, 101, 1.0);
            let mut rt = Runtime::new();
            rt.init_renderer(&device, format);
            rt.set_viewport(viewport.clone());

            // Frame 0: full-viewport bright green backdrop + glass populates the
            // pyramid with bright green across all mip texels.
            let prime = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(101.0, 101.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(0, 255, 0, 255))
                        .unwrap(),
                )
                .push_child(
                    BackdropFilter::from_spec(GlassSpec::regular(true))
                        .child(SizedBox::new(Size::new(101.0, 101.0)).unwrap()),
                );
            rt.set_root(prime);
            rt.update(Instant::now());
            let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

            // Frame 1: pure dark-blue background with a thin top glass strip (101x24)
            // whose vertical mips hit active=1 while sharing the 101px pyramid, plus
            // an odd-sized 49x49 crop at the top-left. Under LoadOp::DontCare, stale
            // green texels outside the new crop in higher mips must never bleed in.
            let verify = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(101.0, 101.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(0, 0, 40, 255))
                        .unwrap(),
                )
                .push_child(
                    BackdropFilter::from_spec(GlassSpec::regular(true))
                        .border_radius(BorderRadius::all(2.0).unwrap())
                        .child(SizedBox::new(Size::new(49.0, 49.0)).unwrap()),
                )
                .push_child(
                    Padding::trbl(60.0, 0.0, 0.0, 0.0).unwrap().child(
                        BackdropFilter::from_spec(GlassSpec::regular(true))
                            .border_radius(BorderRadius::all(2.0).unwrap())
                            .child(SizedBox::new(Size::new(96.0, 18.0)).unwrap()),
                    ),
                );
            rt.set_root(verify);
            rt.update(Instant::now());
            let out = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

            for y in 44..49 {
                for x in 44..49 {
                    let px = bgra(&out, 101, x, y);
                    assert!(
                        px[1] < 80,
                        "odd crop bottom-right ({x},{y}) bled stale green from pyramid: {px:?}"
                    );
                }
            }
            for y in 72..78 {
                for x in 90..96 {
                    let px = bgra(&out, 101, x, y);
                    assert!(
                        px[1] < 80,
                        "thin strip bottom-right ({x},{y}) bled stale green from pyramid: {px:?}"
                    );
                }
            }
        }
    }
}
