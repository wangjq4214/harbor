use wgpu::util::DeviceExt;

use crate::model::DirtyRange;
/// Upload operation selected for a dirty grid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadMode {
    None,
    Incremental,
    Full,
}

/// Pure upload decision, separated from wgpu so it can be tested headlessly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UploadPlan {
    pub mode: UploadMode,
    pub dirty_range_count: usize,
    pub dirty_cells: usize,
    pub dirty_bytes: usize,
    pub full_bytes: usize,
}

/// Chooses full writes when fragmented or broad damage makes them cheaper.
#[derive(Clone, Copy, Debug)]
pub struct UploadPolicy {
    full_upload_ratio: f64,
    max_incremental_ranges: usize,
}

impl Default for UploadPolicy {
    fn default() -> Self {
        Self {
            full_upload_ratio: 0.5,
            max_incremental_ranges: 64,
        }
    }
}

impl UploadPolicy {
    pub fn decide(
        self,
        rows: usize,
        cols: usize,
        bytes_per_cell: usize,
        dirty_ranges: &[DirtyRange],
        force_full: bool,
    ) -> UploadPlan {
        let dirty_cells = dirty_ranges.iter().fold(0usize, |total, range| {
            total.saturating_add(range.end_col.saturating_sub(range.start_col))
        });
        let dirty_bytes = dirty_cells.saturating_mul(bytes_per_cell);
        let full_bytes = rows.saturating_mul(cols).saturating_mul(bytes_per_cell);
        let mode = if force_full {
            UploadMode::Full
        } else if dirty_ranges.is_empty() {
            UploadMode::None
        } else {
            let ratio = if full_bytes == 0 {
                1.0
            } else {
                dirty_bytes as f64 / full_bytes as f64
            };
            if ratio >= self.full_upload_ratio || dirty_ranges.len() > self.max_incremental_ranges {
                UploadMode::Full
            } else {
                UploadMode::Incremental
            }
        };
        UploadPlan {
            mode,
            dirty_range_count: dirty_ranges.len(),
            dirty_cells,
            dirty_bytes,
            full_bytes,
        }
    }
}

