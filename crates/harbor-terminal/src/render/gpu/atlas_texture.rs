/// Square GPU texture + sampler + bind group shared by `GpuGlyphAtlas` (R8) and `ColorGpu` (RGBA8).
pub(in crate::render) struct AtlasTexture {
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

    pub(in crate::render) fn new(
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

    pub(in crate::render) fn reset_side(&mut self, device: &wgpu::Device, side: u32) {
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
    pub(in crate::render) fn grow_side(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        new_side: u32,
    ) {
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

    pub(in crate::render) fn write_rect(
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
