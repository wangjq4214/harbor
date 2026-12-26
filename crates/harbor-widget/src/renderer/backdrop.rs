//! Encoder-level local filters. Backgrounds are captured at their paint-order
//! boundary, never by replaying external callbacks or sampling an active attachment.
use super::{Viewport, pack_active_clips};
use crate::{
    BorderRadius, ClipBehavior,
    layout::Point,
    scene::{
        SceneItem,
        primitive::{ExternalDrawContext, Primitive, ScissorRect},
    },
};
use bytemuck::{Pod, Zeroable};
use hashbrown::HashMap;
use wgpu::util::DeviceExt;

const BYTES_PER_PIXEL: u64 = 4;
const BLUR_EPSILON: f32 = 0.001;
const MAX_PRECOMPUTED_TAPS: usize = 48;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    crop: [f32; 4],
    shape: [f32; 4],
    radii: [f32; 4],
    settings: [f32; 4],
    material: [f32; 4], // physical fill sigma, signed frost mix, highlight, shade
    tone: [f32; 4],
    clip_rect0: [f32; 4],
    clip_radii0: [f32; 4],
    clip_rect1: [f32; 4],
    clip_radii1: [f32; 4],
    clip_meta: [u32; 4], // count, modes, flags (1 material, 2 sRGB, 4 frost_downsampled, 8 blur_downsampled)
    pool_bounds: [f32; 4],
    blur_bounds: [f32; 4],
    frost_bounds: [f32; 4],
    blur_h_bounds: [f32; 4],
    frost_h_bounds: [f32; 4],
    blur_params: [f32; 4], // blur_sigma_texels, frost_sigma_texels, blur_w, blur_h
    frost_dims: [f32; 4],  // frost_w, frost_h, dest_origin_x, dest_origin_y
    tap_counts: [u32; 4],  // blur_tap_count, frost_tap_count, 0, 0
    center_weights: [f32; 4], // blur_center_weight, frost_center_weight, 0, 0
    blur_taps: [[f32; 4]; 24],
    frost_taps: [[f32; 4]; 24],
}

/// Precomputes normalized linear-paired Gaussian `(offset_texels, weight)` taps on the CPU
/// so fragment shaders avoid per-pixel `exp()` on integrated GPUs.
/// Returns `(tap_count, center_weight, packed_taps)`; `tap_count == 0` signals fallback to
/// the shader's analytic loop for extreme radii beyond `MAX_PRECOMPUTED_TAPS * 2`.
fn precompute_gaussian_taps(requested_sigma: f32) -> (u32, f32, [[f32; 4]; 24]) {
    let mut packed = [[0.0f32; 4]; 24];
    let sigma = requested_sigma.max(0.001);
    let radius = (sigma * 3.0).ceil() as i32;
    let tap_count = ((radius + 1) / 2).max(0) as usize;
    if radius <= 0 || tap_count > MAX_PRECOMPUTED_TAPS {
        return (0, 1.0, packed);
    }
    let mut raw = [(0.0f32, 0.0f32); MAX_PRECOMPUTED_TAPS];
    let mut weight_sum = 1.0f32;
    let mut out_len = 0usize;
    let mut i = 1i32;
    while i <= radius {
        let a = i as f32 / sigma;
        let b = (i + 1) as f32 / sigma;
        let first = (-0.5 * a * a).exp();
        let second = if i + 1 <= radius {
            (-0.5 * b * b).exp()
        } else {
            0.0
        };
        let weight = first + second;
        if weight > 0.0 {
            let distance = (i as f32 * first + (i + 1) as f32 * second) / weight;
            raw[out_len] = (distance, weight);
            out_len += 1;
            weight_sum += 2.0 * weight;
        }
        i += 2;
    }
    if out_len == 0 {
        return (0, 1.0, packed);
    }
    let inv_sum = 1.0 / weight_sum;
    for (idx, &(dist, weight)) in raw[..out_len].iter().enumerate() {
        let slot = idx / 2;
        let base = (idx % 2) * 2;
        packed[slot][base] = dist;
        packed[slot][base + 1] = weight * inv_sum;
    }
    (out_len as u32, inv_sum, packed)
}

fn blur_downsample_factor(sigma: f32, crop: (u32, u32)) -> u32 {
    if sigma >= 6.0 && crop.0 >= 32 && crop.1 >= 32 {
        2
    } else {
        1
    }
}

fn frost_downsample_factor(fill_sigma: f32, crop: (u32, u32)) -> u32 {
    if fill_sigma >= 12.0 && crop.0 >= 64 && crop.1 >= 64 {
        4
    } else if fill_sigma >= 6.0 && crop.0 >= 32 && crop.1 >= 32 {
        2
    } else {
        1
    }
}

fn pool_bounds(active: (u32, u32), pool: (u32, u32)) -> [f32; 4] {
    let pw = pool.0.max(1) as f32;
    let ph = pool.1.max(1) as f32;
    [
        active.0 as f32 / pw,
        active.1 as f32 / ph,
        0.5 / pw,
        0.5 / ph,
    ]
}