/// Returns true only for the alpha mode supported by the terminal's current
/// straight-source blend pipelines. `PostMultiplied`, `Auto`, and `Inherit`
/// are intentionally excluded until a matching pipeline path is implemented.
pub const fn alpha_mode_supports_transparency(mode: wgpu::CompositeAlphaMode) -> bool {
    matches!(mode, wgpu::CompositeAlphaMode::PreMultiplied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(row: usize, start_col: usize, end_col: usize) -> DirtyRange {
        DirtyRange {
            row,
            start_col,
            end_col,
        }
    }

    #[test]
    fn should_only_allow_supported_compositing_mode_for_transparency() {
        use wgpu::CompositeAlphaMode::{Auto, Opaque, PostMultiplied, PreMultiplied};
        assert!(alpha_mode_supports_transparency(PreMultiplied));
        assert!(!alpha_mode_supports_transparency(PostMultiplied));
        assert!(!alpha_mode_supports_transparency(Auto));
        assert!(!alpha_mode_supports_transparency(Opaque));
        assert!(!alpha_mode_supports_transparency(
            wgpu::CompositeAlphaMode::Inherit
        ));
    }

    #[test]
    fn upload_policy_selects_none_incremental_and_full_uploads() {
        let policy = UploadPolicy::default();
        assert_eq!(policy.decide(2, 2, 4, &[], false).mode, UploadMode::None);
        assert_eq!(
            policy.decide(10, 10, 4, &[range(2, 1, 2)], false).mode,
            UploadMode::Incremental
        );
        assert_eq!(
            policy
                .decide(
                    10,
                    10,
                    4,
                    &[
                        range(0, 0, 10),
                        range(1, 0, 10),
                        range(2, 0, 10),
                        range(3, 0, 10),
                        range(4, 0, 10)
                    ],
                    false
                )
                .mode,
            UploadMode::Full
        );
    }

    #[test]
    fn upload_policy_uses_full_upload_for_fragmented_or_forced_damage() {
        let policy = UploadPolicy::default();
        let fragmented = (0..65).map(|row| range(row, 0, 1)).collect::<Vec<_>>();
        assert_eq!(
            policy.decide(100, 100, 4, &fragmented, false).mode,
            UploadMode::Full
        );
        assert_eq!(
            policy.decide(2, 2, 8, &[range(1, 1, 2)], true).mode,
            UploadMode::Full
        );
    }

    #[test]
    fn upload_policy_preserves_empty_zero_sized_and_saturated_accounting() {
        let policy = UploadPolicy::default();
        for force_full in [false, true] {
            assert_eq!(
                policy.decide(0, 0, 4, &[], force_full),
                UploadPlan {
                    mode: if force_full {
                        UploadMode::Full
                    } else {
                        UploadMode::None
                    },
                    dirty_range_count: 0,
                    dirty_cells: 0,
                    dirty_bytes: 0,
                    full_bytes: 0,
                }
            );
        }
        assert_eq!(
            policy.decide(0, 0, 4, &[range(0, 0, 0)], false).mode,
            UploadMode::Full
        );
        assert_eq!(
            policy.decide(10, 10, 0, &[range(0, 0, 1)], false).mode,
            UploadMode::Full
        );
        let plan = policy.decide(
            usize::MAX,
            2,
            4,
            &[range(0, 0, usize::MAX), range(1, 0, 2)],
            false,
        );
        assert_eq!(plan.mode, UploadMode::Full);
        assert_eq!(plan.dirty_range_count, 2);
        assert_eq!(plan.dirty_cells, usize::MAX);
        assert_eq!(plan.dirty_bytes, usize::MAX);
        assert_eq!(plan.full_bytes, usize::MAX);
        let ranges = vec![range(0, 0, 1); 64];
        assert_eq!(
            policy.decide(100, 100, 4, &ranges, false).mode,
            UploadMode::Incremental
        );
    }
}
/// Borrowed terminal GPU capabilities valid only for resource creation or one draw callback.
#[derive(Clone, Copy)]
pub struct TerminalGpuAccess<'frame> {
    device: &'frame wgpu::Device,
    queue: &'frame wgpu::Queue,
    format: wgpu::TextureFormat,
}

impl<'frame> TerminalGpuAccess<'frame> {
    pub fn new(
        device: &'frame wgpu::Device,
        queue: &'frame wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            device,
            queue,
            format,
        }
    }

    pub fn device(self) -> &'frame wgpu::Device {
        self.device
    }

    pub fn queue(self) -> &'frame wgpu::Queue {
        self.queue
    }

    pub const fn format(self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn upload_plan(
        self,
        rows: usize,
        cols: usize,
        bytes_per_cell: usize,
        dirty_ranges: &[DirtyRange],
        force_full: bool,
    ) -> UploadPlan {
        UploadPolicy::default().decide(rows, cols, bytes_per_cell, dirty_ranges, force_full)
    }

    pub fn write_buffer(self, buffer: &wgpu::Buffer, offset: wgpu::BufferAddress, data: &[u8]) {
        #[cfg(test)]
        super::observations::record_buffer_write(data.len());
        self.queue.write_buffer(buffer, offset, data);
    }
}

// ── Shared vertex packing helpers ──────────────────────────────────────────

#[inline]
pub fn pack_unorm8x4(color: [f32; 4]) -> [u8; 4] {
    color.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

#[inline]
pub fn pack_unorm16x4(uv: [f32; 4]) -> [u16; 4] {
    uv.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)
}

/// 80-byte GPU uniform shared by terminal instance layers so window/split
/// origin, surface-size, scroll-ring, and rounded-clip changes never rebuild
/// per-cell vertex buffers or allocate offscreen mask targets.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ViewportUniform {
    pub surface_size: [f32; 2],
    pub origin: [f32; 2],
    pub line_height: f32,
    pub rows: u32,
    pub cols: u32,
    pub ring_head: u32,
    pub clip_rect: [f32; 4],
    pub clip_radii: [f32; 4],
    /// `[has_rounded_clip, is_srgb_premul_bg, hard_edge, is_srgb_target]`
    pub flags: [u32; 4],
}

