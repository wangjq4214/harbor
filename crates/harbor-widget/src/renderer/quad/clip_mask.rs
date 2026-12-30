use super::{QuadRenderer, QuadSpec};
use crate::layout::Rect;
use crate::renderer::{ClipBuffer, GpuClip, Viewport};
use crate::scene::clip::RoundedClip;

const MODE_CLIP_MASK: u32 = 2;
const INITIAL_CLIP_MASK_CAPACITY: u32 = 8;

const CLIP_MASK_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

pub(super) struct ClipMaskResources {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) instance_buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) clip_buffer: ClipBuffer,
    pub(super) capacity: u32,
}

impl QuadRenderer {
    pub(super) fn rebuild_clip_mask_bind_group(&mut self) {
        if let Some(cm) = &mut self.clip_mask {
            cm.bind_group = Self::create_bind_group(
                &self.device,
                &self.bind_group_layout,
                "widget-quad-clip-mask-bind-group",
                &self.paint_buffer,
                &cm.instance_buffer,
                cm.clip_buffer.buffer(),
            );
        }
    }

    /// Uploads one dest-in instance per masked external before the paint walk.
    pub(crate) fn upload_clip_masks(
        &mut self,
        queue: &wgpu::Queue,
        masks: &[(&[RoundedClip], Rect)],
        viewport: &Viewport,
    ) {
        if masks.is_empty() {
            return;
        }
        self.ensure_clip_mask_capacity(masks.len() as u32);
        let clip_mask = self.clip_mask.as_mut().expect("clip mask initialized");
        clip_mask.clip_buffer.reset();
        let instances: Vec<super::QuadInstance> = masks
            .iter()
            .map(|(clips, rect)| {
                let clip_index = clip_mask
                    .clip_buffer
                    .intern_deferred(GpuClip::from_clips(clips));
                Self::clip_mask_instance(*rect, clip_index, viewport)
            })
            .collect();
        if clip_mask
            .clip_buffer
            .flush_all(&self.device, queue, "widget-quad-clip-mask-clips")
        {
            clip_mask.bind_group = Self::create_bind_group(
                &self.device,
                &self.bind_group_layout,
                "widget-quad-clip-mask-bind-group",
                &self.paint_buffer,
                &clip_mask.instance_buffer,
                clip_mask.clip_buffer.buffer(),
            );
        }
        queue.write_buffer(
            &clip_mask.instance_buffer,
            0,
            bytemuck::cast_slice(&instances),
        );
    }

    pub(crate) fn encode_clip_mask<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, slot: u32) {
        let Some(clip_mask) = &self.clip_mask else {
            return;
        };
        pass.set_pipeline(&clip_mask.pipeline);
        pass.set_bind_group(0, &clip_mask.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.identity_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, slot..slot + 1);
    }

    fn clip_mask_instance(rect: Rect, clip_index: u32, viewport: &Viewport) -> super::QuadInstance {
        let spec = QuadSpec {
            rect,
            shape_rect: rect,
            occluder_rect: Rect {
                min: rect.min,
                max: rect.min,
            },
            color: crate::scene::primitive::Color::WHITE,
            radii: [0.0; 4],
            occluder_radii: [0.0; 4],
            border_width: 0.0,
            blur_radius: 0.0,
            mode: MODE_CLIP_MASK,
        };
        let mut inst = Self::build_instance(&spec, viewport);
        inst.clip_index = clip_index;
        inst
    }

    fn ensure_clip_mask_capacity(&mut self, required: u32) {
        let device = &self.device;
        let layout = &self.bind_group_layout;
        let paint_buffer = &self.paint_buffer;
        let clip_mask = self.clip_mask.get_or_insert_with(|| {
            let shader = Self::create_shader(device, false);
            let pipeline_layout = Self::create_pipeline_layout(device, layout);
            let pipeline = Self::create_quad_pipeline(
                device,
                "widget-quad-clip-mask-pipeline",
                &pipeline_layout,
                &shader,
                self.target_format,
                CLIP_MASK_BLEND,
            );
            let capacity = INITIAL_CLIP_MASK_CAPACITY.max(required);
            let instance_buffer = Self::create_instance_buffer(
                device,
                "widget-quad-clip-mask-instance",
                capacity,
                wgpu::BufferUsages::empty(),
            );
            let clip_buffer = ClipBuffer::new(device, "widget-quad-clip-mask-clips");
            let bind_group = Self::create_bind_group(
                device,
                layout,
                "widget-quad-clip-mask-bind-group",
                paint_buffer,
                &instance_buffer,
                clip_buffer.buffer(),
            );
            ClipMaskResources {
                pipeline,
                instance_buffer,
                bind_group,
                clip_buffer,
                capacity,
            }
        });
        if required > clip_mask.capacity {
            let new_capacity = clip_mask.capacity.saturating_mul(2).max(required);
            clip_mask.instance_buffer = Self::create_instance_buffer(
                device,
                "widget-quad-clip-mask-instance",
                new_capacity,
                wgpu::BufferUsages::empty(),
            );
            clip_mask.capacity = new_capacity;
            clip_mask.bind_group = Self::create_bind_group(
                device,
                layout,
                "widget-quad-clip-mask-bind-group",
                paint_buffer,
                &clip_mask.instance_buffer,
                clip_mask.clip_buffer.buffer(),
            );
        }
        // Identity order buffer must also cover clip mask slots.
        if clip_mask.capacity > self.instance_capacity {
            self.identity_order_buffer =
                Self::create_identity_order_buffer(&self.device, clip_mask.capacity);
        }
    }
}
