use wgpu::util::DeviceExt;

use super::TerminalGpuAccess;

// ── Shared vertex packing helpers ──────────────────────────────────────────

#[inline]
pub fn pack_unorm8x4(color: [f32; 4]) -> [u8; 4] {
    color.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

#[inline]
pub fn pack_unorm16x4(uv: [f32; 4]) -> [u16; 4] {
    uv.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)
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
pub(in crate::render) fn create_sized_vertex_buffer<T>(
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

/// Compact per-cell GPU instance for textured glyph quads (`28 B/cell` vs `48 B/cell`).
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
}

impl TexturedInstance {
    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm16x4, 2 => Unorm8x4];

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
        Self {
            rect: [left, top, right, bottom],
            uv_rect: pack_unorm16x4(uv),
            color: pack_unorm8x4(color),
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
pub(in crate::render) fn create_sized_instance_buffer<T>(
    device: &wgpu::Device,
    instance_count: usize,
) -> wgpu::Buffer {
    create_sized_vertex_buffer::<T>(device, instance_count)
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

/// Creates a vertex buffer from a slice of `TexturedVertex`. Uploads one
/// default vertex when the slice is empty (wgpu requires non-zero buffers);
/// the caller must set `vertex_count` to 0 to skip drawing.
#[cfg(test)]
pub fn create_vertex_buffer(device: &wgpu::Device, vertices: &[TexturedVertex]) -> wgpu::Buffer {
    create_vertex_buffer_from(device, vertices)
}

/// Row-local GPU buffer updater shared by sparse vertex layers.
pub(in crate::render) fn update_row_buffer<T: bytemuck::Pod + Default>(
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