impl ViewportUniform {
    #[cfg(test)]
    pub(crate) fn from_viewport(viewport: &super::RenderViewport) -> Self {
        Self::from_viewport_ext(viewport, 0, 0, 0, false, false)
    }

    pub(crate) fn from_viewport_ext(
        viewport: &super::RenderViewport,
        rows: u32,
        cols: u32,
        ring_head: u32,
        is_srgb_premul_bg: bool,
        is_srgb_target: bool,
    ) -> Self {
        let (sw, sh) = viewport.surface_dimensions();
        let (has_clip, clip_rect, clip_radii) = match viewport.rounded_clip {
            Some((rect, radii)) => (1u32, rect, radii),
            None => (0u32, [0.0; 4], [0.0; 4]),
        };
        let hard_edge =
            u32::from(viewport.rounded_clip.is_some() && viewport.rounded_clip_hard_edge);
        Self {
            surface_size: [sw.max(1.0), sh.max(1.0)],
            origin: [viewport.allocation_origin.0, viewport.allocation_origin.1],
            line_height: viewport.line_height,
            rows,
            cols,
            ring_head,
            clip_rect,
            clip_radii,
            flags: [
                has_clip,
                u32::from(is_srgb_premul_bg),
                hard_edge,
                u32::from(is_srgb_target),
            ],
        }
    }
}

pub(crate) fn create_viewport_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terminal viewport uniform layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(
                    std::mem::size_of::<ViewportUniform>() as u64
                ),
            },
            count: None,
        }],
    })
}

pub(crate) struct ViewportUniformBuffer {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    uploaded: Option<ViewportUniform>,
}

impl ViewportUniformBuffer {
    #[cfg(test)]
    pub(crate) fn unclipped(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> Self {
        Self::new(device, layout, ViewportUniform::default())
    }

    pub(crate) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        initial: ViewportUniform,
    ) -> Self {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terminal viewport uniform"),
            contents: bytemuck::bytes_of(&initial),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terminal viewport uniform bind group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Self {
            buffer,
            bind_group,
            uploaded: Some(initial),
        }
    }

    pub(crate) fn sync_uniform(&mut self, gpu: TerminalGpuAccess<'_>, next: ViewportUniform) {
        if self.uploaded != Some(next) {
            gpu.queue()
                .write_buffer(&self.buffer, 0, bytemuck::bytes_of(&next));
            self.uploaded = Some(next);
        }
    }

    pub(crate) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }
}

/// Compact GPU vertex for solid-color quads (`12 B/vert` vs `24 B/vert`).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PackedColoredVertex {
    /// NDC position (x, y), range [-1, 1].
    pub position: [f32; 2],
    /// Per-vertex RGBA color packed as `Unorm8x4`.
    pub color: [u8; 4],
}

impl PackedColoredVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }

    #[inline]
    pub fn from_colored_vertex(v: ColoredVertex) -> Self {
        Self {
            position: v.position,
            color: pack_unorm8x4(v.color),
        }
    }

    pub fn from_pixel_rect(
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        color: [f32; 4],
        surf_w: f32,
        surf_h: f32,
    ) -> [Self; 6] {
        let packed = pack_unorm8x4(color);
        pixel_rect_positions(left, top, right, bottom, surf_w, surf_h).map(|position| Self {
            position,
            color: packed,
        })
    }
}

// ── Shared vertex type ────────────────────────────────────────────────────

/// GPU vertex for textured quads. Replaces both `text::Vertex` and
/// `cursor::CursorVertex`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TexturedVertex {
    /// NDC position (x, y), range [-1, 1].
    pub position: [f32; 2],
    /// Texture coordinates (u, v), range [0, 1].
    pub tex_coords: [f32; 2],
    /// Per-vertex RGBA tint, normalized [0, 1]. Glyph shader multiplies
    /// `glyph_alpha * color.a`, using `color.rgb` as the literal color.
    pub color: [f32; 4],
}

