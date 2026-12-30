use crate::model::DirtyRange;

mod atlas_texture;
mod colored_rows;
mod pipelines;
mod upload_policy;
mod vertices;
mod viewport_uniform;

pub(super) use atlas_texture::AtlasTexture;
pub(super) use colored_rows::ColoredRows;
pub use pipelines::create_texture_bind_group_layout;
pub(super) use pipelines::{
    ROUNDED_CLIP_GROUP_1_WGSL, create_colored_instance_pipeline, create_colored_quad_pipeline,
    create_glyph_instance_pipeline, textured_pipeline, textured_pipeline_with_vs,
    with_error_scopes,
};
pub use upload_policy::{UploadMode, UploadPlan, UploadPolicy};
pub(crate) use vertices::VertexBuffer;
pub use vertices::{
    ColoredInstance, ColoredVertex, PackedColoredVertex, TexturedInstance, TexturedVertex,
    create_packed_colored_vertex_buffer, pack_unorm8x4,
};
#[cfg(test)]
pub use vertices::{
    create_colored_instance_buffer, create_colored_vertex_buffer, create_vertex_buffer,
    pack_unorm16x4,
};
pub(super) use vertices::{
    create_sized_instance_buffer, create_sized_vertex_buffer, update_row_buffer,
};
pub(crate) use viewport_uniform::{
    ViewportUniform, ViewportUniformBuffer, create_viewport_bind_group_layout,
};

/// Returns true only for the alpha mode supported by the terminal's current
/// straight-source blend pipelines. `PostMultiplied`, `Auto`, and `Inherit`
/// are intentionally excluded until a matching pipeline path is implemented.
pub const fn alpha_mode_supports_transparency(mode: wgpu::CompositeAlphaMode) -> bool {
    matches!(mode, wgpu::CompositeAlphaMode::PreMultiplied)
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
