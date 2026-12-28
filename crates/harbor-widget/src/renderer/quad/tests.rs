//! Internal storage/retention evidence, separate from public pixel tests.
#[path = "tests/gpu.rs"]
mod gpu;

use super::*;
use crate::layout::{Point, Size};
use crate::scene::primitive::Color;

use crate::test_gpu::device as gpu_device;

/// Creates a headless RenderPass backed by a throwaway 256×256 texture.
fn create_render_pass<'a>(
    device: &wgpu::Device,
    encoder: &'a mut wgpu::CommandEncoder,
) -> wgpu::RenderPass<'a> {
    let texture = crate::test_gpu::readback::target(
        device,
        "test-render-target",
        256,
        256,
        wgpu::TextureFormat::Bgra8Unorm,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("test-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        occlusion_query_set: None,
        timestamp_writes: None,
        multiview_mask: None,
    })
}

fn make_viewport() -> Viewport {
    Viewport::new(800, 600, 1.0)
}

fn make_quad_item(id: u64, order: u32, x: f32, y: f32, w: f32, h: f32) -> SceneItem {
    SceneItem {
        id,
        primitive: Primitive::quad(
            Rect::from_min_size(Point::new(x, y), Size::new(w, h)),
            Color::RED,
            0.0,
        ),
        clips: Vec::new(),
        paint_order: order,
        transform: crate::scene::VisualTransform::IDENTITY,
        lens_capture: None,
    }
}

fn make_rounded_item(id: u64, primitive: Primitive) -> SceneItem {
    SceneItem {
        id,
        primitive,
        clips: Vec::new(),
        paint_order: 0,
        transform: crate::scene::VisualTransform::IDENTITY,
        lens_capture: None,
    }
}

#[test]
fn stage6_gpu_structs_and_paint_capacity_match_compact_layout() {
    assert_eq!(std::mem::size_of::<QuadInstance>(), 144);
    assert_eq!(std::mem::size_of::<GpuClip>(), 80);
    assert_eq!(INITIAL_PAINT_CAPACITY, 8);
}

#[test]
fn gpu_clip_normalizes_negative_zero_and_treats_none_as_unclipped() {
    use crate::decoration::{BorderRadius, ClipBehavior};

    let none_clip = RoundedClip::new(
        Rect::from_min_size(Point::new(0.0, 0.0), Size::new(20.0, 20.0)),
        BorderRadius::all(4.0).unwrap(),
        ClipBehavior::None,
    )
    .unwrap();
    assert!(GpuClip::from_clips(&[]).is_unclipped());
    assert!(GpuClip::from_clips(&[none_clip]).is_unclipped());

    let pos_clip = RoundedClip::new(
        Rect::from_min_size(Point::new(0.0, 0.0), Size::new(20.0, 20.0)),
        BorderRadius::all(4.0).unwrap(),
        ClipBehavior::HardEdge,
    )
    .unwrap();
    let neg_clip = RoundedClip::new(
        Rect::from_min_size(Point::new(-0.0, -0.0), Size::new(20.0, 20.0)),
        BorderRadius::all(4.0).unwrap(),
        ClipBehavior::HardEdge,
    )
    .unwrap();
    assert_eq!(
        GpuClip::from_clips(&[pos_clip]),
        GpuClip::from_clips(&[neg_clip])
    );
}