impl Default for TexturedVertex {
    fn default() -> Self {
        Self {
            position: [0.0; 2],
            tex_coords: [0.0; 2],
            color: [1.0; 4],
        }
    }
}

fn pixel_rect_positions(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    surf_w: f32,
    surf_h: f32,
) -> [[f32; 2]; 6] {
    let left = left / surf_w * 2.0 - 1.0;
    let right = right / surf_w * 2.0 - 1.0;
    let top = 1.0 - top / surf_h * 2.0;
    let bottom = 1.0 - bottom / surf_h * 2.0;
    [
        [left, top],
        [left, bottom],
        [right, bottom],
        [left, top],
        [right, bottom],
        [right, top],
    ]
}

impl TexturedVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];

    /// Returns the vertex buffer layout matching `TexturedVertex` memory layout.
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }

    /// Builds 6 vertices (two triangles) from a pixel-space rect, atlas UV
    /// rect, and tint color, transformed to clip space.
    ///
    /// # Parameters
    /// - `rect`: pixel-space rectangle `[left, top, right, bottom]`
    /// - `uv`: atlas sub-region UV rectangle `[uv_l, uv_t, uv_r, uv_b]`
    /// - `color`: RGBA tint to apply (shader multiplies alpha, uses rgb as literal)
    /// - `surface`: surface dimensions `(surf_w, surf_h)` (for pixel→NDC transform)
    pub fn from_pixel_rect(
        rect: [f32; 4],
        uv: [f32; 4],
        color: [f32; 4],
        surface: (f32, f32),
    ) -> [Self; 6] {
        let [left, top, right, bottom] = rect;
        let [uv_l, uv_t, uv_r, uv_b] = uv;
        let (surf_w, surf_h) = surface;
        let positions = pixel_rect_positions(left, top, right, bottom, surf_w, surf_h);
        let tex_coords = [
            [uv_l, uv_t],
            [uv_l, uv_b],
            [uv_r, uv_b],
            [uv_l, uv_t],
            [uv_r, uv_b],
            [uv_r, uv_t],
        ];
        std::array::from_fn(|index| Self {
            position: positions[index],
            tex_coords: tex_coords[index],
            color,
        })
    }
}

// ── ColoredVertex ──────────────────────────────────────────────────────────

/// GPU vertex for solid-color quads (background rects, decoration rects).
/// No texture coordinates — color is per-vertex.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ColoredVertex {
    /// NDC position (x, y), range [-1, 1].
    pub position: [f32; 2],
    /// Per-vertex RGBA color, normalized [0, 1].
    pub color: [f32; 4],
}

impl Default for ColoredVertex {
    fn default() -> Self {
        Self {
            position: [0.0; 2],
            color: [0.0; 4],
        }
    }
}

impl ColoredVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];

    /// Returns the vertex buffer layout matching `ColoredVertex` memory layout.
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }

    /// Builds 6 vertices (two triangles) from a pixel-space rect and a single
    /// color, transformed to clip space.
    pub fn from_pixel_rect(
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        color: [f32; 4],
        surf_w: f32,
        surf_h: f32,
    ) -> [Self; 6] {
        pixel_rect_positions(left, top, right, bottom, surf_w, surf_h)
            .map(|position| Self { position, color })
    }
}

mod colored_rows;
pub(super) use colored_rows::ColoredRows;

/// Grow-on-demand vertex buffer with an explicit draw count.
///
/// Retained quad layers all need the same buffer/capacity/count bookkeeping and
/// offset-0 upload. Keeping that policy here means one growth rule and one draw
/// path instead of one copy per layer.
pub(crate) struct VertexBuffer<T> {
    buffer: wgpu::Buffer,
    /// Capacity in vertices, never smaller than one so wgpu always has a buffer.
    capacity: usize,
    count: u32,
    _vertex: std::marker::PhantomData<T>,
}

