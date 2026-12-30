//! GPU texture cache and two-band (`z < 0`, `z >= 0`) clipped image layer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use wgpu::util::DeviceExt;

use crate::graphics::{DecodedImage, ImagePlacementDescriptor, PlacementZBand};
use crate::render::RenderViewport;

use super::gpu::{
    TerminalGpuAccess, TexturedVertex, VertexBuffer, create_texture_bind_group_layout,
    textured_pipeline,
};

/// Maximum GPU texture memory retained per pane `ImageLayer` (`128 MiB`).
pub const MAX_GPU_IMAGE_VRAM_BYTES: usize = 128 * 1024 * 1024;

const IMAGE_SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) color: vec4<f32>,
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tex_coords: vec2<f32>,
    @location(1) color: vec4<f32>,
}
@group(0) @binding(0) var image_tex: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.tex_coords = in.tex_coords;
    out.color = in.color;
    return out;
}
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    let c = textureSample(image_tex, image_sampler, in.tex_coords) * in.color;
    return vec4<f32>(c.rgb, c.a * clip_alpha);
}
"#;

/// Clipped physical-pixel rectangle and normalized UV coordinates for one placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClippedImageQuad {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

/// Computes pane-clipped physical-pixel quad bounds and adjusted UVs for `desc`.
pub(crate) fn compute_clipped_quad(
    desc: &ImagePlacementDescriptor,
    viewport: &RenderViewport,
) -> Option<ClippedImageQuad> {
    if viewport.cell_width <= 0.0
        || viewport.line_height <= 0.0
        || viewport.allocation_size.0 == 0
        || viewport.allocation_size.1 == 0
        || desc.image_width == 0
        || desc.image_height == 0
        || desc.cols == 0
        || desc.rows == 0
        || desc.src_width == 0
        || desc.src_height == 0
    {
        return None;
    }

    let pane_left = viewport.allocation_origin.0;
    let pane_top = viewport.allocation_origin.1;
    let pane_right = pane_left + viewport.allocation_size.0 as f32;
    let pane_bottom = pane_top + viewport.allocation_size.1 as f32;

    let grid_left = pane_left + viewport.padding;
    let grid_top = pane_top + viewport.padding;
    let origin_x = grid_left + desc.col as f32 * viewport.cell_width + desc.cell_x_offset as f32;
    let origin_y = grid_top + desc.row as f32 * viewport.line_height + desc.cell_y_offset as f32;
    let full_w = desc.cols as f32 * viewport.cell_width;
    let full_h = desc.rows as f32 * viewport.line_height;
    if full_w <= 0.0 || full_h <= 0.0 {
        return None;
    }

    let clip_left = (grid_left + desc.clip_col_start as f32 * viewport.cell_width).max(pane_left);
    let clip_top = (grid_top + desc.clip_row_start as f32 * viewport.line_height).max(pane_top);
    let clip_right = (grid_left + desc.clip_col_end as f32 * viewport.cell_width).min(pane_right);
    let clip_bottom = (grid_top + desc.clip_row_end as f32 * viewport.line_height).min(pane_bottom);

    let left = origin_x.max(clip_left);
    let top = origin_y.max(clip_top);
    let right = (origin_x + full_w).min(clip_right);
    let bottom = (origin_y + full_h).min(clip_bottom);

    if left >= right || top >= bottom {
        return None;
    }

    let inv_img_w = 1.0 / desc.image_width as f32;
    let inv_img_h = 1.0 / desc.image_height as f32;
    let src_u0 = desc.src_x as f32 * inv_img_w;
    let src_v0 = desc.src_y as f32 * inv_img_h;
    let src_u1 = desc
        .src_x
        .saturating_add(desc.src_width)
        .min(desc.image_width) as f32
        * inv_img_w;
    let src_v1 = desc
        .src_y
        .saturating_add(desc.src_height)
        .min(desc.image_height) as f32
        * inv_img_h;

    let u0 = src_u0 + (src_u1 - src_u0) * ((left - origin_x) / full_w);
    let v0 = src_v0 + (src_v1 - src_v0) * ((top - origin_y) / full_h);
    let u1 = src_u0 + (src_u1 - src_u0) * ((right - origin_x) / full_w);
    let v1 = src_v0 + (src_v1 - src_v0) * ((bottom - origin_y) / full_h);

    Some(ClippedImageQuad {
        left,
        top,
        right,
        bottom,
        u0,
        v0,
        u1,
        v1,
    })
}

