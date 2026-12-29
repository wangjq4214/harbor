use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_return_none_for_unknown_id() {
    let (device, _queue) = gpu_device();
    let renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    assert_eq!(renderer.slot_of(999), None);
    assert_eq!(renderer.slot_of(0), None);
    assert_eq!(renderer.slot_of(1), None);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_return_correct_slot_after_update() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = make_viewport();

    let item = make_quad_item(0, 0, 10.0, 20.0, 100.0, 50.0);
    let delta = SceneDelta {
        added: vec![item],
        removed: vec![],
        modified: vec![],
    };
    renderer.update(&queue, &delta, &viewport);

    // First allocated slot is 0
    let slot = renderer.slot_of(delta.added[0].id);
    assert!(
        slot.is_some(),
        "slot_of should return Some for just-added item"
    );
    assert_eq!(slot.unwrap(), 0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_return_none_after_item_removed() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = make_viewport();

    // Add item
    let item = make_quad_item(0, 0, 10.0, 10.0, 50.0, 50.0);
    let delta1 = SceneDelta {
        added: vec![item],
        removed: vec![],
        modified: vec![],
    };
    renderer.update(&queue, &delta1, &viewport);
    let assigned_id = delta1.added[0].id;
    assert!(renderer.slot_of(assigned_id).is_some());

    // Remove it
    let delta2 = SceneDelta {
        added: vec![],
        removed: vec![assigned_id],
        modified: vec![],
    };
    renderer.update(&queue, &delta2, &viewport);
    assert_eq!(renderer.slot_of(assigned_id), None);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_recycle_free_slots() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = make_viewport();

    // Add item A (slot 0), then item B (slot 1) — use distinct IDs
    let item_a = make_quad_item(100, 0, 0.0, 0.0, 10.0, 10.0);
    let item_b = make_quad_item(200, 1, 20.0, 0.0, 10.0, 10.0);
    let delta1 = SceneDelta {
        added: vec![item_a, item_b],
        removed: vec![],
        modified: vec![],
    };
    renderer.update(&queue, &delta1, &viewport);
    let id_a = delta1.added[0].id;
    let id_b = delta1.added[1].id;
    assert_eq!(renderer.slot_of(id_a), Some(0));
    assert_eq!(renderer.slot_of(id_b), Some(1));

    // Remove A (slot 0 freed), add C — should reuse slot 0
    let item_c = make_quad_item(300, 0, 30.0, 0.0, 10.0, 10.0);
    let delta2 = SceneDelta {
        added: vec![item_c],
        removed: vec![id_a],
        modified: vec![],
    };
    renderer.update(&queue, &delta2, &viewport);
    let id_c = delta2.added[0].id;
    assert_eq!(renderer.slot_of(id_b), Some(1), "B stays in slot 1");
    assert_eq!(renderer.slot_of(id_c), Some(0), "C reuses freed slot 0");
    assert_eq!(renderer.slot_of(id_a), None, "A is removed");
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_track_multiple_items_at_distinct_slots() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = make_viewport();

    let items: Vec<SceneItem> = (0..5)
        .map(|i| make_quad_item((i + 10) as u64, i, i as f32 * 50.0, 0.0, 40.0, 30.0))
        .collect();

    let delta = SceneDelta {
        added: items,
        removed: vec![],
        modified: vec![],
    };
    renderer.update(&queue, &delta, &viewport);

    for (i, item) in delta.added.iter().enumerate() {
        assert_eq!(
            renderer.slot_of(item.id),
            Some(i as u32),
            "item {i} should be at slot {i}"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn grows_instance_buffer_without_losing_live_slots() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = make_viewport();
    let items = (0..257)
        .map(|index| make_quad_item(index + 1, index as u32, 0.0, 0.0, 10.0, 10.0))
        .collect();
    let delta = SceneDelta {
        added: items,
        removed: vec![],
        modified: vec![],
    };

    renderer.update(&queue, &delta, &viewport);

    assert_eq!(renderer.slot_of(1), Some(0));
    assert_eq!(renderer.slot_of(257), Some(256));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn lucide_icon_updates_reuse_slots_and_switch_safely_between_primitive_types() {
    let (device, queue) = gpu_device();
    let viewport = Viewport::new(32, 32, 1.0);
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let mut item = make_rounded_item(
        7,
        Primitive::Icon {
            icon: crate::LucideIcon::Plus,
            rect: Rect::from_min_size(Point::ZERO, Size::new(24.0, 24.0)),
            color: Color::WHITE,
        },
    );
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![item.clone()],
            modified: vec![],
            removed: vec![],
        },
        &viewport,
    );
    let slot = renderer.slot_of(7).unwrap();
    item.primitive = Primitive::Icon {
        icon: crate::LucideIcon::X,
        rect: Rect::from_min_size(Point::ZERO, Size::new(16.0, 16.0)),
        color: Color::RED,
    };
    renderer.update(
        &queue,
        &SceneDelta {
            modified: vec![item.clone()],
            added: vec![],
            removed: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.slot_of(7), Some(slot));
    renderer.refresh_viewport(&queue, &[item.clone()], &Viewport::new(64, 64, 2.0));
    item.primitive = Primitive::text("label", Point::ZERO, Color::WHITE);
    renderer.update(
        &queue,
        &SceneDelta {
            modified: vec![item],
            added: vec![],
            removed: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.slot_of(7), None);
    renderer.update(
        &queue,
        &SceneDelta {
            removed: vec![7],
            added: vec![],
            modified: vec![],
        },
        &viewport,
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn ordered_drawing_retains_resources_slots_and_only_adjacent_batches() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let mut items: Vec<_> = (0..3)
        .map(|i| make_quad_item(i as u64 + 1, i, 0.0, 0.0, 32.0, 32.0))
        .collect();
    let viewport = Viewport::new(32, 32, 1.0);
    renderer.update(
        &queue,
        &SceneDelta {
            added: items.clone(),
            removed: vec![],
            modified: vec![],
        },
        &viewport,
    );
    let resources = renderer.resource_handles();
    items.reverse();
    for (order, item) in items.iter_mut().enumerate() {
        item.paint_order = order as u32;
    }
    renderer.update(
        &queue,
        &SceneDelta {
            modified: items,
            added: vec![],
            removed: vec![],
        },
        &viewport,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        renderer.encode_ordered(&mut pass, [3, 2, 1]);
        let mut run = QuadRun::new();
        run.extend(&renderer, &mut pass, 0);
        run.extend(&renderer, &mut pass, 1);
        assert_eq!((run.start, run.count), (Some(0), 2), "adjacent slots batch");
        run.extend(&renderer, &mut pass, 0);
        assert_eq!(
            (run.start, run.count),
            (Some(0), 1),
            "reverse order flushes"
        );
        run.extend(&renderer, &mut pass, 2);
        assert_eq!((run.start, run.count), (Some(2), 1), "a gap flushes");
        run.flush(&renderer, &mut pass);
        run.extend(&renderer, &mut pass, 1);
        assert_eq!(
            (run.start, run.count),
            (Some(1), 1),
            "explicit boundaries flush"
        );
        run.flush(&renderer, &mut pass);
    }
    queue.submit(Some(encoder.finish()));
    assert_eq!(renderer.resource_handles(), resources);
    assert_eq!(
        [
            renderer.slot_of(1),
            renderer.slot_of(2),
            renderer.slot_of(3)
        ],
        [Some(0), Some(1), Some(2)]
    );
    renderer.update(
        &queue,
        &SceneDelta {
            removed: vec![2],
            added: vec![],
            modified: vec![],
        },
        &viewport,
    );
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![make_quad_item(4, 2, 0.0, 0.0, 32.0, 32.0)],
            removed: vec![],
            modified: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.slot_of(4), Some(1), "freed slot reused");
    assert_eq!(
        renderer.resource_handles(),
        resources,
        "reuse must not rebuild resources"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn stage6_dedupes_clips_reuses_paint_slots_and_batches_fragmented_paint_order() {
    use crate::decoration::{BorderRadius, ClipBehavior};
    use crate::{GradientStop, LinearGradient, Paint};

    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let mut renderer = QuadRenderer::new(&device, format);
    let viewport = Viewport::new(32, 32, 1.0);
    let shared_clip = RoundedClip::new(
        Rect::from_min_size(Point::new(0.0, 0.0), Size::new(32.0, 32.0)),
        BorderRadius::all(4.0).unwrap(),
        ClipBehavior::HardEdge,
    )
    .unwrap();
    let grad_paint: Paint = LinearGradient::new(
        Point::ZERO,
        Point::new(1.0, 0.0),
        &[
            GradientStop::new(0.0, Color::RED),
            GradientStop::new(1.0, Color::BLUE),
        ],
    )
    .unwrap()
    .into();

    // 1. Multiple items sharing the same RoundedClip deduplicate into 1 entry.
    let make_clipped = |id, color, order| SceneItem {
        id,
        primitive: Primitive::quad(
            Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)),
            color,
            0.0,
        ),
        clips: vec![shared_clip.clone()],
        paint_order: order,
        transform: crate::scene::VisualTransform::IDENTITY,
        lens_capture: None,
    };
    let initial = vec![
        make_clipped(1, Color::RED, 0),
        make_clipped(2, Color::GREEN, 1),
        make_clipped(3, Color::BLUE, 2),
    ];
    renderer.update(
        &queue,
        &SceneDelta {
            added: initial,
            removed: vec![],
            modified: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.clip_buffer.active_clip_count(), 1);

    // 2. Fragment free_slots (remove middle slot 1, allocate id 4 into slot 1)
    // and reorder back-to-front so paint order [1, 4, 3] is non-adjacent in slots.
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![],
            removed: vec![2],
            modified: vec![],
        },
        &viewport,
    );
    let item4 = make_clipped(4, Color::GREEN, 1);
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![item4.clone()],
            removed: vec![],
            modified: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.slot_of(4), Some(1));
    assert_eq!(renderer.clip_buffer.active_clip_count(), 1);

    // Draw order: red (id 1) -> green (id 4) -> blue (id 3) on top.
    let ordered = vec![
        make_clipped(1, Color::RED, 0),
        item4,
        make_clipped(3, Color::BLUE, 2),
    ];
    renderer.sync_paint_order(&queue, &ordered);
    assert_eq!(renderer.paint_order_of(1), Some(0));
    assert_eq!(renderer.paint_order_of(4), Some(1));
    assert_eq!(renderer.paint_order_of(3), Some(2));

    let target = crate::test_gpu::readback::target(&device, "stage6-quad-batch", 32, 32, format);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage6-quad-batch-pass"),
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
        });
        // Single draw call across all 3 fragmented/reordered quads.
        renderer.encode_paint_order_range(&mut pass, 0, 3);
    }
    let pixels = crate::test_gpu::readback::read(
        &device,
        &queue,
        encoder,
        &target,
        crate::test_gpu::readback::Rows::Tight,
    );
    let center = ((16 * 32 + 16) * 4) as usize;
    assert_eq!(
        &pixels[center..center + 4],
        &[255, 0, 0, 255],
        "blue (id 3) must win back-to-front in BGRA order"
    );
    assert_eq!(
        &pixels[0..4],
        &[0, 0, 0, 0],
        "shared rounded clip corner must remain empty"
    );

    // 3. Reusing freed gradient paint slots must not grow paint_buffer past INITIAL_PAINT_CAPACITY.
    let initial_paint_buf = renderer.resource_handles().1[3].clone();
    for cycle in 0..(INITIAL_PAINT_CAPACITY as u64 * 2) {
        let id = 100 + cycle;
        let grad_item = make_rounded_item(
            id,
            Primitive::painted_quad(
                Rect::from_min_size(Point::ZERO, Size::new(16.0, 16.0)),
                grad_paint,
                [0.0; 4],
            ),
        );
        renderer.update(
            &queue,
            &SceneDelta {
                added: vec![grad_item],
                removed: vec![],
                modified: vec![],
            },
            &viewport,
        );
        renderer.update(
            &queue,
            &SceneDelta {
                added: vec![],
                removed: vec![id],
                modified: vec![],
            },
            &viewport,
        );
    }
    assert_eq!(
        renderer.resource_handles().1[3],
        initial_paint_buf,
        "freed gradient paint slots must be reused without reallocating paint_buffer"
    );

    // 4. Removing all clipped items releases the retained clip entry back to 0.
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![],
            removed: vec![1, 3, 4],
            modified: vec![],
        },
        &viewport,
    );
    assert_eq!(renderer.clip_buffer.active_clip_count(), 0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn sync_paint_order_tracks_slot_reuse_with_new_item_id() {
    let (device, queue) = gpu_device();
    let mut renderer = QuadRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = Viewport::new(64, 64, 1.0);
    let item1 = make_quad_item(1, 0, 0.0, 0.0, 32.0, 32.0);
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![item1.clone()],
            removed: vec![],
            modified: vec![],
        },
        &viewport,
    );
    renderer.sync_paint_order(&queue, &[item1]);
    assert_eq!(renderer.paint_order_of(1), Some(0));

    // Replace item 1 with item 2 reusing slot 0 at the same paint-order position.
    let item2 = make_quad_item(2, 0, 0.0, 0.0, 32.0, 32.0);
    renderer.update(
        &queue,
        &SceneDelta {
            added: vec![item2.clone()],
            removed: vec![1],
            modified: vec![],
        },
        &viewport,
    );
    renderer.sync_paint_order(&queue, &[item2]);
    assert_eq!(renderer.paint_order_of(1), None);
    assert_eq!(renderer.paint_order_of(2), Some(0));
}