impl<T: bytemuck::Pod> VertexBuffer<T> {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: create_sized_vertex_buffer::<T>(device, 1),
            capacity: 1,
            count: 0,
            _vertex: std::marker::PhantomData,
        }
    }

    /// Ensures room for `vertex_count` vertices without uploading anything.
    pub(crate) fn reserve(&mut self, device: &wgpu::Device, vertex_count: usize) {
        if vertex_count > self.capacity {
            self.buffer = create_sized_vertex_buffer::<T>(device, vertex_count);
            self.capacity = vertex_count;
        }
    }

    /// Uploads `vertices` from offset 0 and makes them the drawn range.
    pub(crate) fn write(&mut self, gpu: TerminalGpuAccess<'_>, vertices: &[T]) {
        self.reserve(gpu.device(), vertices.len());
        if !vertices.is_empty() {
            gpu.write_buffer(&self.buffer, 0, bytemuck::cast_slice(vertices));
        }
        self.count = vertices.len() as u32;
    }

    /// Keeps the allocation but stops drawing.
    pub(crate) fn clear(&mut self) {
        self.count = 0;
    }

    /// Vertices currently scheduled for drawing.
    #[cfg(test)]
    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        bind_group: Option<&wgpu::BindGroup>,
    ) {
        if self.count == 0 {
            return;
        }
        self.draw_range(pass, pipeline, bind_group, 0, self.count);
    }

    pub(crate) fn draw_range(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        bind_group: Option<&wgpu::BindGroup>,
        start: u32,
        count: u32,
    ) {
        if count == 0 {
            return;
        }
        pass.set_pipeline(pipeline);
        if let Some(bind_group) = bind_group {
            pass.set_bind_group(0, bind_group, &[]);
        }
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(start..start + count, 0..1);
    }
}

/// Uninitialized vertex storage: the CPU never stages a zero-filled array just to resize.
pub(super) fn create_sized_vertex_buffer<T>(
    device: &wgpu::Device,
    vertex_count: usize,
) -> wgpu::Buffer {
    let byte_len = vertex_count
        .max(1)
        .checked_mul(std::mem::size_of::<T>())
        .expect("vertex buffer size overflow");
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terminal vertex buffer"),
        size: byte_len as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Compact per-cell GPU instance for solid-color quads (`20 B/cell` vs `32 B/cell`).
///
/// Coordinates are stored relative to `viewport.allocation_origin` in physical pixels;
/// the vertex shader applies `ViewportUniform` to map to NDC.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ColoredInstance {
    /// Allocation-relative physical pixel bounds `[left, top, right, bottom]`.
    pub rect: [f32; 4],
    /// Per-instance RGBA color packed as `Unorm8x4`.
    pub color: [u8; 4],
}

impl ColoredInstance {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }

    #[inline]
    pub fn from_local_rect(left: f32, top: f32, right: f32, bottom: f32, color: [f32; 4]) -> Self {
        Self {
            rect: [left, top, right, bottom],
            color: pack_unorm8x4(color),
        }
    }

    #[cfg(test)]
    pub fn from_pixel_rect(
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        color: [f32; 4],
        origin_x: f32,
        origin_y: f32,
    ) -> Self {
        Self {
            rect: [
                left - origin_x,
                top - origin_y,
                right - origin_x,
                bottom - origin_y,
            ],
            color: pack_unorm8x4(color),
        }
    }
}

/// Compact per-cell GPU instance for textured glyph quads (`32 B/cell` vs `48 B/cell`).
///
/// Coordinates are stored relative to `viewport.allocation_origin` in physical pixels;
/// `uv_rect` is packed as `Unorm16x4` (0.03-texel accuracy even at 2048×2048).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TexturedInstance {
    /// Allocation-relative physical pixel bounds `[left, top, right, bottom]`.
    pub rect: [f32; 4],
    /// Normalized atlas UV bounds `[u0, v0, u1, v1]` packed as `Unorm16x4`.
    pub uv_rect: [u16; 4],
    /// Per-instance RGBA tint packed as `Unorm8x4`.
    pub color: [u8; 4],
    /// Horizontal top-edge shear in physical pixels (positive leans right for italic).
    pub shear: f32,
}

