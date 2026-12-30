use wgpu::util::DeviceExt;

use super::TerminalGpuAccess;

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
    pub(crate) fn from_viewport(viewport: &crate::render::RenderViewport) -> Self {
        Self::from_viewport_ext(viewport, 0, 0, 0, false, false)
    }

    pub(crate) fn from_viewport_ext(
        viewport: &crate::render::RenderViewport,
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
