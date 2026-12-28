use super::{BYTES_PER_PIXEL, begin_pass};
use crate::scene::primitive::ScissorRect;
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct MipDownsampleParams {
    pub(super) src_bounds: [f32; 4],
    pub(super) texel_step: [f32; 4],
}

pub(super) struct MipDownsampleStep {
    pub(super) params: wgpu::Buffer,
    pub(super) group: wgpu::BindGroup,
    pub(super) dst_active_size: (u32, u32),
}

pub(super) struct PyramidPool {
    pub(super) size: (u32, u32),
    pub(super) mip_count: u32,
    pub(super) texture: wgpu::Texture,
    pub(super) full_view: wgpu::TextureView,
    pub(super) mip_views: Vec<wgpu::TextureView>,
    pub(super) generation: u64,
}

impl PyramidPool {
    pub(super) fn vram_bytes(&self) -> u64 {
        let mut total = 0u64;
        for level in 0..self.mip_count {
            let (w, h) = mip_size_at(self.size, level);
            total += u64::from(w) * u64::from(h) * BYTES_PER_PIXEL;
        }
        total
    }
}

pub(super) fn mip_size_at(base: (u32, u32), level: u32) -> (u32, u32) {
    ((base.0 >> level).max(1), (base.1 >> level).max(1))
}

pub(super) fn pool_bounds(active: (u32, u32), pool: (u32, u32)) -> [f32; 4] {
    let pw = pool.0.max(1) as f32;
    let ph = pool.1.max(1) as f32;
    [
        active.0 as f32 / pw,
        active.1 as f32 / ph,
        0.5 / pw,
        0.5 / ph,
    ]
}

pub(super) fn pool_target_size(
    current: Option<(u32, u32)>,
    required: (u32, u32),
) -> Option<(u32, u32)> {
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

pub(super) fn build_mip_steps(
    device: &wgpu::Device,
    mip_layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    pyramid: &PyramidPool,
    crop_size: (u32, u32),
    active_mips: u32,
) -> Vec<MipDownsampleStep> {
    let mut mip_steps = Vec::with_capacity(active_mips.saturating_sub(1) as usize);
    for level in 1..active_mips {
        let step_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pyramid mip step params"),
            size: std::mem::size_of::<MipDownsampleParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let step_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop mip downsample bindings"),
            layout: mip_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &pyramid.mip_views[(level - 1) as usize],
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: step_buf.as_entire_binding(),
                },
            ],
        });
        mip_steps.push(MipDownsampleStep {
            params: step_buf,
            group: step_group,
            dst_active_size: mip_size_at(crop_size, level),
        });
    }
    mip_steps
}

pub(super) fn update_mip_steps(
    queue: &wgpu::Queue,
    mip_steps: &mut [MipDownsampleStep],
    crop_size: (u32, u32),
    pyr_size: (u32, u32),
) {
    for (idx, step) in mip_steps.iter_mut().enumerate() {
        let dst_level = (idx + 1) as u32;
        let src_level = idx as u32;
        let src_active = mip_size_at(crop_size, src_level);
        let src_tex = mip_size_at(pyr_size, src_level);
        let dst_active = mip_size_at(crop_size, dst_level);
        step.dst_active_size = dst_active;
        let mip_params = MipDownsampleParams {
            src_bounds: pool_bounds(src_active, src_tex),
            texel_step: [
                1.0 / src_tex.0.max(1) as f32,
                1.0 / src_tex.1.max(1) as f32,
                dst_active.0 as f32,
                dst_active.1 as f32,
            ],
        };
        queue.write_buffer(&step.params, 0, bytemuck::bytes_of(&mip_params));
    }
}

pub(super) fn run_pyramid_downsample_crop(
    encoder: &mut wgpu::CommandEncoder,
    downsample_mip: &wgpu::RenderPipeline,
    pyramid: &PyramidPool,
    crop: ScissorRect,
    mip_steps: &[MipDownsampleStep],
    src_texture: &wgpu::Texture,
) {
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
            texture: &pyramid.texture,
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
    for (idx, step) in mip_steps.iter().enumerate() {
        let dst_level = idx + 1;
        let (dw, dh) = step.dst_active_size;
        let mut pass = begin_pass(
            encoder,
            &pyramid.mip_views[dst_level],
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_viewport(0.0, 0.0, dw as f32, dh as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, dw, dh);
        pass.set_pipeline(downsample_mip);
        pass.set_bind_group(0, &step.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