impl TexturedInstance {
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm16x4, 2 => Unorm8x4, 3 => Float32];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }

    #[inline]
    pub fn from_local_rect(
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        uv: [f32; 4],
        color: [f32; 4],
    ) -> Self {
        Self::from_local_rect_sheared(left, top, right, bottom, uv, color, 0.0)
    }

    #[inline]
    pub fn from_local_rect_sheared(
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        uv: [f32; 4],
        color: [f32; 4],
        shear: f32,
    ) -> Self {
        Self {
            rect: [left, top, right, bottom],
            uv_rect: pack_unorm16x4(uv),
            color: pack_unorm8x4(color),
            shear,
        }
    }
}

/// Creates a colored-instance GPU buffer initialized from `instances` (seeding one
/// degenerate instance when empty because wgpu buffers cannot have zero length).
#[cfg(test)]
pub fn create_colored_instance_buffer(
    device: &wgpu::Device,
    instances: &[ColoredInstance],
) -> wgpu::Buffer {
    create_vertex_buffer_from(device, instances)
}

/// Creates an uninitialized instance buffer of at least `instance_count` elements.
pub(super) fn create_sized_instance_buffer<T>(
    device: &wgpu::Device,
    instance_count: usize,
) -> wgpu::Buffer {
    create_sized_vertex_buffer::<T>(device, instance_count)
}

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

pub(super) fn create_colored_instance_pipeline(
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
    @location(3) shear: f32,         // horizontal top-edge italic shear (px)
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
    var corners = array<vec2<f32>, 4>(
        vec2<f32>(in.rect.x, in.rect.y),
        vec2<f32>(in.rect.x, in.rect.w),
        vec2<f32>(in.rect.z, in.rect.y),
        vec2<f32>(in.rect.z, in.rect.w),
    );
    corners[0].x += in.shear;
    corners[2].x += in.shear;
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
        let gamma = mix(0.78, 1.12, perceptual_luma);
        raw_alpha = pow(raw_alpha, gamma);
    }
    let alpha = raw_alpha * clip_alpha;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;

pub(super) fn create_glyph_instance_pipeline(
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

/// Creates a vertex buffer from a slice of `ColoredVertex`. Uploads one
/// default vertex when the slice is empty (wgpu requires non-zero buffers);
/// the caller must set `vertex_count` to 0 to skip drawing.
#[cfg(test)]
pub fn create_colored_vertex_buffer(
    device: &wgpu::Device,
    vertices: &[ColoredVertex],
) -> wgpu::Buffer {
    let packed: Vec<PackedColoredVertex> = vertices
        .iter()
        .copied()
        .map(PackedColoredVertex::from_colored_vertex)
        .collect();
    create_vertex_buffer_from(device, &packed)
}

/// Creates a vertex buffer from a slice of `PackedColoredVertex`.
pub fn create_packed_colored_vertex_buffer(
    device: &wgpu::Device,
    vertices: &[PackedColoredVertex],
) -> wgpu::Buffer {
    create_vertex_buffer_from(device, vertices)
}

/// Creates a vertex buffer initialized from `vertices`, seeding one default
/// vertex when empty because wgpu buffers cannot have zero length.
fn create_vertex_buffer_from<T: bytemuck::Pod + Default>(
    device: &wgpu::Device,
    vertices: &[T],
) -> wgpu::Buffer {
    let placeholder = [T::default()];
    let vertices = if vertices.is_empty() {
        &placeholder[..]
    } else {
        vertices
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("vertex buffer"),
        contents: bytemuck::cast_slice(vertices),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    })
}

/// Shared WGSL rounded-clip helper bound at `@group(1) @binding(0)` for textured/scrollbar shaders.
pub(super) const ROUNDED_CLIP_GROUP_1_WGSL: &str = r#"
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
pub(super) fn create_colored_quad_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::RenderPipeline {
    let viewport_layout = create_viewport_bind_group_layout(device);
    create_colored_quad_pipeline_with_viewport(device, format, &viewport_layout, label)
}