struct CachedGpuTexture {
    revision: u64,
    vram_bytes: usize,
    last_used_tick: u64,
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

#[derive(Clone, Copy, Debug)]
struct ImageDrawCall {
    image_id: u32,
    vertex_start: u32,
    vertex_count: u32,
}

static NEXT_IMAGE_OWNER: AtomicU64 = AtomicU64::new(1);

/// Window-shared GPU texture cache with a `128 MiB` LRU eviction budget across panes.
pub(super) struct SharedImageCache {
    pipeline: Arc<wgpu::RenderPipeline>,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    vram_budget: usize,
    textures: HashMap<(u64, u32), CachedGpuTexture>,
    total_vram_bytes: usize,
    lru_tick: u64,
}

impl SharedImageCache {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, vram_budget: usize) -> Self {
        let bind_group_layout = create_texture_bind_group_layout(device);
        let pipeline = Arc::new(textured_pipeline(
            device,
            format,
            &bind_group_layout,
            IMAGE_SHADER,
            "fs_main",
            wgpu::BlendState::ALPHA_BLENDING,
            "kitty image pipeline",
        ));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kitty image sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            bind_group_layout,
            sampler,
            vram_budget,
            textures: HashMap::new(),
            total_vram_bytes: 0,
            lru_tick: 0,
        }
    }

    pub fn vram_bytes(&self) -> usize {
        self.total_vram_bytes
    }

    pub fn cached_texture_count(&self) -> usize {
        self.textures.len()
    }

    pub fn clear_owner(&mut self, owner_id: u64) {
        self.textures.retain(|&(id, _), tex| {
            let keep = id != owner_id;
            if !keep {
                self.total_vram_bytes = self.total_vram_bytes.saturating_sub(tex.vram_bytes);
            }
            keep
        });
    }

    pub fn retain_owner_images(&mut self, owner_id: u64, mut keep: impl FnMut(u32, u64) -> bool) {
        self.textures.retain(|&(owner, id), tex| {
            if owner != owner_id {
                return true;
            }
            let retained = keep(id, tex.revision);
            if !retained {
                self.total_vram_bytes = self.total_vram_bytes.saturating_sub(tex.vram_bytes);
            }
            retained
        });
    }

    /// Evicts least-recently-used textures until `total_vram_bytes <= target_budget`.
    /// Returns the total bytes freed.
    pub fn trim_to_budget(&mut self, target_budget: usize) -> usize {
        let before = self.total_vram_bytes;
        while self.total_vram_bytes > target_budget {
            if self.evict_lru_one().is_none() {
                break;
            }
        }
        before.saturating_sub(self.total_vram_bytes)
    }

    fn evict_lru_one(&mut self) -> Option<usize> {
        let victim_key = self
            .textures
            .iter()
            .min_by_key(|&(&k, tex)| (tex.last_used_tick, k))
            .map(|(&k, _)| k)?;
        let victim = self.textures.remove(&victim_key)?;
        self.total_vram_bytes = self.total_vram_bytes.saturating_sub(victim.vram_bytes);
        Some(victim.vram_bytes)
    }

    fn ensure_uploaded(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        owner_id: u64,
        image_id: u32,
        image_revision: u64,
        resolve_image: &mut impl FnMut(u32, u64) -> Option<Arc<DecodedImage>>,
    ) -> bool {
        let key = (owner_id, image_id);
        if let Some(existing) = self.textures.get_mut(&key)
            && existing.revision == image_revision
        {
            self.lru_tick = self.lru_tick.wrapping_add(1);
            existing.last_used_tick = self.lru_tick;
            return true;
        }

        let Some(decoded) = resolve_image(image_id, image_revision) else {
            return false;
        };
        if decoded.width == 0 || decoded.height == 0 {
            return false;
        }
        let needed_bytes = (decoded.width as usize)
            .saturating_mul(decoded.height as usize)
            .saturating_mul(4);
        if needed_bytes == 0
            || decoded.rgba.len() != needed_bytes
            || needed_bytes > self.vram_budget
        {
            return false;
        }

        if let Some(old) = self.textures.remove(&key) {
            self.total_vram_bytes = self.total_vram_bytes.saturating_sub(old.vram_bytes);
        }

        while self.total_vram_bytes.saturating_add(needed_bytes) > self.vram_budget {
            if self.evict_lru_one().is_none() {
                break;
            }
        }

        let texture = gpu.device().create_texture_with_data(
            gpu.queue(),
            &wgpu::TextureDescriptor {
                label: Some("kitty image texture"),
                size: wgpu::Extent3d {
                    width: decoded.width,
                    height: decoded.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if gpu.format().is_srgb() {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                } else {
                    wgpu::TextureFormat::Rgba8Unorm
                },
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &decoded.rgba,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kitty image bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        self.lru_tick = self.lru_tick.wrapping_add(1);
        self.total_vram_bytes += needed_bytes;
        self.textures.insert(
            key,
            CachedGpuTexture {
                revision: image_revision,
                vram_bytes: needed_bytes,
                last_used_tick: self.lru_tick,
                _texture: texture,
                bind_group,
            },
        );
        true
    }
}

/// GPU-resident Kitty static image layer referencing a shared `128 MiB` LRU texture cache
/// and owning deterministic below-text (`z < 0`) / above-text (`z >= 0`) draw passes.
pub struct ImageLayer {
    owner_id: u64,
    shared: Rc<RefCell<SharedImageCache>>,
    vertex_buffer: VertexBuffer<TexturedVertex>,
    below_draws: Vec<ImageDrawCall>,
    above_draws: Vec<ImageDrawCall>,
}

impl Drop for ImageLayer {
    fn drop(&mut self) {
        self.shared.borrow_mut().clear_owner(self.owner_id);
    }
}

impl ImageLayer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self::with_vram_budget(device, format, MAX_GPU_IMAGE_VRAM_BYTES)
    }

    pub fn with_vram_budget(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        vram_budget: usize,
    ) -> Self {
        let shared = Rc::new(RefCell::new(SharedImageCache::new(
            device,
            format,
            vram_budget,
        )));
        Self::new_shared(device, shared)
    }

    pub(super) fn new_shared(device: &wgpu::Device, shared: Rc<RefCell<SharedImageCache>>) -> Self {
        Self {
            owner_id: NEXT_IMAGE_OWNER.fetch_add(1, Ordering::Relaxed),
            shared,
            vertex_buffer: VertexBuffer::new(device),
            below_draws: Vec::new(),
            above_draws: Vec::new(),
        }
    }

    pub fn vram_bytes(&self) -> usize {
        self.shared.borrow().vram_bytes()
    }

    pub fn cached_texture_count(&self) -> usize {
        self.shared.borrow().cached_texture_count()
    }

    pub fn below_draw_count(&self) -> usize {
        self.below_draws.len()
    }

    pub fn above_draw_count(&self) -> usize {
        self.above_draws.len()
    }

    /// Drops this layer's GPU textures and pending draw calls immediately.
    pub fn clear(&mut self) {
        self.shared.borrow_mut().clear_owner(self.owner_id);
        self.below_draws.clear();
        self.above_draws.clear();
        self.vertex_buffer.clear();
    }

    /// Clears staged draw lists without dropping cached GPU textures (e.g. viewport change).
    pub fn invalidate_draws(&mut self) {
        self.below_draws.clear();
        self.above_draws.clear();
        self.vertex_buffer.clear();
    }

    /// Evicts any cached GPU texture for this pane whose `(image_id, revision)` is no longer retained.
    pub fn retain_images(&mut self, keep: impl FnMut(u32, u64) -> bool) {
        self.shared
            .borrow_mut()
            .retain_owner_images(self.owner_id, keep);
    }

    /// Uploads missing textures within the VRAM LRU budget and stages ordered quads.
    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        descriptors: &[ImagePlacementDescriptor],
        viewport: &RenderViewport,
        mut resolve_image: impl FnMut(u32, u64) -> Option<Arc<DecodedImage>>,
    ) {
        self.below_draws.clear();
        self.above_draws.clear();

        if descriptors.is_empty() {
            self.vertex_buffer.clear();
            return;
        }

        let surf_w = viewport.surface_size.0.max(1) as f32;
        let surf_h = viewport.surface_size.1.max(1) as f32;
        let mut vertices = Vec::with_capacity(descriptors.len() * 6);

        {
            let mut shared = self.shared.borrow_mut();
            for desc in descriptors {
                let Some(quad) = compute_clipped_quad(desc, viewport) else {
                    continue;
                };
                if !shared.ensure_uploaded(
                    gpu,
                    self.owner_id,
                    desc.image_id,
                    desc.image_revision,
                    &mut resolve_image,
                ) {
                    continue;
                }

                let vertex_start = vertices.len() as u32;
                vertices.extend_from_slice(&TexturedVertex::from_pixel_rect(
                    [quad.left, quad.top, quad.right, quad.bottom],
                    [quad.u0, quad.v0, quad.u1, quad.v1],
                    [1.0, 1.0, 1.0, 1.0],
                    (surf_w, surf_h),
                ));
                let call = ImageDrawCall {
                    image_id: desc.image_id,
                    vertex_start,
                    vertex_count: 6,
                };
                match desc.z_band {
                    PlacementZBand::BelowText => self.below_draws.push(call),
                    PlacementZBand::AboveText => self.above_draws.push(call),
                }
            }
        }

        if vertices.is_empty() {
            self.vertex_buffer.clear();
        } else {
            self.vertex_buffer.write(gpu, &vertices);
        }
    }

    /// Draws all `z < 0` placements (above cell backgrounds, below terminal text).
    pub fn draw_below_text(&self, pass: &mut wgpu::RenderPass) {
        self.draw_list(pass, &self.below_draws);
    }

    /// Draws all `z >= 0` placements (above terminal text and decorations).
    pub fn draw_above_text(&self, pass: &mut wgpu::RenderPass) {
        self.draw_list(pass, &self.above_draws);
    }

    fn draw_list(&self, pass: &mut wgpu::RenderPass, draws: &[ImageDrawCall]) {
        let shared = self.shared.borrow();
        for call in draws {
            let Some(tex) = shared.textures.get(&(self.owner_id, call.image_id)) else {
                continue;
            };
            self.vertex_buffer.draw_range(
                pass,
                &shared.pipeline,
                Some(&tex.bind_group),
                call.vertex_start,
                call.vertex_count,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalProjection;
    use crate::render::RenderTarget;
    use crate::render::TerminalRenderPipeline;
    use harbor_config::FontSettings;
    use harbor_text::{TextMetrics, load_system_fonts};

    fn sample_descriptor(
        image_id: u32,
        z_index: i32,
        origin: (i32, i32),
        span: (u32, u32),
        viewport: (u32, u32),
    ) -> ImagePlacementDescriptor {
        let (row, col) = origin;
        let (cols, rows) = span;
        let (v_rows, v_cols) = viewport;
        ImagePlacementDescriptor {
            image_id,
            image_revision: 1,
            placement_id: image_id,
            placement_order: u64::from(image_id),
            z_index,
            z_band: if z_index < 0 {
                PlacementZBand::BelowText
            } else {
                PlacementZBand::AboveText
            },
            row,
            col,
            cols,
            rows,
            cell_x_offset: 0,
            cell_y_offset: 0,
            src_x: 0,
            src_y: 0,
            src_width: 4,
            src_height: 4,
            image_width: 4,
            image_height: 4,
            clip_row_start: row.max(0).min(v_rows as i32) as u32,
            clip_row_end: row.saturating_add_unsigned(rows).max(0).min(v_rows as i32) as u32,
            clip_col_start: col.max(0).min(v_cols as i32) as u32,
            clip_col_end: col.saturating_add_unsigned(cols).max(0).min(v_cols as i32) as u32,
        }
    }

    #[test]
    fn clipped_quad_computes_exact_pane_bounds_and_uv_crop() {
        let mut viewport = RenderViewport::with_surface(10.0, 20.0, (40, 40), (100, 100));
        viewport.padding = 0.0;
        viewport.allocation_origin = (30.0, 20.0);
        // Placement at col=-1, cols=2 (half off left edge -> visible cols 0..1 inside pane)
        let desc = sample_descriptor(1, 0, (0, -1), (2, 1), (2, 4));
        let quad = compute_clipped_quad(&desc, &viewport).expect("clipped quad");
        assert_eq!(
            (quad.left, quad.top, quad.right, quad.bottom),
            (30.0, 20.0, 40.0, 40.0)
        );
        assert!((quad.u0 - 0.5).abs() < 1e-5);
        assert!((quad.u1 - 1.0).abs() < 1e-5);
        assert!((quad.v0 - 0.0).abs() < 1e-5);
        assert!((quad.v1 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn gpu_vram_budget_evicts_lru_textures_and_clear_reclaims_all() {
        let (device, queue) = crate::test_gpu::device();
        let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(MAX_GPU_IMAGE_VRAM_BYTES, 128 * 1024 * 1024);

        // Budget of 32 bytes fits two 2x2 RGBA (16-byte) textures; third evicts first.
        let mut layer = ImageLayer::with_vram_budget(&device, wgpu::TextureFormat::Rgba8Unorm, 32);
        let viewport = RenderViewport::with_surface(10.0, 20.0, (100, 100), (100, 100));
        let img1 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        });
        let img2 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: vec![128; 16],
        });
        let img3 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: vec![64; 16],
        });

        let d1 = sample_descriptor(1, -1, (0, 0), (1, 1), (5, 10));
        let d2 = sample_descriptor(2, 1, (0, 1), (1, 1), (5, 10));
        let d3 = sample_descriptor(3, 1, (0, 2), (1, 1), (5, 10));

        layer.prepare(
            gpu,
            &[d1.clone(), d2.clone()],
            &viewport,
            |id, _| match id {
                1 => Some(Arc::clone(&img1)),
                2 => Some(Arc::clone(&img2)),
                _ => None,
            },
        );
        assert_eq!(layer.vram_bytes(), 32);
        assert_eq!(layer.cached_texture_count(), 2);
        assert_eq!(layer.below_draw_count(), 1);
        assert_eq!(layer.above_draw_count(), 1);

        // Touch image 1 then upload image 3 -> image 2 is LRU victim.
        layer.prepare(gpu, &[d1, d3], &viewport, |id, _| match id {
            1 => Some(Arc::clone(&img1)),
            3 => Some(Arc::clone(&img3)),
            _ => None,
        });
        assert_eq!(layer.vram_bytes(), 32);
        assert_eq!(layer.cached_texture_count(), 2);
        let shared = layer.shared.borrow();
        assert!(shared.textures.contains_key(&(layer.owner_id, 1)));
        assert!(!shared.textures.contains_key(&(layer.owner_id, 2)));
        assert!(shared.textures.contains_key(&(layer.owner_id, 3)));
        drop(shared);

        layer.clear();
        assert_eq!(layer.vram_bytes(), 0);
        assert_eq!(layer.cached_texture_count(), 0);
        assert_eq!(layer.below_draw_count(), 0);
        assert_eq!(layer.above_draw_count(), 0);
    }

    #[test]
    fn pipeline_renders_below_text_behind_glyphs_and_above_text_in_front_and_clips_pane() {
        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let gpu = TerminalGpuAccess::new(&device, &queue, format);
        let fonts = load_system_fonts(&FontSettings::default()).expect("system fonts");
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());

        let mut term = crate::Terminal::new_headless(4, 8);
        // Write opaque block glyphs in row 0 col 0 and row 0 col 2.
        term.put_str("\u{2588} \u{2588}");

        let pad = harbor_config::TEXT_PADDING;
        let surface_w = (pad * 2.0 + metrics.cell_width * 10.0).ceil() as u32;
        let surface_h = (pad * 2.0 + metrics.line_height * 4.0).ceil() as u32;
        let pane_w = (pad + metrics.cell_width * 6.0).ceil() as u32;
        let pane_h = (pad + metrics.line_height * 3.0).ceil() as u32;
        let target = crate::test_gpu::readback::target(
            &device,
            "kitty-zorder",
            surface_w,
            surface_h,
            format,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let mut proj: TerminalProjection = term
            .read_update(std::time::Instant::now())
            .projection()
            .clone();
        // Image 1 (red) z=-1 covers col 0..2; Image 2 (green) z=0 covers col 2..8 (clipped at pane col 6).
        let red = Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255],
        });
        let green = Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![0, 255, 0, 255],
        });
        let d_below = ImagePlacementDescriptor {
            src_width: 1,
            src_height: 1,
            image_width: 1,
            image_height: 1,
            ..sample_descriptor(1, -1, (0, 0), (2, 1), (4, 8))
        };
        let d_above = ImagePlacementDescriptor {
            src_width: 1,
            src_height: 1,
            image_width: 1,
            image_height: 1,
            ..sample_descriptor(2, 0, (0, 2), (6, 1), (4, 8))
        };
        proj.image_placements = vec![d_below, d_above].into();

        let mut pipeline =
            TerminalRenderPipeline::new(gpu, (surface_w, surface_h), fonts, metrics, &proj)
                .expect("pipeline");
        let viewport = RenderViewport::from_target(
            RenderTarget::new((0.0, 0.0), (pane_w, pane_h), (surface_w, surface_h)),
            &metrics,
        );
        assert!(pipeline.sync_viewport(viewport, false));
        assert!(pipeline.prepare(gpu, &proj, false));
        pipeline.prepare_images(gpu, &proj.image_placements, |id, _| match id {
            1 => Some(Arc::clone(&red)),
            2 => Some(Arc::clone(&green)),
            _ => None,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kitty zorder test pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pipeline.draw(&mut pass);
        }
        let pixels = crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        );

        let sample = |x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * surface_w + x) * 4) as usize;
            [
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ]
        };

        let mid_y = (pad + metrics.line_height * 0.5) as u32;
        // Col 1 (blank cell over red z=-1) is pure red.
        let col1_x = (pad + metrics.cell_width * 1.5) as u32;
        assert_eq!(sample(col1_x, mid_y), [255, 0, 0, 255]);
        // Col 0 (block glyph over red z=-1) is drawn ABOVE red (not red).
        let col0_x = (pad + metrics.cell_width * 0.5) as u32;
        assert_ne!(sample(col0_x, mid_y), [255, 0, 0, 255]);
        // Col 2 (block glyph under green z=0) is overwritten by green.
        let col2_x = (pad + metrics.cell_width * 2.5) as u32;
        assert_eq!(sample(col2_x, mid_y), [0, 255, 0, 255]);
        // Col 7 (outside pane_w = 6 cells) is clipped (remains black/clear).
        let col7_x = (pad + metrics.cell_width * 7.5) as u32;
        assert_eq!(sample(col7_x, mid_y), [0, 0, 0, 255]);
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn srgb_target_preserves_kitty_image_midtone_bytes() {
        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let gpu = TerminalGpuAccess::new(&device, &queue, format);
        let fonts = load_system_fonts(&FontSettings::default()).expect("system fonts");
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());

        let term = crate::Terminal::new_headless(2, 4);
        let pad = harbor_config::TEXT_PADDING;
        let surface_w = (pad * 2.0 + metrics.cell_width * 4.0).ceil() as u32;
        let surface_h = (pad * 2.0 + metrics.line_height * 2.0).ceil() as u32;
        let target = crate::test_gpu::readback::target(
            &device,
            "kitty-srgb-midtone",
            surface_w,
            surface_h,
            format,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let mut proj: TerminalProjection = term
            .read_update(std::time::Instant::now())
            .projection()
            .clone();
        let midtone = Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![30, 30, 46, 255],
        });
        let desc = ImagePlacementDescriptor {
            src_width: 1,
            src_height: 1,
            image_width: 1,
            image_height: 1,
            ..sample_descriptor(1, 0, (0, 0), (2, 1), (2, 4))
        };
        proj.image_placements = vec![desc].into();

        let mut pipeline =
            TerminalRenderPipeline::new(gpu, (surface_w, surface_h), fonts, metrics, &proj)
                .expect("pipeline");
        assert!(pipeline.prepare(gpu, &proj, false));
        pipeline.prepare_images(gpu, &proj.image_placements, |id, _| {
            (id == 1).then(|| Arc::clone(&midtone))
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kitty srgb midtone pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pipeline.draw(&mut pass);
        }
        let pixels = crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        );
        let x = (pad + metrics.cell_width * 0.5) as u32;
        let y = (pad + metrics.line_height * 0.5) as u32;
        let idx = ((y * surface_w + x) * 4) as usize;
        let px = [
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        ];
        assert!(
            px[0].abs_diff(30) <= 1
                && px[1].abs_diff(30) <= 1
                && px[2].abs_diff(46) <= 1
                && px[3] == 255,
            "expected sRGB midtone (30, 30, 46, 255) without double gamma, got {px:?}"
        );
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_trim_to_budget_frees_vram_and_prepare_reuploads_cleanly() {
        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let gpu = TerminalGpuAccess::new(&device, &queue, format);

        let mut layer = ImageLayer::with_vram_budget(&device, format, 64);
        let viewport = RenderViewport::with_surface(10.0, 20.0, (100, 100), (100, 100));
        let img1 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: [255, 0, 0, 255].repeat(4),
        });
        let img2 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: [0, 255, 0, 255].repeat(4),
        });
        let img3 = Arc::new(DecodedImage {
            width: 2,
            height: 2,
            rgba: [0, 0, 255, 255].repeat(4),
        });
        let resolve = |id: u32, _: u64| match id {
            1 => Some(Arc::clone(&img1)),
            2 => Some(Arc::clone(&img2)),
            3 => Some(Arc::clone(&img3)),
            _ => None,
        };

        let d1 = sample_descriptor(1, 1, (0, 0), (1, 1), (5, 10));
        let d2 = sample_descriptor(2, 1, (0, 1), (1, 1), (5, 10));
        let d3 = sample_descriptor(3, 1, (0, 2), (1, 1), (5, 10));
        layer.prepare(
            gpu,
            &[d1.clone(), d2.clone(), d3.clone()],
            &viewport,
            resolve,
        );
        assert_eq!(layer.vram_bytes(), 48);
        assert_eq!(layer.cached_texture_count(), 3);

        // Soft trim to 20 bytes evicts oldest entries (img1, img2), leaving img3 (16 bytes).
        let freed = layer.shared.borrow_mut().trim_to_budget(20);
        assert_eq!(freed, 32);
        assert_eq!(layer.vram_bytes(), 16);
        assert_eq!(layer.cached_texture_count(), 1);
        assert!(
            layer
                .shared
                .borrow()
                .textures
                .contains_key(&(layer.owner_id, 3))
        );

        // Trim to 0 (window minimize) frees all remaining GPU texture VRAM.
        let freed_all = layer.shared.borrow_mut().trim_to_budget(0);
        assert_eq!(freed_all, 16);
        assert_eq!(layer.vram_bytes(), 0);
        assert_eq!(layer.cached_texture_count(), 0);

        // Restore: prepare re-uploads visible placements cleanly.
        layer.prepare(gpu, &[d1, d2, d3], &viewport, resolve);
        assert_eq!(layer.vram_bytes(), 48);
        assert_eq!(layer.cached_texture_count(), 3);
        assert_eq!(layer.above_draw_count(), 3);
    }
}