fn downsampled_size(crop: (u32, u32), factor: u32) -> (u32, u32) {
    (
        crop.0.div_ceil(factor).max(1),
        crop.1.div_ceil(factor).max(1),
    )
}

fn pool_target_size(current: Option<(u32, u32)>, required: (u32, u32)) -> Option<(u32, u32)> {
    match current {
        None => Some(required),
        Some(cur) if required.0 > cur.0 || required.1 > cur.1 => {
            Some((cur.0.max(required.0), cur.1.max(required.1)))
        }
        Some(cur) => {
            let cur_area = u64::from(cur.0) * u64::from(cur.1);
            let req_area = u64::from(required.0) * u64::from(required.1);
            (cur_area > req_area.saturating_mul(4)).then_some(required)
        }
    }
}

struct Region {
    crop: ScissorRect,
    destination: ScissorRect,
    params: Params,
}

impl Region {
    fn new(item: &SceneItem, viewport: &Viewport) -> Option<Self> {
        let (rect, sigma, corner_radii, refraction, material) = match item.primitive {
            Primitive::Backdrop {
                rect,
                sigma,
                corner_radii,
                refraction,
                material,
            } => (rect, sigma, corner_radii, refraction, material),
            _ => return None,
        };
        if !viewport.is_drawable()
            || !viewport.scale_factor.is_finite()
            || viewport.scale_factor <= 0.0
            || !sigma.is_finite()
            || sigma < 0.0
            || (material.is_none() && sigma == 0.0 && !refraction.enabled())
        {
            return None;
        }
        let radius = BorderRadius::only(
            corner_radii[0],
            corner_radii[1],
            corner_radii[2],
            corner_radii[3],
        )
        .ok()?;
        // RoundedClip validates endpoints as well as radii and dimensions.
        let shape =
            crate::scene::clip::RoundedClip::new(rect, radius, ClipBehavior::AntiAlias).ok()?;
        let size = rect.size();
        let frost = material.map_or([0.0; 2], |m| m.frost());
        let rim = material.map_or([0.0; 2], |m| m.rim());
        let fill_sigma = (f64::from(frost[0]) * f64::from(viewport.scale_factor)).min(f64::from(
            viewport.physical_size.0.max(viewport.physical_size.1),
        )) as f32;
        if !size.width.is_finite() || !size.height.is_finite() {
            return None;
        }
        let mut destination = ExternalDrawContext::compute_scissor(
            rect,
            viewport.scale_factor,
            viewport.physical_size,
        );
        for clip in &item.clips {
            if clip.behavior() != ClipBehavior::None {
                destination = destination.intersect(&ExternalDrawContext::compute_scissor(
                    clip.rect(),
                    viewport.scale_factor,
                    viewport.physical_size,
                ));
            }
        }
        if destination.is_empty() {
            return None;
        }
        let sigma = (f64::from(sigma.min(64.0)) * f64::from(viewport.scale_factor)).min(f64::from(
            viewport.physical_size.0.max(viewport.physical_size.1),
        )) as f32;
        // Expand the sampled crop, not the destination. Clamp before integer
        // arithmetic so even extreme finite scales cannot overflow dimensions.
        let displacement = f64::from(refraction.displacement()) * f64::from(viewport.scale_factor);
        let support = (f64::from(sigma.max(fill_sigma)) * 3.0 + displacement)
            .ceil()
            .min(f64::from(u32::MAX)) as u32;
        let x = destination.x.saturating_sub(support);
        let y = destination.y.saturating_sub(support);
        let right = destination
            .x
            .saturating_add(destination.width)
            .saturating_add(support)
            .min(viewport.physical_size.0);
        let bottom = destination
            .y
            .saturating_add(destination.height)
            .saturating_add(support)
            .min(viewport.physical_size.1);
        let crop = ScissorRect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        };
        let clips = pack_active_clips(&item.clips, Point::ZERO);
        Some(Self {
            crop,
            destination,
            params: Params {
                crop: [x as f32, y as f32, crop.width as f32, crop.height as f32],
                shape: [
                    rect.min.x,
                    rect.min.y,
                    rect.size().width,
                    rect.size().height,
                ],
                radii: shape.radii().as_array(),
                settings: [
                    sigma,
                    viewport.scale_factor,
                    refraction.width().min(size.width.min(size.height) * 0.5),
                    refraction.displacement(),
                ],
                clip_rect0: clips.clip_rect0,
                clip_radii0: clips.clip_radii0,
                clip_rect1: clips.clip_rect1,
                clip_radii1: clips.clip_radii1,
                material: [fill_sigma, frost[1], rim[0], rim[1]],
                tone: material.map_or([0.0, 1.0, 0.0, 1.0], |m| m.tone()),
                clip_meta: [
                    clips.clip_meta[0],
                    clips.clip_meta[1],
                    clips.clip_meta[2],
                    u32::from(material.is_some()),
                ],
                pool_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_bounds: [1.0, 1.0, 0.0, 0.0],
                frost_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_h_bounds: [1.0, 1.0, 0.0, 0.0],
                frost_h_bounds: [1.0, 1.0, 0.0, 0.0],
                blur_params: [sigma, fill_sigma, crop.width as f32, crop.height as f32],
                frost_dims: [
                    crop.width as f32,
                    crop.height as f32,
                    (destination.x & !1) as f32,
                    (destination.y & !1) as f32,
                ],
                tap_counts: [0; 4],
                center_weights: [1.0, 1.0, 0.0, 0.0],
                blur_taps: [[0.0; 4]; 24],
                frost_taps: [[0.0; 4]; 24],
            },
        })
    }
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