pub(super) fn create_colored_quad_pipeline_with_viewport(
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

/// Creates a vertex buffer from a slice of `TexturedVertex`. Uploads one
/// default vertex when the slice is empty (wgpu requires non-zero buffers);
/// the caller must set `vertex_count` to 0 to skip drawing.
#[cfg(test)]
pub fn create_vertex_buffer(device: &wgpu::Device, vertices: &[TexturedVertex]) -> wgpu::Buffer {
    create_vertex_buffer_from(device, vertices)
}

/// Row-local GPU buffer updater shared by sparse vertex layers.
pub(super) fn update_row_buffer<T: bytemuck::Pod + Default>(
    gpu: TerminalGpuAccess<'_>,
    buffer: &mut Option<VertexBuffer<T>>,
    old: &mut Vec<T>,
    new: &mut Vec<T>,
) -> usize {
    if bytemuck::cast_slice::<T, u8>(old) == bytemuck::cast_slice::<T, u8>(new) {
        new.clear();
        return 0;
    }
    let bytes = std::mem::size_of_val(new.as_slice());
    if new.is_empty() {
        *buffer = None;
    } else {
        buffer
            .get_or_insert_with(|| VertexBuffer::new(gpu.device()))
            .write(gpu, new);
    }
    std::mem::swap(old, new);
    new.clear();
    if old.is_empty() {
        *old = Vec::new();
    }
    bytes
}

/// Creates a standard textured quad render pipeline with the given WGSL shader and blend mode.
pub(super) fn textured_pipeline(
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
pub(super) fn textured_pipeline_with_vs(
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
pub(super) fn textured_pipeline_with_vs_and_viewport(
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
pub(super) fn with_error_scopes<T>(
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

/// Square GPU texture + sampler + bind group shared by `GpuGlyphAtlas` (R8) and `ColorGpu` (RGBA8).
pub(super) struct AtlasTexture {
    pub texture: wgpu::Texture,
    sampler: wgpu::Sampler,
    bind_group_layout: wgpu::BindGroupLayout,
    pub bind_group: wgpu::BindGroup,
    format: wgpu::TextureFormat,
    label: &'static str,
    side: u32,
}

impl AtlasTexture {
    fn create_texture_and_bind_group(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        format: wgpu::TextureFormat,
        label: &'static str,
        side: u32,
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (texture, bind_group)
    }

    pub(super) fn new(
        device: &wgpu::Device,
        bind_group_layout: wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        filter: wgpu::FilterMode,
        label: &'static str,
        side: u32,
    ) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(label),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: filter,
            min_filter: filter,
            ..Default::default()
        });
        let (texture, bind_group) = Self::create_texture_and_bind_group(
            device,
            &bind_group_layout,
            &sampler,
            format,
            label,
            side,
        );
        Self {
            texture,
            sampler,
            bind_group_layout,
            bind_group,
            format,
            label,
            side,
        }
    }

    pub(super) fn reset_side(&mut self, device: &wgpu::Device, side: u32) {
        let (texture, bind_group) = Self::create_texture_and_bind_group(
            device,
            &self.bind_group_layout,
            &self.sampler,
            self.format,
            self.label,
            side,
        );
        self.texture = texture;
        self.bind_group = bind_group;
        self.side = side;
    }

    /// Grows the texture on the GPU via `copy_texture_to_texture` without a CPU shadow buffer.
    pub(super) fn grow_side(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, new_side: u32) {
        if self.side >= new_side {
            return;
        }
        let old_side = self.side;
        let (new_texture, new_bind_group) = Self::create_texture_and_bind_group(
            device,
            &self.bind_group_layout,
            &self.sampler,
            self.format,
            self.label,
            new_side,
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("atlas gpu grow copy"),
        });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &new_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: old_side,
                height: old_side,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        self.texture = new_texture;
        self.bind_group = new_bind_group;
        self.side = new_side;
    }

    pub(super) fn write_rect(
        &self,
        queue: &wgpu::Queue,
        origin: [u32; 2],
        size: [u32; 2],
        bytes_per_row: u32,
        data: &[u8],
    ) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin[0],
                    y: origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(size[1]),
                offset: 0,
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
    }
}
