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
    glass::{GlassFilterEntry, GlassParams, GlassRegion},
    luma_meter::LumaMeter,
    progressive::{ProgressiveBlurEntry, ProgressiveBlurParams, ProgressiveBlurRegion},
    pyramid::{
        MipDownsampleStep, PyramidPool, build_mip_steps, pool_bounds, pool_target_size,
        run_pyramid_downsample_crop, update_mip_steps,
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

trait FilterEntryAccess {
    fn destination(&self) -> ScissorRect;
    fn params_buffer(&self) -> &wgpu::Buffer;
    fn mip_steps_mut(&mut self) -> &mut [MipDownsampleStep];
    fn composite_group(&self) -> &wgpu::BindGroup;
    fn cached_output(&self) -> Option<&CachedFilterOutput>;
    fn set_cached_output(&mut self, output: Option<CachedFilterOutput>);
    fn cache_valid(&self) -> &std::cell::Cell<bool>;
    fn params_bytes(&self) -> &[u8];
    fn set_cached_flag(&mut self, flag: u32);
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
    entry: &'a impl FilterEntryAccess,
    viewport_size: (u32, u32),
) -> bool {
    let Some(cached) = entry.cached_output() else {
        return false;
    };
    let scissor = entry.destination();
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
    entry: &impl FilterEntryAccess,
    dst_view: &wgpu::TextureView,
) {
    let destination = entry.destination();
    if let Some(cached) = entry.cached_output() {
        let (_, (px, py), (cw, ch)) = cached_output_geometry(destination);
        let mut pass = begin_pass(
            encoder,
            &cached.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
        pass.set_scissor_rect(px, py, destination.width, destination.height);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, entry.composite_group(), &[]);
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
        pass.set_bind_group(0, entry.composite_group(), &[]);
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
    glass_filters: HashMap<u64, GlassFilterEntry>,
    progressive_filters: HashMap<u64, ProgressiveBlurEntry>,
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
    existing_unchanged: bool,
    prev_cached_flag: u32,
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
            glass_filters: HashMap::new(),
            progressive_filters: HashMap::new(),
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
        let Some(size) = pool_target_size(self.pyramid.as_ref().map(|p| p.size), bucketed) else {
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

    fn sync_entry_cache(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entry: &mut impl FilterEntryAccess,
        sync: EntryCacheSync,
        make_blit_group: impl FnOnce(&wgpu::TextureView, &wgpu::Buffer) -> wgpu::BindGroup,
    ) {
        if sync.crop_damaged {
            entry.set_cached_output(None);
            entry.cache_valid().set(false);
        } else if !entry.cache_valid().get() {
            let dest = entry.destination();
            let (_, _, cache_size) = cached_output_geometry(dest);
            if dest.width > 0
                && dest.height > 0
                && entry.cached_output().is_none_or(|c| c.size != cache_size)
            {
                let texture = self.texture(
                    device,
                    cache_size,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                );
                let view = texture.create_view(&Default::default());
                let blit_group = make_blit_group(&view, entry.params_buffer());
                entry.set_cached_output(Some(CachedFilterOutput {
                    size: cache_size,
                    view,
                    blit_group,
                }));
            }
        }
        let new_cached_flag = if entry.cached_output().is_some() {
            CACHED_OUTPUT_FLAG
        } else {
            0
        };
        entry.set_cached_flag(new_cached_flag);
        if !sync.existing_unchanged || sync.prev_cached_flag != new_cached_flag {
            queue.write_buffer(entry.params_buffer(), 0, entry.params_bytes());
        }
    }

    pub(crate) fn trim(&mut self) {
        self.frame = None;
        self.pyramid = None;
        self.lens_content = None;
        self.luma_meter.borrow_mut().clear();
        self.glass_filters.clear();
        self.progressive_filters.clear();
    }

    pub(crate) fn lens_content_view(&self) -> Option<&wgpu::TextureView> {
        self.lens_content.as_ref().map(|v| &v.view)
    }

    pub(crate) fn has_lens_content(&self, id: u64) -> bool {
        self.glass_filters
            .get(&id)
            .is_some_and(|entry| entry.region.has_lens_content)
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
            .glass_filters
            .values()
            .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
            .sum::<u64>()
            + self
                .progressive_filters
                .values()
                .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
                .sum::<u64>();
        self.frame.as_ref().map_or(0, FrameTarget::vram_bytes)
            + self.pyramid.as_ref().map_or(0, PyramidPool::vram_bytes)
            + self.lens_content.as_ref().map_or(0, SizedView::vram_bytes)
            + cached
    }

    pub(crate) fn filter_region(&self, id: u64) -> Option<(ScissorRect, ScissorRect, bool)> {
        if let Some(f) = self.glass_filters.get(&id) {
            return Some((f.region.crop, f.region.destination, f.cache_valid.get()));
        }
        self.progressive_filters
            .get(&id)
            .map(|f| (f.region.crop, f.region.destination, f.cache_valid.get()))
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
        let mut prepared_glass = Vec::new();
        let mut prepared_progressive = Vec::new();
        let mut max_pyramid = (0u32, 0u32);

        for item in items {
            let darkness_override = auto_tone_darkness.get(&item.id).copied();
            if let Some(mut region) =
                GlassRegion::new(item, viewport, &mut self.recipe_cache, darkness_override)
            {
                if self.format.is_srgb() {
                    region.params.clip_meta[3] |= 2;
                }
                max_pyramid = (
                    max_pyramid.0.max(region.crop.width),
                    max_pyramid.1.max(region.crop.height),
                );
                prepared_glass.push((item.id, region));
                continue;
            }
            if let Some(mut region) = ProgressiveBlurRegion::new(item, viewport) {
                if self.format.is_srgb() {
                    region.params.clip_meta[3] |= 2;
                }
                max_pyramid = (
                    max_pyramid.0.max(region.crop.width),
                    max_pyramid.1.max(region.crop.height),
                );
                prepared_progressive.push((item.id, region));
            }
        }

        let live_glass_ids: hashbrown::HashSet<u64> =
            prepared_glass.iter().map(|entry| entry.0).collect();
        self.glass_filters
            .retain(|id, _| live_glass_ids.contains(id));
        let live_prog_ids: hashbrown::HashSet<u64> =
            prepared_progressive.iter().map(|entry| entry.0).collect();
        self.progressive_filters
            .retain(|id, _| live_prog_ids.contains(id));

        if prepared_glass.is_empty() && prepared_progressive.is_empty() {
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

        if !prepared_glass.is_empty() {
            self.ensure_glass_pipelines(device);
        }
        if !prepared_progressive.is_empty() {
            self.ensure_progressive_pipelines(device);
        }
        self.ensure_pyramid(device, max_pyramid);

        let needs_lens_content = prepared_glass.iter().any(|(_, r)| r.has_lens_content);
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

        if !prepared_glass.is_empty() {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live glass filters");
            let pyr_size = pyramid.size;
            let pyr_mips = pyramid.mip_count;
            let pyr_gen = pyramid.generation;
            let content_gen = self.lens_content_generation;

            for (id, mut region) in prepared_glass {
                let crop_size = (region.crop.width, region.crop.height);
                region.params.pool_bounds = pool_bounds(crop_size, pyr_size);
                let active_mips =
                    crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
                region.params.viewport_meta[1] = active_mips.saturating_sub(1) as f32;
                let expected_content_gen = if region.has_lens_content {
                    content_gen
                } else {
                    0
                };

                let prev_cached_flag = self
                    .glass_filters
                    .get(&id)
                    .map_or(0, |f| f.region.params.clip_meta[3] & CACHED_OUTPUT_FLAG);
                let existing_unchanged = self.glass_filters.get(&id).is_some_and(|f| {
                    f.pyramid_generation == pyr_gen
                        && f.lens_content_generation == expected_content_gen
                        && f.region.crop == region.crop
                        && f.region.destination == region.destination
                        && bytes_match_ignoring_cached(
                            &f.region.params,
                            f.region.params.clip_meta[3],
                            region.params,
                            |p| &mut p.clip_meta[3],
                        )
                });
                let crop_damaged = !existing_unchanged
                    || region.has_lens_content
                    || is_crop_damaged(id, region.crop);

                let rebuild_groups = self.glass_filters.get(&id).is_none_or(|f| {
                    f.pyramid_generation != pyr_gen
                        || f.lens_content_generation != expected_content_gen
                        || f.mip_steps.len() != active_mips.saturating_sub(1) as usize
                });

                if rebuild_groups {
                    let params = self.glass_filters.remove(&id).map_or_else(
                        || {
                            create_uniform_buffer(
                                device,
                                "per-glass optics params",
                                std::mem::size_of::<GlassParams>() as u64,
                            )
                        },
                        |existing| existing.params,
                    );
                    let pyramid = self
                        .pyramid
                        .as_ref()
                        .expect("pyramid exists for live glass filters");
                    let mip_steps = build_mip_steps(
                        device,
                        &self.mip_layout,
                        &self.sampler,
                        pyramid,
                        crop_size,
                        active_mips,
                    );
                    let content_view = if region.has_lens_content {
                        &self
                            .lens_content
                            .as_ref()
                            .expect("lens content target exists")
                            .view
                    } else {
                        &pyramid.mip_views[0]
                    };
                    let composite_group = self.glass_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        content_view,
                        &params,
                    );
                    self.glass_filters.insert(
                        id,
                        GlassFilterEntry {
                            params,
                            pyramid_generation: pyr_gen,
                            lens_content_generation: expected_content_gen,
                            mip_steps,
                            composite_group,
                            cached_output: None,
                            cache_valid: std::cell::Cell::new(false),
                            region,
                        },
                    );
                } else {
                    self.glass_filters
                        .get_mut(&id)
                        .expect("glass filter exists")
                        .region = region;
                }

                let mut entry = self.glass_filters.remove(&id).expect("glass filter exists");
                if !existing_unchanged {
                    update_mip_steps(queue, entry.mip_steps_mut(), crop_size, pyr_size);
                }
                self.sync_entry_cache(
                    device,
                    queue,
                    &mut entry,
                    EntryCacheSync {
                        crop_damaged,
                        existing_unchanged,
                        prev_cached_flag,
                    },
                    |view, params| self.glass_group(device, view, view, view, params),
                );
                self.glass_filters.insert(id, entry);
            }
        }

        if !prepared_progressive.is_empty() {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live progressive blur filters");
            let pyr_size = pyramid.size;
            let pyr_mips = pyramid.mip_count;
            let pyr_gen = pyramid.generation;

            for (id, mut region) in prepared_progressive {
                let crop_size = (region.crop.width, region.crop.height);
                region.params.pool_bounds = pool_bounds(crop_size, pyr_size);
                let active_mips =
                    crate::glass::pyramid_mip_levels(crop_size.0, crop_size.1).min(pyr_mips);
                region.params.viewport_meta[1] = active_mips.saturating_sub(1) as f32;

                let prev_cached_flag = self
                    .progressive_filters
                    .get(&id)
                    .map_or(0, |f| f.region.params.clip_meta[3] & CACHED_OUTPUT_FLAG);
                let existing_unchanged = self.progressive_filters.get(&id).is_some_and(|f| {
                    f.pyramid_generation == pyr_gen
                        && f.region.crop == region.crop
                        && f.region.destination == region.destination
                        && bytes_match_ignoring_cached(
                            &f.region.params,
                            f.region.params.clip_meta[3],
                            region.params,
                            |p| &mut p.clip_meta[3],
                        )
                });
                let crop_damaged = !existing_unchanged || is_crop_damaged(id, region.crop);

                let rebuild_groups = self.progressive_filters.get(&id).is_none_or(|f| {
                    f.pyramid_generation != pyr_gen
                        || f.mip_steps.len() != active_mips.saturating_sub(1) as usize
                });

                if rebuild_groups {
                    let params = self.progressive_filters.remove(&id).map_or_else(
                        || {
                            create_uniform_buffer(
                                device,
                                "per-progressive-blur params",
                                std::mem::size_of::<ProgressiveBlurParams>() as u64,
                            )
                        },
                        |existing| existing.params,
                    );
                    let pyramid = self
                        .pyramid
                        .as_ref()
                        .expect("pyramid exists for live progressive blur filters");
                    let mip_steps = build_mip_steps(
                        device,
                        &self.mip_layout,
                        &self.sampler,
                        pyramid,
                        crop_size,
                        active_mips,
                    );
                    let composite_group = self.progressive_blur_group(
                        device,
                        &pyramid.full_view,
                        &pyramid.mip_views[0],
                        &params,
                    );
                    self.progressive_filters.insert(
                        id,
                        ProgressiveBlurEntry {
                            params,
                            pyramid_generation: pyr_gen,
                            mip_steps,
                            composite_group,
                            cached_output: None,
                            cache_valid: std::cell::Cell::new(false),
                            region,
                        },
                    );
                } else {
                    self.progressive_filters
                        .get_mut(&id)
                        .expect("progressive blur filter exists")
                        .region = region;
                }

                let mut entry = self
                    .progressive_filters
                    .remove(&id)
                    .expect("progressive blur filter exists");
                if !existing_unchanged {
                    update_mip_steps(queue, entry.mip_steps_mut(), crop_size, pyr_size);
                }
                self.sync_entry_cache(
                    device,
                    queue,
                    &mut entry,
                    EntryCacheSync {
                        crop_damaged,
                        existing_unchanged,
                        prev_cached_flag,
                    },
                    |view, params| self.progressive_blur_group(device, view, view, params),
                );
                self.progressive_filters.insert(id, entry);
            }
        }
    }

    pub(crate) fn view(&self) -> Option<&wgpu::TextureView> {
        self.frame.as_ref().map(|f| &f.view)
    }

    pub(crate) fn has_cached_output(&self, id: u64) -> bool {
        self.glass_filters
            .get(&id)
            .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
            || self
                .progressive_filters
                .get(&id)
                .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn wants_cache_populate(&self, id: u64) -> bool {
        self.glass_filters
            .get(&id)
            .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
            || self
                .progressive_filters
                .get(&id)
                .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn mark_cache_populated(&self, id: u64) {
        if let Some(entry) = self.glass_filters.get(&id)
            && entry.cached_output.is_some()
        {
            entry.cache_valid.set(true);
        }
        if let Some(entry) = self.progressive_filters.get(&id)
            && entry.cached_output.is_some()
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
        if let Some(glass) = &self.glass
            && let Some(entry) = self.glass_filters.get(&id)
        {
            return encode_cached_blit_pass(pass, &glass.cached_blit, entry, viewport_size);
        }
        if let Some(progressive) = &self.progressive
            && let Some(entry) = self.progressive_filters.get(&id)
        {
            return encode_cached_blit_pass(pass, &progressive.cached_blit, entry, viewport_size);
        }
        false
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
        let (Some(downsample_mip), Some(pyramid), Some(entry)) = (
            &self.downsample_mip,
            &self.pyramid,
            self.glass_filters.get(&id),
        ) else {
            return false;
        };
        run_pyramid_downsample_crop(
            encoder,
            downsample_mip,
            pyramid,
            entry.region.crop,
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
            (&self.glass, &self.pyramid, self.glass_filters.get(&id))
        else {
            return;
        };
        if entry.region.meter {
            let lowest_mip = entry.mip_steps.len() as u32;
            self.luma_meter.borrow_mut().record_copy(
                device,
                encoder,
                id,
                pyramid,
                lowest_mip,
                entry.region.crop,
                entry.region.shape_scissor,
            );
        }
        let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
        let scissor = entry.region.destination;
        pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        pass.set_pipeline(&glass.composite);
        pass.set_bind_group(0, &entry.composite_group, &[]);
        pass.draw(0..3, 0..1);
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
        let (Some(downsample_mip), Some(pyramid)) = (&self.downsample_mip, &self.pyramid) else {
            return;
        };
        if let (Some(glass), Some(entry)) = (&self.glass, self.glass_filters.get(&id)) {
            run_pyramid_downsample_crop(
                encoder,
                downsample_mip,
                pyramid,
                entry.region.crop,
                &entry.mip_steps,
                src_texture,
            );
            if entry.region.meter {
                let lowest_mip = entry.mip_steps.len() as u32;
                self.luma_meter.borrow_mut().record_copy(
                    device,
                    encoder,
                    id,
                    pyramid,
                    lowest_mip,
                    entry.region.crop,
                    entry.region.shape_scissor,
                );
            }
            encode_filter_composite(encoder, &glass.composite, entry, dst_view);
            return;
        }
        if let (Some(progressive), Some(entry)) =
            (&self.progressive, self.progressive_filters.get(&id))
        {
            run_pyramid_downsample_crop(
                encoder,
                downsample_mip,
                pyramid,
                entry.region.crop,
                &entry.mip_steps,
                src_texture,
            );
            encode_filter_composite(encoder, &progressive.composite, entry, dst_view);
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
    }
}