struct BackdropPool {
    snapshot_size: (u32, u32),
    snapshot: wgpu::Texture,
    snapshot_view: wgpu::TextureView,
    // Blur and frost H->V passes run serially, so a single horizontal scratch target suffices.
    shared_horizontal: Option<SizedView>,
    blur_vertical: Option<SizedView>,
    frost_vertical: Option<SizedView>,
    generation: u64,
}

impl BackdropPool {
    fn vram_bytes(&self) -> u64 {
        u64::from(self.snapshot_size.0) * u64::from(self.snapshot_size.1) * BYTES_PER_PIXEL
            + self
                .shared_horizontal
                .as_ref()
                .map_or(0, SizedView::vram_bytes)
            + self.blur_vertical.as_ref().map_or(0, SizedView::vram_bytes)
            + self
                .frost_vertical
                .as_ref()
                .map_or(0, SizedView::vram_bytes)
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

struct FilterEntry {
    params: wgpu::Buffer,
    pool_generation: u64,
    needs_blur: bool,
    blur_factor: u32,
    needs_frost: bool,
    frost_factor: u32,
    blur_size: (u32, u32),
    frost_size: (u32, u32),
    blur_down_group: Option<wgpu::BindGroup>,
    horizontal_group: Option<wgpu::BindGroup>,
    vertical_group: Option<wgpu::BindGroup>,
    frost_down_group: Option<wgpu::BindGroup>,
    frost_h_group: Option<wgpu::BindGroup>,
    frost_v_group: Option<wgpu::BindGroup>,
    composite_group: wgpu::BindGroup,
    cached_output: Option<CachedFilterOutput>,
    cache_valid: std::cell::Cell<bool>,
    region: Region,
}

pub(crate) struct BackdropRenderer {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    downsample2_blur: wgpu::RenderPipeline,
    downsample2_frost: wgpu::RenderPipeline,
    horizontal: wgpu::RenderPipeline,
    vertical: wgpu::RenderPipeline,
    downsample4: wgpu::RenderPipeline,
    fill_horizontal: wgpu::RenderPipeline,
    fill_vertical: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    composite_cached: wgpu::RenderPipeline,
    cached_blit: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    frame: Option<FrameTarget>,
    pool: Option<BackdropPool>,
    pool_generation: u64,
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

impl BackdropRenderer {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("local backdrop layout"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("local backdrop pipelines"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("local backdrop shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("backdrop.wgsl").into()),
        });
        let pipeline = |entry| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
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
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("local backdrop clamp sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            format,
            layout,
            sampler,
            downsample2_blur: pipeline("fs_downsample2_blur"),
            downsample2_frost: pipeline("fs_downsample2_frost"),
            horizontal: pipeline("fs_horizontal"),
            vertical: pipeline("fs_vertical"),
            downsample4: pipeline("fs_downsample4"),
            fill_horizontal: pipeline("fs_fill_horizontal"),
            fill_vertical: pipeline("fs_fill_vertical"),
            composite: pipeline("fs_composite"),
            composite_cached: pipeline("fs_composite_cached"),
            cached_blit: pipeline("fs_cached_blit"),
            blit: pipeline("fs_blit"),
            frame: None,
            pool: None,
            pool_generation: 0,
            filters: HashMap::new(),
        }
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

    fn group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        original: &wgpu::TextureView,
        fill: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("retained local backdrop bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(fill),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(original),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn next_generation(&mut self) -> u64 {
        self.pool_generation = self.pool_generation.wrapping_add(1);
        self.pool_generation
    }

    fn ensure_pool(
        &mut self,
        device: &wgpu::Device,
        max_snapshot: (u32, u32),
        max_blur: Option<(u32, u32)>,
        max_frost: Option<(u32, u32)>,
    ) {
        let max_horizontal = match (max_blur, max_frost) {
            (Some(b), Some(f)) => Some((b.0.max(f.0), b.1.max(f.1))),
            (Some(b), None) => Some(b),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        };
        let snap_realloc =
            pool_target_size(self.pool.as_ref().map(|p| p.snapshot_size), max_snapshot);
        let h_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.shared_horizontal.as_ref().map(|h| h.size));
        let h_realloc = max_horizontal.and_then(|req| pool_target_size(h_cur, req));
        let h_drop = max_horizontal.is_none() && h_cur.is_some();

        let blur_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.blur_vertical.as_ref().map(|b| b.size));
        let blur_realloc = max_blur.and_then(|req| pool_target_size(blur_cur, req));
        let blur_drop = max_blur.is_none() && blur_cur.is_some();

        let frost_cur = self
            .pool
            .as_ref()
            .and_then(|p| p.frost_vertical.as_ref().map(|f| f.size));
        let frost_realloc = max_frost.and_then(|req| pool_target_size(frost_cur, req));
        let frost_drop = max_frost.is_none() && frost_cur.is_some();

        let changed = snap_realloc.is_some()
            || h_realloc.is_some()
            || h_drop
            || blur_realloc.is_some()
            || blur_drop
            || frost_realloc.is_some()
            || frost_drop;
        if !changed {
            return;
        }
        let next_gen = self.next_generation();
        if let Some(size) = snap_realloc {
            let snapshot = self.texture(
                device,
                size,
                wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let snapshot_view = snapshot.create_view(&Default::default());
            if let Some(pool) = &mut self.pool {
                pool.snapshot_size = size;
                pool.snapshot = snapshot;
                pool.snapshot_view = snapshot_view;
            } else {
                self.pool = Some(BackdropPool {
                    snapshot_size: size,
                    snapshot,
                    snapshot_view,
                    shared_horizontal: None,
                    blur_vertical: None,
                    frost_vertical: None,
                    generation: next_gen,
                });
            }
        }
        let shared_horizontal = if h_drop {
            None
        } else if let Some(size) = h_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.shared_horizontal.take())
        };
        let blur_vertical = if blur_drop {
            None
        } else if let Some(size) = blur_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.blur_vertical.take())
        };
        let frost_vertical = if frost_drop {
            None
        } else if let Some(size) = frost_realloc {
            Some(self.sized_view(device, size))
        } else {
            self.pool.as_mut().and_then(|p| p.frost_vertical.take())
        };
        let pool = self.pool.as_mut().expect("pool initialized above");
        pool.shared_horizontal = shared_horizontal;
        pool.blur_vertical = blur_vertical;
        pool.frost_vertical = frost_vertical;
        pool.generation = next_gen;
    }

    pub(crate) fn trim(&mut self) {
        self.frame = None;
        self.pool = None;
        self.filters.clear();
    }

    pub(crate) fn vram_bytes(&self) -> u64 {
        let cached: u64 = self
            .filters
            .values()
            .filter_map(|f| f.cached_output.as_ref().map(CachedFilterOutput::vram_bytes))
            .sum();
        self.frame.as_ref().map_or(0, FrameTarget::vram_bytes)
            + self.pool.as_ref().map_or(0, BackdropPool::vram_bytes)
            + cached
    }

    pub(crate) fn filter_region(&self, id: u64) -> Option<(ScissorRect, ScissorRect, bool)> {
        self.filters
            .get(&id)
            .map(|f| (f.region.crop, f.region.destination, f.cache_valid.get()))
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &Viewport,
        items: &[SceneItem],
        has_direct_copy_source: bool,
        is_crop_damaged: impl Fn(u64, ScissorRect) -> bool,
    ) {
        let mut prepared = Vec::new();
        let mut max_snapshot = (0u32, 0u32);
        let mut max_blur: Option<(u32, u32)> = None;
        let mut max_frost: Option<(u32, u32)> = None;

        for item in items {
            let Some(mut region) = Region::new(item, viewport) else {
                continue;
            };
            if self.format.is_srgb() {
                region.params.clip_meta[3] |= 2;
            }
            let crop_size = (region.crop.width, region.crop.height);
            max_snapshot = (
                max_snapshot.0.max(crop_size.0),
                max_snapshot.1.max(crop_size.1),
            );

            let sigma = region.params.settings[0];
            let needs_blur = sigma > BLUR_EPSILON;
            let blur_factor = if needs_blur {
                blur_downsample_factor(sigma, crop_size)
            } else {
                1
            };
            if needs_blur && blur_factor > 1 {
                region.params.clip_meta[3] |= 8;
            }
            let blur_size = downsampled_size(crop_size, blur_factor);
            if needs_blur {
                max_blur = Some(match max_blur {
                    Some(cur) => (cur.0.max(blur_size.0), cur.1.max(blur_size.1)),
                    None => blur_size,
                });
            }

            let fill_sigma = region.params.material[0];
            let needs_frost = fill_sigma > 0.0 && region.params.material[1] != 0.0;
            let frost_factor = if needs_frost {
                frost_downsample_factor(fill_sigma, crop_size)
            } else {
                1
            };
            if needs_frost && frost_factor > 1 {
                region.params.clip_meta[3] |= 4;
            }
            let frost_size = downsampled_size(crop_size, frost_factor);
            if needs_frost {
                max_frost = Some(match max_frost {
                    Some(cur) => (cur.0.max(frost_size.0), cur.1.max(frost_size.1)),
                    None => frost_size,
                });
            }

            prepared.push((
                item.id,
                region,
                needs_blur,
                blur_factor,
                blur_size,
                needs_frost,
                frost_factor,
                frost_size,
            ));
        }

        let live_ids: hashbrown::HashSet<u64> = prepared.iter().map(|entry| entry.0).collect();
        self.filters.retain(|id, _| live_ids.contains(id));

        if prepared.is_empty() {
            self.frame = None;
            self.pool = None;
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
            let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("backdrop blit params"),
                contents: bytemuck::bytes_of(&Params::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let blit_group = self.group(device, &view, &view, &view, &params);
            self.frame = Some(FrameTarget {
                size: viewport.physical_size,
                texture,
                view,
                blit_group,
            });
        }

        self.ensure_pool(device, max_snapshot, max_blur, max_frost);

        let pool = self.pool.as_ref().expect("pool exists for live filters");
        let snap_size = pool.snapshot_size;
        let h_pool_size = pool.shared_horizontal.as_ref().map(|h| h.size);
        let blur_pool_size = pool.blur_vertical.as_ref().map(|b| b.size);
        let frost_pool_size = pool.frost_vertical.as_ref().map(|f| f.size);
        let pool_gen = pool.generation;

        for (
            id,
            mut region,
            needs_blur,
            blur_factor,
            blur_size,
            needs_frost,
            frost_factor,
            frost_size,
        ) in prepared
        {
            let crop_size = (region.crop.width, region.crop.height);
            let snap_bounds = pool_bounds(crop_size, snap_size);
            region.params.pool_bounds = snap_bounds;
            region.params.blur_bounds = if needs_blur {
                pool_bounds(blur_size, blur_pool_size.expect("blur pool exists"))
            } else {
                snap_bounds
            };
            region.params.frost_bounds = if needs_frost {
                pool_bounds(frost_size, frost_pool_size.expect("frost pool exists"))
            } else {
                snap_bounds
            };
            region.params.blur_h_bounds = if needs_blur {
                pool_bounds(blur_size, h_pool_size.expect("shared horizontal exists"))
            } else {
                snap_bounds
            };
            region.params.frost_h_bounds = if needs_frost {
                pool_bounds(frost_size, h_pool_size.expect("shared horizontal exists"))
            } else {
                snap_bounds
            };
            let blur_sigma_texels = region.params.settings[0] / blur_factor as f32;
            let frost_sigma_texels = region.params.material[0] / frost_factor as f32;
            region.params.blur_params = [
                blur_sigma_texels,
                frost_sigma_texels,
                blur_size.0 as f32,
                blur_size.1 as f32,
            ];
            let (even_origin, _, _) = cached_output_geometry(region.destination);
            region.params.frost_dims = [
                frost_size.0 as f32,
                frost_size.1 as f32,
                even_origin.0 as f32,
                even_origin.1 as f32,
            ];
            let (blur_tap_count, blur_center_weight, blur_taps) = if needs_blur {
                precompute_gaussian_taps(blur_sigma_texels)
            } else {
                (0, 1.0, [[0.0; 4]; 24])
            };
            let (frost_tap_count, frost_center_weight, frost_taps) = if needs_frost {
                precompute_gaussian_taps(frost_sigma_texels)
            } else {
                (0, 1.0, [[0.0; 4]; 24])
            };
            region.params.tap_counts = [blur_tap_count, frost_tap_count, 0, 0];
            region.params.center_weights = [blur_center_weight, frost_center_weight, 0.0, 0.0];
            region.params.blur_taps = blur_taps;
            region.params.frost_taps = frost_taps;

            let existing_unchanged = self.filters.get(&id).is_some_and(|f| {
                f.pool_generation == pool_gen
                    && f.needs_blur == needs_blur
                    && f.blur_factor == blur_factor
                    && f.needs_frost == needs_frost
                    && f.frost_factor == frost_factor
                    && f.region.crop == region.crop
                    && f.region.destination == region.destination
                    && bytemuck::bytes_of(&f.region.params) == bytemuck::bytes_of(&region.params)
            });
            let crop_damaged = !existing_unchanged || is_crop_damaged(id, region.crop);

            let rebuild_groups = self.filters.get(&id).is_none_or(|f| {
                f.pool_generation != pool_gen
                    || f.needs_blur != needs_blur
                    || f.blur_factor != blur_factor
                    || f.needs_frost != needs_frost
                    || f.frost_factor != frost_factor
            });
            if rebuild_groups {
                let params = match self.filters.remove(&id) {
                    Some(existing) => existing.params,
                    None => device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("per-filter backdrop params"),
                        size: std::mem::size_of::<Params>() as u64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                };
                let snapshot_view = &pool.snapshot_view;
                let shared_h_view = pool.shared_horizontal.as_ref().map(|h| &h.view);
                let (blur_down_group, horizontal_group, vertical_group, composite_source) =
                    if needs_blur {
                        let blur_v = &pool.blur_vertical.as_ref().expect("blur pool exists").view;
                        let h_view = shared_h_view.expect("shared horizontal exists");
                        let blur_down = blur_factor > 1;
                        let down_group = blur_down.then(|| {
                            self.group(device, snapshot_view, snapshot_view, snapshot_view, &params)
                        });
                        let h_src = if blur_down { blur_v } else { snapshot_view };
                        (
                            down_group,
                            Some(self.group(device, h_src, snapshot_view, snapshot_view, &params)),
                            Some(self.group(device, h_view, snapshot_view, snapshot_view, &params)),
                            blur_v,
                        )
                    } else {
                        (None, None, None, snapshot_view)
                    };
                let (frost_down_group, frost_h_group, frost_v_group, composite_fill) =
                    if needs_frost {
                        let frost_v = &pool
                            .frost_vertical
                            .as_ref()
                            .expect("frost pool exists")
                            .view;
                        let h_view = shared_h_view.expect("shared horizontal exists");
                        let frost_down = frost_factor > 1;
                        let down_group = frost_down.then(|| {
                            self.group(device, snapshot_view, snapshot_view, snapshot_view, &params)
                        });
                        let h_src = if frost_down { frost_v } else { snapshot_view };
                        (
                            down_group,
                            Some(self.group(device, h_src, snapshot_view, snapshot_view, &params)),
                            Some(self.group(device, h_view, snapshot_view, snapshot_view, &params)),
                            frost_v,
                        )
                    } else {
                        (None, None, None, snapshot_view)
                    };
                let composite_group = self.group(
                    device,
                    composite_source,
                    snapshot_view,
                    composite_fill,
                    &params,
                );
                self.filters.insert(
                    id,
                    FilterEntry {
                        params,
                        pool_generation: pool_gen,
                        needs_blur,
                        blur_factor,
                        needs_frost,
                        frost_factor,
                        blur_size,
                        frost_size,
                        blur_down_group,
                        horizontal_group,
                        vertical_group,
                        frost_down_group,
                        frost_h_group,
                        frost_v_group,
                        composite_group,
                        cached_output: None,
                        cache_valid: std::cell::Cell::new(false),
                        region,
                    },
                );
            } else {
                let entry = self.filters.get_mut(&id).expect("filter exists");
                entry.blur_size = blur_size;
                entry.frost_size = frost_size;
                entry.region = region;
            }
            let alloc_cached = if crop_damaged {
                None
            } else {
                let entry = &self.filters[&id];
                if !entry.cache_valid.get() {
                    let dest = entry.region.destination;
                    let (_, _, cache_size) = cached_output_geometry(dest);
                    (dest.width > 0
                        && dest.height > 0
                        && entry
                            .cached_output
                            .as_ref()
                            .is_none_or(|c| c.size != cache_size))
                    .then(|| (cache_size, entry.params.clone()))
                } else {
                    None
                }
            };
            let newly_allocated_cache = alloc_cached.map(|(dest_size, params)| {
                let texture = self.texture(
                    device,
                    dest_size,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                );
                let view = texture.create_view(&Default::default());
                let blit_group = self.group(device, &view, &view, &view, &params);
                CachedFilterOutput {
                    size: dest_size,
                    view,
                    blit_group,
                }
            });
            let entry = self.filters.get_mut(&id).expect("filter exists");
            if crop_damaged {
                // Release cached output on animated/damaged backdrops so live scrolling pays zero extra VRAM.
                entry.cached_output = None;
                entry.cache_valid.set(false);
            } else if let Some(cached) = newly_allocated_cache {
                entry.cached_output = Some(cached);
            }
            if !existing_unchanged {
                queue.write_buffer(&entry.params, 0, bytemuck::bytes_of(&entry.region.params));
            }
        }
    }

    pub(crate) fn view(&self) -> Option<&wgpu::TextureView> {
        self.frame.as_ref().map(|f| &f.view)
    }

    pub(crate) fn has_cached_output(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn wants_cache_populate(&self, id: u64) -> bool {
        self.filters
            .get(&id)
            .is_some_and(|e| !e.cache_valid.get() && e.cached_output.is_some())
    }

    pub(crate) fn mark_cache_populated(&self, id: u64) {
        if let Some(entry) = self.filters.get(&id)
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
        let Some(entry) = self.filters.get(&id) else {
            return false;
        };
        let Some(cached) = &entry.cached_output else {
            return false;
        };
        let scissor = entry.region.destination;
        pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        pass.set_pipeline(&self.cached_blit);
        pass.set_bind_group(0, &cached.blit_group, &[]);
        pass.draw(0..3, 0..1);
        pass.set_scissor_rect(0, 0, viewport_size.0, viewport_size.1);
        true
    }

    fn run_blur_and_frost(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pool: &BackdropPool,
        entry: &FilterEntry,
        src_texture: &wgpu::Texture,
    ) {
        let crop = entry.region.crop;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: src_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: crop.x,
                    y: crop.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &pool.snapshot,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: crop.width,
                height: crop.height,
                depth_or_array_layers: 1,
            },
        );
        if entry.needs_blur
            && let (Some(h_view), Some(v_view)) = (&pool.shared_horizontal, &pool.blur_vertical)
        {
            let (bw, bh) = entry.blur_size;
            if entry.blur_factor > 1
                && let Some(group) = &entry.blur_down_group
            {
                let mut pass = begin_pass(
                    encoder,
                    &v_view.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, bw as f32, bh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, bw, bh);
                pass.set_pipeline(&self.downsample2_blur);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            for (view, pipeline, group) in [
                (&h_view.view, &self.horizontal, &entry.horizontal_group),
                (&v_view.view, &self.vertical, &entry.vertical_group),
            ] {
                if let Some(group) = group {
                    let mut pass =
                        begin_pass(encoder, view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                    pass.set_viewport(0.0, 0.0, bw as f32, bh as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, bw, bh);
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        if entry.needs_frost
            && let (Some(h_view), Some(v_view)) = (&pool.shared_horizontal, &pool.frost_vertical)
        {
            let (fw, fh) = entry.frost_size;
            if entry.frost_factor > 1
                && let Some(group) = &entry.frost_down_group
            {
                let down_pipeline = if entry.frost_factor == 4 {
                    &self.downsample4
                } else {
                    &self.downsample2_frost
                };
                let mut pass = begin_pass(
                    encoder,
                    &v_view.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, fw, fh);
                pass.set_pipeline(down_pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            for (view, pipeline, group) in [
                (&h_view.view, &self.fill_horizontal, &entry.frost_h_group),
                (&v_view.view, &self.fill_vertical, &entry.frost_v_group),
            ] {
                if let Some(group) = group {
                    let mut pass =
                        begin_pass(encoder, view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                    pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, fw, fh);
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
    }

    pub(crate) fn filter(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        target_texture: Option<&wgpu::Texture>,
        target_view: &wgpu::TextureView,
    ) {
        let (Some(pool), Some(entry)) = (&self.pool, self.filters.get(&id)) else {
            return;
        };
        let (src_texture, dst_view) = match &self.frame {
            Some(frame) => (&frame.texture, &frame.view),
            None => match target_texture {
                Some(texture) => (texture, target_view),
                None => return,
            },
        };
        self.run_blur_and_frost(encoder, pool, entry, src_texture);
        if let Some(cached) = &entry.cached_output {
            let (_, (px, py), (cw, ch)) = cached_output_geometry(entry.region.destination);
            let mut pass = begin_pass(
                encoder,
                &cached.view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            pass.set_viewport(0.0, 0.0, cw as f32, ch as f32, 0.0, 1.0);
            pass.set_scissor_rect(
                px,
                py,
                entry.region.destination.width,
                entry.region.destination.height,
            );
            pass.set_pipeline(&self.composite_cached);
            pass.set_bind_group(0, &entry.composite_group, &[]);
            pass.draw(0..3, 0..1);
        } else {
            let mut pass = begin_pass(encoder, dst_view, wgpu::LoadOp::Load);
            let scissor = entry.region.destination;
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pass.set_pipeline(&self.composite);
            pass.set_bind_group(0, &entry.composite_group, &[]);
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
    use crate::layout::{Rect, Size};

    #[test]
    fn precompute_gaussian_taps_normalizes_and_falls_back_beyond_limit() {
        let (count, center, taps) = precompute_gaussian_taps(8.0);
        assert!(count > 0 && count <= MAX_PRECOMPUTED_TAPS as u32);
        let mut total = center;
        for i in 0..count as usize {
            let slot = i / 2;
            let base = (i % 2) * 2;
            assert!(taps[slot][base] > 0.0);
            total += 2.0 * taps[slot][base + 1];
        }
        assert!(
            (total - 1.0).abs() < 1e-5,
            "gaussian weights must sum to 1, got {total}"
        );

        let (fallback_count, _, _) = precompute_gaussian_taps(40.0);
        assert_eq!(fallback_count, 0);
    }

    #[test]
    fn downsample_and_pool_helpers_follow_thresholds_and_bounds() {
        assert_eq!(blur_downsample_factor(5.9, (64, 64)), 1);
        assert_eq!(blur_downsample_factor(6.0, (31, 64)), 1);
        assert_eq!(blur_downsample_factor(6.0, (32, 32)), 2);

        assert_eq!(frost_downsample_factor(5.9, (128, 128)), 1);
        assert_eq!(frost_downsample_factor(6.0, (32, 32)), 2);
        assert_eq!(frost_downsample_factor(12.0, (63, 64)), 2);
        assert_eq!(frost_downsample_factor(12.0, (64, 64)), 4);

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
    fn material_support_uses_broader_sigma_and_never_expands_the_clip_destination() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            primitive: Primitive::backdrop_material(
                Rect::from_min_size(Point::new(100.0, 100.0), Size::new(20.0, 10.0)),
                2.0,
                [2.0; 4],
                crate::EdgeRefraction::new(64.0, 4.0).unwrap(),
                crate::BackdropMaterial::new(
                    10.0,
                    -0.3,
                    crate::BackdropTone {
                        offset: 0.12,
                        slope: -0.34,
                        quadratic: 0.56,
                        saturation: 0.78,
                    },
                    crate::BackdropRim {
                        highlight: 0.3,
                        shade: 0.2,
                    },
                )
                .unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let r = Region::new(&item, &Viewport::new(400, 400, scale)).unwrap();
            assert_eq!(r.destination.x, (100.0 * scale) as u32);
            assert_eq!(r.crop.x, (66.0 * scale) as u32);
            assert_eq!(r.params.material, [10.0 * scale, -0.3, 0.3, 0.2]);
            assert_eq!(r.params.tone, [0.12, -0.34, 0.56, 0.78]);
            assert_eq!(r.params.settings, [2.0 * scale, scale, 5.0, 4.0]);
            assert_eq!(r.params.clip_meta[3], 1);
        }
    }

    #[test]
    fn capped_named_material_is_packed_at_the_renderer_boundary() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            primitive: Primitive::backdrop_material(
                Rect::from_min_size(Point::new(200.0, 200.0), Size::new(200.0, 200.0)),
                64.0,
                [12.0; 4],
                crate::EdgeRefraction::new(f32::MAX, f32::MAX).unwrap(),
                crate::BackdropMaterial::new(
                    f32::MAX,
                    -f32::MAX,
                    crate::BackdropTone {
                        offset: -f32::MAX,
                        slope: f32::MAX,
                        quadratic: -f32::MAX,
                        saturation: f32::MAX,
                    },
                    crate::BackdropRim {
                        highlight: f32::MAX,
                        shade: f32::MAX,
                    },
                )
                .unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let r = Region::new(&item, &Viewport::new(1000, 1000, scale)).unwrap();
            assert_eq!(r.params.material, [64.0 * scale, -1.0, 1.0, 1.0]);
            assert_eq!(r.params.tone, [-2.0, 2.0, -2.0, 2.0]);
            assert_eq!(r.params.settings, [64.0 * scale, scale, 64.0, 32.0]);
            assert_eq!(r.params.clip_meta[3], 1);
        }
    }

    #[test]
    fn refraction_expands_sample_support_only_and_clamps_small_shape_band() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            primitive: Primitive::backdrop_refract(
                Rect::from_min_size(Point::new(30.0, 30.0), Size::new(20.0, 10.0)),
                2.0,
                [2.0; 4],
                crate::EdgeRefraction::new(64.0, 4.0).unwrap(),
            ),
        };
        for scale in [1.0, 1.5, 2.0] {
            let region = Region::new(&item, &Viewport::new(200, 200, scale)).unwrap();
            assert_eq!(region.destination.x, (30.0 * scale) as u32);
            assert_eq!(region.crop.x, (20.0 * scale) as u32);
            assert_eq!(region.params.settings, [2.0 * scale, scale, 5.0, 4.0]);
        }
    }

    #[test]
    fn bounds_sample_support_without_expanding_destination() {
        let item = SceneItem {
            id: 1,
            paint_order: 0,
            clips: vec![],
            primitive: Primitive::backdrop_blur(
                Rect::from_min_size(Point::new(2.0, 4.0), Size::new(20.0, 10.0)),
                3.0,
                [2.0; 4],
            ),
        };
        let region = Region::new(&item, &Viewport::new(100, 80, 2.0)).unwrap();
        assert_eq!(
            (
                region.destination.x,
                region.destination.y,
                region.destination.width,
                region.destination.height
            ),
            (4, 8, 40, 20)
        );
        assert_eq!(
            (
                region.crop.x,
                region.crop.y,
                region.crop.width,
                region.crop.height
            ),
            (0, 0, 62, 46)
        );
        assert!(Region::new(&item, &Viewport::new(0, 80, 1.0)).is_none());
    }

    #[test]
    fn invalid_and_offscreen_regions_allocate_no_targets() {
        let viewport = Viewport::new(32, 32, 1.5);
        for (origin, size, sigma) in [
            (Point::ZERO, Size::ZERO, 2.0),
            (Point::new(-50.0, -50.0), Size::new(2.0, 2.0), 2.0),
            (Point::ZERO, Size::new(20.0, 20.0), f32::NAN),
            (Point::ZERO, Size::new(20.0, 20.0), -1.0),
            (Point::new(f32::NAN, 0.0), Size::new(20.0, 20.0), 2.0),
            (
                Point::new(-f32::MAX, 0.0),
                Size::new(f32::INFINITY, 20.0),
                2.0,
            ),
        ] {
            let item = SceneItem {
                id: 1,
                paint_order: 0,
                clips: vec![],
                primitive: Primitive::backdrop_blur(
                    Rect::from_min_size(origin, size),
                    sigma,
                    [0.0; 4],
                ),
            };
            assert!(Region::new(&item, &viewport).is_none());
        }
    }
}
