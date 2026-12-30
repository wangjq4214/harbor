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

mod entry;
mod glass;
mod luma_meter;
mod progressive;
mod pyramid;
#[cfg(test)]
mod tests;

use self::{
    entry::{
        BYTES_PER_PIXEL, CACHED_OUTPUT_FLAG, CachedFilterOutput, FilterEntry, FilterPipelines,
        FilterRegion, FrameTarget, ProgressiveStripGpu, SizedView, bytes_match_ignoring_cached,
        cached_output_geometry, encode_cached_blit_pass, encode_filter_composite,
        progressive_required_mips, union_scissor,
    },
    glass::GlassRegion,
    luma_meter::LumaMeter,
    progressive::{ProgressiveBlurParams, ProgressiveBlurRegion},
    pyramid::{
        PyramidPool, build_mip_steps, pool_bounds, run_pyramid_downsample_crop, update_mip_steps,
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

struct CollectedRegions {
    prepared_filters: Vec<(u64, FilterRegion, Option<ProgressiveBlurRegion>)>,
    max_pyramid: (u32, u32),
    has_glass: bool,
    has_progressive: bool,
    needs_lens_content: bool,
}

struct EntryCacheSync {
    crop_damaged: bool,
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

    fn collect_regions(
        &mut self,
        viewport: &Viewport,
        items: &[SceneItem],
        auto_tone_darkness: &HashMap<u64, f32>,
    ) -> CollectedRegions {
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

        CollectedRegions {
            prepared_filters,
            max_pyramid,
            has_glass,
            has_progressive,
            needs_lens_content,
        }
    }

    fn ensure_shared_targets(
        &mut self,
        device: &wgpu::Device,
        viewport: &Viewport,
        has_direct_copy_source: bool,
        collected: &CollectedRegions,
    ) {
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

        if collected.has_glass {
            self.ensure_glass_pipelines(device);
        }
        if collected.has_progressive {
            self.ensure_progressive_pipelines(device);
        }
        self.ensure_pyramid(device, collected.max_pyramid);

        if collected.needs_lens_content {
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
    }

    fn sync_filter_entry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        mut region: FilterRegion,
        mut extra_strip_region: Option<ProgressiveBlurRegion>,
        is_crop_damaged: &impl Fn(u64, ScissorRect) -> bool,
    ) {
        let (pyr_size, pyr_mips, pyr_gen) = {
            let pyramid = self
                .pyramid
                .as_ref()
                .expect("pyramid exists for live backdrop filters");
            (pyramid.size, pyramid.mip_count, pyramid.generation)
        };
        let content_gen = self.lens_content_generation;
        let format = self.format;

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

        let (prev_cached_flag, existing_unchanged, extra_unchanged, rebuild_groups, rebuild_extra) =
            match self.filters.get(&id) {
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
        let crop_damaged =
            !existing_unchanged || !extra_unchanged || has_lens || is_crop_damaged(id, damage_crop);

        if rebuild_groups {
            let params = self.filters.remove(&id).map_or_else(
                || create_uniform_buffer(device, region.params_label(), region.params_size()),
                |existing| {
                    if existing.region.is_glass() == region.is_glass() {
                        existing.params
                    } else {
                        create_uniform_buffer(device, region.params_label(), region.params_size())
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
                                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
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
                                    resource: wgpu::BindingResource::Sampler(&self.mipmap_sampler),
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
        let collected = self.collect_regions(viewport, items, auto_tone_darkness);
        let live_ids: hashbrown::HashSet<u64> = collected
            .prepared_filters
            .iter()
            .map(|entry| entry.0)
            .collect();
        self.filters.retain(|id, _| live_ids.contains(id));
        self.luma_meter.borrow_mut().retain_ids(&live_ids);

        if collected.prepared_filters.is_empty() {
            self.frame = None;
            self.pyramid = None;
            self.lens_content = None;
            self.luma_meter.borrow_mut().clear();
            return;
        }

        self.ensure_shared_targets(device, viewport, has_direct_copy_source, &collected);

        for (id, region, extra_strip_region) in collected.prepared_filters {
            self.sync_filter_entry(
                device,
                queue,
                id,
                region,
                extra_strip_region,
                &is_crop_damaged,
            );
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
