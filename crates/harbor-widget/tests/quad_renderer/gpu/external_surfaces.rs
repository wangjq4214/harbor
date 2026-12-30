use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_skip_external_draw_when_scissor_rect_is_empty() {
    let (device, queue) = gpu_device();

    // Arrange: ExternalSurface fills the full viewport; handler must not run at zero size.
    let invoked = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&invoked);
    let handler: Arc<ExternalDrawFn<'static>> =
        Arc::new(move |_draw_id, _context, _gpu, _pass, _mode| {
            observed.store(true, Ordering::SeqCst);
        });
    let viewport = Viewport::new(0, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(ExternalSurface::new(99).on_draw(handler));
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert
    assert!(!invoked.load(Ordering::SeqCst));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_invoke_registered_external_surface_handler_during_runtime_encode() {
    let (device, queue) = gpu_device();

    // Arrange: a Runtime whose root ExternalSurface registers a handler.
    let invoked_draw_id = Arc::new(AtomicU64::new(u64::MAX));
    let observed_draw_id = Arc::clone(&invoked_draw_id);
    let handler: Arc<ExternalDrawFn<'static>> =
        Arc::new(move |draw_id, _context, _gpu, _pass, _mode| {
            observed_draw_id.store(draw_id.get(), Ordering::SeqCst);
        });
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(ExternalSurface::new(42).on_draw(handler));
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);

        // Act: encode the External primitive without supplying an external callback.
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert: Runtime resolved and invoked the handler registered during build.
    assert_eq!(invoked_draw_id.load(Ordering::SeqCst), 42);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_invoke_each_nested_external_surface_handler_for_its_draw_id() {
    let (device, queue) = gpu_device();

    // Arrange: two handlers retained by ExternalSurface children built through Stack.
    let first_draw_id = Arc::new(AtomicU64::new(u64::MAX));
    let first_observed = Arc::clone(&first_draw_id);
    let first_handler: Arc<ExternalDrawFn<'static>> =
        Arc::new(move |draw_id, _context, _gpu, _pass, _mode| {
            first_observed.store(draw_id.get(), Ordering::SeqCst);
        });
    let second_draw_id = Arc::new(AtomicU64::new(u64::MAX));
    let second_observed = Arc::clone(&second_draw_id);
    let second_handler: Arc<ExternalDrawFn<'static>> =
        Arc::new(move |draw_id, _context, _gpu, _pass, _mode| {
            second_observed.store(draw_id.get(), Ordering::SeqCst);
        });
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Stack::new()
            .push_child(ExternalSurface::new(1).on_draw(first_handler))
            .push_child(ExternalSurface::new(2).on_draw(second_handler)),
    );
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert: each External primitive resolves its matching retained handler.
    assert_eq!(first_draw_id.load(Ordering::SeqCst), 1);
    assert_eq!(second_draw_id.load(Ordering::SeqCst), 2);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_preserve_retained_external_surface_order_and_rects_across_widget_primitives() {
    let (device, queue) = gpu_device();

    // Arrange: retained ExternalSurface handlers are interleaved with real Widget
    // quad primitives. Asymmetric padding gives each callback a distinct exact
    // rectangle inside the viewport-filling Stack.
    let order = Arc::new(Mutex::new(Vec::new()));
    let rects = Arc::new(Mutex::new(Vec::new()));
    let make_handler = |order: Arc<Mutex<Vec<u64>>>, rects: Arc<Mutex<Vec<Rect>>>| {
        Arc::new(
            move |draw_id: ExternalDrawId,
                  context: &ExternalDrawContext,
                  _gpu: ExternalDrawGpu<'_>,
                  _pass: &mut wgpu::RenderPass<'_>,
                  _mode| {
                order.lock().unwrap().push(draw_id.get());
                rects.lock().unwrap().push(context.logical_rect);
            },
        ) as Arc<ExternalDrawFn<'static>>
    };
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(24.0, 24.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 4.0,
                    right: 8.0,
                    bottom: 8.0,
                    left: 4.0,
                })
                .unwrap()
                .child(ExternalSurface::new(1).on_draw(make_handler(order.clone(), rects.clone()))),
            )
            .push_child(
                SizedBox::new(Size::new(24.0, 24.0))
                    .unwrap()
                    .background(Color::GREEN)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 8.0,
                    right: 4.0,
                    bottom: 4.0,
                    left: 8.0,
                })
                .unwrap()
                .child(ExternalSurface::new(2).on_draw(make_handler(order.clone(), rects.clone()))),
            )
            .push_child(
                SizedBox::new(Size::new(24.0, 24.0))
                    .unwrap()
                    .background(Color::BLUE)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 12.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 12.0,
                })
                .unwrap()
                .child(ExternalSurface::new(3).on_draw(make_handler(order.clone(), rects.clone()))),
            ),
    );
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    // Act: encode the retained scene in one render pass.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert: callbacks retain paint order and receive their exact rectangles.
    assert_eq!(*order.lock().unwrap(), vec![1, 2, 3]);
    assert_eq!(
        *rects.lock().unwrap(),
        vec![
            Rect::from_min_size(Point::new(4.0, 4.0), Size::new(244.0, 244.0)),
            Rect::from_min_size(Point::new(8.0, 8.0), Size::new(244.0, 244.0)),
            Rect::from_min_size(Point::new(12.0, 12.0), Size::new(244.0, 244.0)),
        ]
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_clip_external_surface_and_restore_scissor_for_following_widget_primitive() {
    let (device, queue) = gpu_device();

    // Arrange: draw a full-target triangle through a ExternalSurface padded into a 16×16 region.
    let target = test_gpu::readback::target(
        &device,
        "custom-paint clipping test target",
        32,
        32,
        wgpu::TextureFormat::Bgra8Unorm,
    );
    let pipeline = create_solid_pipeline(&device);
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, pass, _| {
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    });
    let viewport = Viewport::new(32, 32, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Stack::new()
            .push_child(SizedBox::new(Size::new(32.0, 32.0)).unwrap())
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 8.0,
                    right: 8.0,
                    bottom: 8.0,
                    left: 8.0,
                })
                .unwrap()
                .child(ExternalSurface::new(1).on_draw(handler)),
            )
            .push_child(
                SizedBox::new(Size::new(8.0, 8.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            ),
    );
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    // Act: encode the full-target external draw through Runtime's scissor boundary.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("custom-paint clipping test pass"),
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
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    queue.submit(Some(encoder.finish()));

    // Assert: the external draw is clipped to 8..24, and the following quad
    // paints at the origin after Runtime restores the full viewport scissor.
    let pixels = read_texture(&device, &queue, &target);
    let pixel = |x: u32, y: u32| {
        let offset = (y * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT + x * 4) as usize;
        &pixels[offset..offset + 4]
    };
    assert_eq!(pixel(16, 16), &[0, 255, 0, 255]);
    assert_eq!(pixel(4, 4), &[0, 0, 255, 255]);
    assert_eq!(pixel(24, 16), &[0, 0, 0, 0]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_use_last_registered_handler_when_external_surfaces_share_draw_id() {
    let (device, queue) = gpu_device();

    // Arrange: two ExternalSurface children register distinct handlers for one draw ID.
    let first_calls = Arc::new(AtomicU64::new(0));
    let first_observed = Arc::clone(&first_calls);
    let first_handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, _, _| {
        first_observed.fetch_add(1, Ordering::SeqCst);
    });
    let last_calls = Arc::new(AtomicU64::new(0));
    let last_observed = Arc::clone(&last_calls);
    let last_handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, _, _| {
        last_observed.fetch_add(1, Ordering::SeqCst);
    });
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Stack::new()
            .push_child(ExternalSurface::new(42).on_draw(first_handler))
            .push_child(ExternalSurface::new(42).on_draw(last_handler)),
    );
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    // Act: encode both External primitives sharing the same draw ID.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert: HashMap registration semantics retain only the final handler.
    assert_eq!(first_calls.load(Ordering::SeqCst), 0);
    assert_eq!(last_calls.load(Ordering::SeqCst), 2);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_remove_handler_when_external_surface_is_replaced() {
    let (device, queue) = gpu_device();

    // Arrange: a Runtime with an initially registered ExternalSurface handler.
    let calls = Arc::new(AtomicU64::new(0));
    let observed_calls = Arc::clone(&calls);
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, _, _| {
        observed_calls.fetch_add(1, Ordering::SeqCst);
    });
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(ExternalSurface::new(42).on_draw(handler));
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    let mut initial_encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut initial_encoder);
        runtime.encode(
            draw_gpu(&device, &queue),
            &mut pass,
            viewport.clone(),
            false,
        );
    }
    initial_encoder.finish();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Act: replace the ExternalSurface with an unregistered instance using the same draw ID.
    runtime.set_root(ExternalSurface::new(42));
    runtime.update(Instant::now());
    let mut replacement_encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut replacement_encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    replacement_encoder.finish();

    // Assert: the removed ExternalSurface's handler is not retained across rebuilds.
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_skip_external_primitive_when_external_surface_has_no_handler() {
    let (device, queue) = gpu_device();

    // Arrange: a Runtime whose ExternalSurface has the default, handler-free configuration.
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(ExternalSurface::new(42));
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);

        // Act: encode the External primitive without a registered handler.
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }

    // Assert: the unhandled External primitive is skipped without a validation error or panic.
    encoder.finish();
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_select_distinct_modes_when_two_externals_differ_in_eligibility() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    let (device, queue) = gpu_device();

    // Arrange
    let live_mode = Arc::new(Mutex::new(None));
    let retain_mode = Arc::new(Mutex::new(None));
    let live_observed = Arc::clone(&live_mode);
    let retain_observed = Arc::clone(&retain_mode);
    let live_handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, _, draw_mode| {
        *live_observed.lock().unwrap() = Some(draw_mode);
    });
    let retain_handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, _, draw_mode| {
        *retain_observed.lock().unwrap() = Some(draw_mode);
    });
    let eligible: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand::empty());
    let deferred: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let viewport = Viewport::new(256, 256, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Stack::new()
            .push_child(
                ExternalSurface::new(1)
                    .on_draw(live_handler)
                    .schedule_with(eligible),
            )
            .push_child(
                ExternalSurface::new(2)
                    .on_draw(retain_handler)
                    .schedule_with(deferred),
            ),
    );
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());

    // Act
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = create_render_pass(&device, &mut encoder);
        runtime.encode(draw_gpu(&device, &queue), &mut pass, viewport, false);
    }
    encoder.finish();

    // Assert
    assert_eq!(*live_mode.lock().unwrap(), Some(ExternalDrawMode::Live));
    assert_eq!(*retain_mode.lock().unwrap(), Some(ExternalDrawMode::Retain));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_leave_external_surface_corners_when_clip_policy_is_none() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        clipped_external(&device, ClipBehavior::None, 8.0),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_discard_external_surface_pixels_outside_arc_when_clip_is_hard_edge() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        clipped_external(&device, ClipBehavior::HardEdge, 8.0),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 1, 1), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
    assert!(
        bgra(&pixels, 16, 0)[1] > 200,
        "straight top edge must remain covered: {:?}",
        bgra(&pixels, 16, 0)
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_apply_fractional_coverage_when_external_surface_clip_is_anti_alias() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        clipped_external(&device, ClipBehavior::AntiAlias, 8.0),
        Viewport::new(32, 32, 1.0),
        32,
    );
    let mut saw_fractional = false;
    for y in 0..8 {
        for x in 0..8 {
            let alpha = bgra(&pixels, x, y)[3];
            if alpha > 0 && alpha < 255 {
                saw_fractional = true;
            }
        }
    }
    assert!(
        saw_fractional,
        "anti-aliased external clip must produce fractional coverage along the arc"
    );
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_keep_external_surface_callback_geometry_when_rounded_clip_is_active() {
    let (device, queue) = gpu_device();
    let observed_id = Arc::new(AtomicU64::new(u64::MAX));
    let observed_rect = Arc::new(Mutex::new(None));
    let observed_mode = Arc::new(Mutex::new(None));
    let id = Arc::clone(&observed_id);
    let rects = Arc::clone(&observed_rect);
    let modes = Arc::clone(&observed_mode);
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |draw_id, context, gpu, _, mode| {
        assert_eq!(gpu.target_format(), wgpu::TextureFormat::Bgra8Unorm);
        id.store(draw_id.get(), Ordering::SeqCst);
        *rects.lock().unwrap() = Some(context.logical_rect);
        *modes.lock().unwrap() = Some(mode);
        assert_eq!(context.surface_size(), (32, 32));
        assert_eq!(context.scale_factor(), 1.0);
    });
    encode_root_to_pixels(
        &device,
        &queue,
        DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()))
            .clip_behavior(ClipBehavior::HardEdge)
            .child(ExternalSurface::new(7).on_draw(handler)),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(observed_id.load(Ordering::SeqCst), 7);
    assert_eq!(
        *observed_rect.lock().unwrap(),
        Some(Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)))
    );
    assert_eq!(*observed_mode.lock().unwrap(), Some(ExternalDrawMode::Live));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_not_punch_following_widget_outside_external_surface_allocation() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(8.0, 8.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 8.0,
                    right: 8.0,
                    bottom: 8.0,
                    left: 8.0,
                })
                .unwrap()
                .child(clipped_external(&device, ClipBehavior::HardEdge, 4.0)),
            ),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 8, 8), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_clip_nested_external_surface_to_outer_rounded_bound() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()))
            .clip_behavior(ClipBehavior::HardEdge)
            .child(
                Padding::all(4.0).unwrap().child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(4.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external(&device, 1)),
                ),
            ),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_clip_external_surface_when_viewport_scale_is_two() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        clipped_external(&device, ClipBehavior::HardEdge, 8.0),
        Viewport::new(64, 64, 2.0),
        64,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 32, 32), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_mask_external_surface_corners_when_encode_mode_is_retain() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    let (device, queue) = gpu_device();
    let pipeline = create_solid_pipeline(&device);
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, pass, mode| {
        assert_eq!(mode, ExternalDrawMode::Retain);
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    });
    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()))
            .clip_behavior(ClipBehavior::HardEdge)
            .child(
                ExternalSurface::new(1)
                    .on_draw(handler)
                    .schedule_with(schedule),
            ),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_apply_independent_masks_when_two_clipped_external_surfaces_share_a_pass() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 16.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external(&device, 1)),
                ),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 16.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external_rgb(&device, 2, 1.0, 0.0, 0.0)),
                ),
            ),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 31, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 8, 16), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 24, 16), [0, 0, 255, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_dest_in_underlapping_pixels_inside_external_surface_allocation_aabb() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(32.0, 32.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            )
            .push_child(clipped_external(&device, ClipBehavior::HardEdge, 8.0)),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_clip_external_surface_when_viewport_scale_is_one_and_a_half() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        clipped_external(&device, ClipBehavior::HardEdge, 8.0),
        Viewport::new(48, 48, 1.5),
        48,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 24, 24), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_keep_independent_masks_when_more_than_eight_externals_share_a_pass() {
    let (device, queue) = gpu_device();
    let mut root = Stack::new();
    for row in 0..3 {
        for col in 0..3 {
            let index = row * 3 + col;
            let (r, g, b) = match index {
                0 => (0.0, 1.0, 0.0),
                8 => (1.0, 0.0, 0.0),
                _ => (0.0, 0.0, 1.0),
            };
            root = root.push_child(
                Padding::new(harbor_widget::Insets {
                    top: row as f32 * 16.0,
                    right: (2 - col) as f32 * 16.0,
                    bottom: (2 - row) as f32 * 16.0,
                    left: col as f32 * 16.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(4.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external_rgb(
                        &device,
                        index as u64 + 1,
                        r,
                        g,
                        b,
                    )),
                ),
            );
        }
    }
    let pixels = encode_root_to_pixels(&device, &queue, root, Viewport::new(48, 48, 1.0), 48);
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 8, 8), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 32, 32), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 40, 40), [0, 0, 255, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_apply_later_mask_slot_when_unmasked_external_is_between() {
    let (device, queue) = gpu_device();
    let pixels = encode_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 22.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(4.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external(&device, 1)),
                ),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 11.0,
                    bottom: 0.0,
                    left: 11.0,
                })
                .unwrap()
                .child(solid_external_rgb(&device, 2, 0.0, 0.0, 1.0)),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 22.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(4.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::HardEdge)
                    .child(solid_external_rgb(&device, 3, 1.0, 0.0, 0.0)),
                ),
            ),
        Viewport::new(32, 32, 1.0),
        32,
    );
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 5, 16), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 11, 0), [255, 0, 0, 255]);
    assert_eq!(bgra(&pixels, 31, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 27, 16), [0, 0, 255, 255]);
}

fn solid_external_rgba_for_format(
    device: &wgpu::Device,
    draw_id: u64,
    rgba: [f32; 4],
    format: wgpu::TextureFormat,
) -> ExternalSurface {
    let [r, g, b, a] = rgba;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("custom-paint rgba test shader"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                r#"
                @vertex
                fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {{
                    var positions = array<vec2<f32>, 3>(
                        vec2<f32>(-1.0, -1.0),
                        vec2<f32>(3.0, -1.0),
                        vec2<f32>(-1.0, 3.0),
                    );
                    return vec4<f32>(positions[index], 0.0, 1.0);
                }}

                @fragment
                fn fs_main() -> @location(0) vec4<f32> {{
                    return vec4<f32>({r}, {g}, {b}, {a});
                }}
            "#
            )
            .into(),
        ),
    });
    let pipeline = Arc::new(
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("custom-paint rgba test pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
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
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        }),
    );
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, pass, _| {
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    });
    ExternalSurface::new(draw_id).on_draw(handler)
}

fn encode_frame_root_to_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    root: impl harbor_widget::view::Component + 'static,
    viewport: Viewport,
    format: wgpu::TextureFormat,
) -> Vec<u8> {
    let mut runtime = Runtime::new();
    runtime.init_renderer(device, format);
    runtime.set_root(root);
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());
    encode_filter_frame_format(device, queue, &mut runtime, viewport, format)
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_preserve_underlapping_shadow_and_background_in_rounded_external_corners_on_encode_frame()
{
    let (device, queue) = gpu_device();
    let pixels = encode_frame_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(48.0, 48.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            )
            .push_child(clipped_external(&device, ClipBehavior::AntiAlias, 14.0)),
        Viewport::new(48, 48, 1.0),
        wgpu::TextureFormat::Bgra8Unorm,
    );
    // Pixels at (2, 2) / (45, 2) / (2, 45) / (45, 45) are completely outside
    // the r=14 anti-aliased rounded arc and inside the 48x48 underlap quad.
    assert_eq!(bgra(&pixels, 2, 2), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 45, 2), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 2, 45), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 45, 45), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 24, 24), [0, 255, 0, 255]);

    let shadow_pixels = encode_frame_root_to_pixels(
        &device,
        &queue,
        Padding::all(4.0).unwrap().child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .border_radius(BorderRadius::all(8.0).unwrap())
                    .shadow(
                        BoxShadow::new()
                            .try_color(Color {
                                r: 0.0,
                                g: 0.0,
                                b: 0.0,
                                a: 0.5,
                            })
                            .unwrap()
                            .try_offset(Point::new(0.0, 1.0))
                            .unwrap()
                            .try_blur_radius(4.0)
                            .unwrap(),
                    ),
            )
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(solid_external(&device, 1)),
        ),
        Viewport::new(32, 32, 1.0),
        wgpu::TextureFormat::Bgra8Unorm,
    );
    // Corner pocket inside the allocation bounding box (x=4, y=4) must keep
    // the underlapping shadow alpha instead of being cleared to transparent.
    let pocket = bgra(&shadow_pixels, 4, 4);
    assert!(
        pocket[3] > 0,
        "corner pocket outside rounded arc must preserve box shadow, got {pocket:?}"
    );
    assert_eq!(bgra(&shadow_pixels, 16, 16), [0, 255, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_not_overshoot_backdrop_on_srgb_premultiplied_rounded_external_corners() {
    let (device, queue) = gpu_device();
    let pixels = encode_frame_root_to_pixels(
        &device,
        &queue,
        DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()))
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(solid_external_rgba_for_format(
                &device,
                1,
                [0.013, 0.013, 0.028, 0.80],
                wgpu::TextureFormat::Bgra8UnormSrgb,
            )),
        Viewport::new(32, 32, 1.0),
        wgpu::TextureFormat::Bgra8UnormSrgb,
    );

    let interior = bgra(&pixels, 16, 16);
    assert!(
        (interior[3] as i32 - 204).abs() <= 1,
        "expected interior alpha ~204, got {interior:?}"
    );
    // Linear [0.013, 0.013, 0.028] corresponds to sRGB ~[30, 30, 47]; under DWM
    // sRGB-space PreMultiplied compositing at alpha=0.80, stored BGRA bytes must
    // match to_srgb(linear) * 0.80 (~[37..38, 24, 24, 204]), not linear-premultiplied ~[42, 27, 27].
    assert!(
        interior[0].abs_diff(37) <= 2
            && interior[1].abs_diff(24) <= 1
            && interior[2].abs_diff(24) <= 1,
        "expected sRGB-premultiplied interior BGRA ~[37, 24, 24, 204], got {interior:?}"
    );

    // Simulate Windows DWM sRGB-space PreMultiplied compositing over a light backdrop.
    let backdrop = [156.0_f32, 154.0_f32, 153.0_f32]; // BGR order
    let inv_a_in = 1.0 - (interior[3] as f32 / 255.0);
    let mut saw_fractional_edge = false;
    for y in 0..32 {
        for x in 0..32 {
            let px = bgra(&pixels, x, y);
            if px[3] > 0 && px[3] < interior[3] {
                saw_fractional_edge = true;
            }
            let inv_a = 1.0 - (px[3] as f32 / 255.0);
            for c in 0..3 {
                let interior_comp = interior[c] as f32 + inv_a_in * backdrop[c];
                let composited = px[c] as f32 + inv_a * backdrop[c];
                let lo = backdrop[c].min(interior_comp) - 1.5;
                let hi = backdrop[c].max(interior_comp) + 1.5;
                assert!(
                    composited >= lo && composited <= hi,
                    "sRGB overshoot at ({x}, {y}) ch={c}: px={px:?}, composited={composited}, expected=[{lo}, {hi}]"
                );
            }
        }
    }
    assert!(
        saw_fractional_edge,
        "expected anti-aliased corner pixels with fractional edge alpha"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_composite_multiple_rounded_external_surfaces_independently_on_encode_frame() {
    let (device, queue) = gpu_device();
    let pixels = encode_frame_root_to_pixels(
        &device,
        &queue,
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(48.0, 48.0))
                    .unwrap()
                    .background(Color::RED)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 24.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(10.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::AntiAlias)
                    .child(solid_external(&device, 1)),
                ),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 24.0,
                })
                .unwrap()
                .child(
                    DecoratedBox::new(
                        BoxDecoration::new().border_radius(BorderRadius::all(10.0).unwrap()),
                    )
                    .clip_behavior(ClipBehavior::AntiAlias)
                    .child(solid_external_rgb(&device, 2, 0.0, 0.0, 1.0)),
                ),
            ),
        Viewport::new(48, 48, 1.0),
        wgpu::TextureFormat::Bgra8Unorm,
    );
    assert_eq!(bgra(&pixels, 1, 1), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 46, 1), [0, 0, 255, 255]);
    assert_eq!(bgra(&pixels, 12, 24), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 36, 24), [255, 0, 0, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn zero_radius_external_clip_skips_offscreen_scratch_and_rounded_releases_on_unmount() {
    let (device, queue) = gpu_device();
    let viewport = Viewport::new(64, 64, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_viewport(viewport.clone());

    // Zero-radius HardEdge clip must still clip via scissor without allocating ExternalComposite scratch.
    runtime.set_root(
        Padding::all(8.0).unwrap().child(
            DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(0.0).unwrap()))
                .clip_behavior(ClipBehavior::HardEdge)
                .child(solid_external(&device, 1)),
        ),
    );
    runtime.update(Instant::now());
    let rect_pixels = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
    assert_eq!(bgra(&rect_pixels, 2, 2), [0, 0, 0, 0]);
    assert_eq!(bgra(&rect_pixels, 32, 32), [0, 255, 0, 255]);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&runtime),
        0,
        "rectangular clip must not allocate offscreen ExternalComposite scratch"
    );

    // Rounded clip allocates scratch while mounted, and releases it when unmounted.
    runtime.set_root(clipped_external(&device, ClipBehavior::AntiAlias, 12.0));
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
    assert!(harbor_widget::__bench::offscreen_vram_bytes(&runtime) > 0);

    runtime.set_root(SizedBox::new(Size::new(64.0, 64.0)).unwrap());
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&runtime),
        0,
        "ExternalComposite scratch must be released when no rounded external clips remain"
    );
}

/// External surface that projects its `logical_rect` to NDC using `context.surface_size()`
/// (matching `TerminalRenderPipeline`) and colors a 2px vertical strip near the right edge
/// by testing `@builtin(position).xy` against window-space pixels (matching `Scrollbar`).
fn pixel_projected_external(device: &wgpu::Device, draw_id: u64) -> ExternalSurface {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pixel-projected external test shader"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct Params {
                rect: vec4<f32>,
                surface_size: vec2<f32>,
                marker_x: vec2<f32>,
            }
            @group(0) @binding(0) var<uniform> u: Params;

            @vertex
            fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
                var corners = array<vec2<f32>, 6>(
                    vec2<f32>(u.rect.x, u.rect.y),
                    vec2<f32>(u.rect.x, u.rect.w),
                    vec2<f32>(u.rect.z, u.rect.w),
                    vec2<f32>(u.rect.x, u.rect.y),
                    vec2<f32>(u.rect.z, u.rect.w),
                    vec2<f32>(u.rect.z, u.rect.y),
                );
                let px = corners[index];
                let ndc = vec2<f32>(
                    px.x / u.surface_size.x * 2.0 - 1.0,
                    1.0 - px.y / u.surface_size.y * 2.0,
                );
                return vec4<f32>(ndc, 0.0, 1.0);
            }

            @fragment
            fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
                if pos.x >= u.marker_x.x && pos.x <= u.marker_x.y {
                    return vec4<f32>(1.0, 0.0, 0.0, 1.0);
                }
                return vec4<f32>(0.0, 1.0, 0.0, 1.0);
            }
            "#
            .into(),
        ),
    });
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pixel-projected external test layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pixel-projected external test pipeline layout"),
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });
    let pipeline = Arc::new(
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pixel-projected external test pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        }),
    );
    let uniform_buffer = Arc::new(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pixel-projected external test uniform"),
        size: 32,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }));
    let bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pixel-projected external test bind group"),
        layout: &bind_group_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform_buffer.as_entire_binding(),
        }],
    }));
    let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, context, gpu, pass, _| {
        let scale = context.scale_factor();
        let rect = context.logical_rect;
        let left = rect.min.x * scale;
        let top = rect.min.y * scale;
        let right = rect.max.x * scale;
        let bottom = rect.max.y * scale;
        let (surf_w, surf_h) = context.surface_size();
        let data: [f32; 8] = [
            left,
            top,
            right,
            bottom,
            surf_w as f32,
            surf_h as f32,
            right - 4.0,
            right - 2.0,
        ];
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_ne_bytes()).collect();
        gpu.queue().write_buffer(&uniform_buffer, 0, &bytes);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &*bind_group, &[]);
        pass.draw(0..6, 0..1);
    });
    ExternalSurface::new(draw_id).on_draw(handler)
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn rounded_external_with_window_margins_aligns_pixel_projection_and_frag_coords() {
    let (device, queue) = gpu_device();
    // Inset away from the right and bottom window edges so max_right/max_bottom < viewport size.
    let pixels = encode_frame_root_to_pixels(
        &device,
        &queue,
        Padding::new(harbor_widget::Insets {
            top: 4.0,
            right: 12.0,
            bottom: 12.0,
            left: 4.0,
        })
        .unwrap()
        .child(
            DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(6.0).unwrap()))
                .clip_behavior(ClipBehavior::HardEdge)
                .child(pixel_projected_external(&device, 1)),
        ),
        Viewport::new(64, 64, 1.0),
        wgpu::TextureFormat::Bgra8Unorm,
    );

    // Rect covers x=[4..52), y=[4..52); right-edge marker spans x=[48..50].
    assert_eq!(bgra(&pixels, 4, 4), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 51, 51), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 4, 28), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 51, 28), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 28, 51), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 49, 28), [0, 0, 255, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn rounded_external_preserves_pixel_alignment_when_scratch_reused_after_shrink() {
    let (device, queue) = gpu_device();
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_root(
        Padding::all(4.0).unwrap().child(
            DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(6.0).unwrap()))
                .clip_behavior(ClipBehavior::HardEdge)
                .child(pixel_projected_external(&device, 1)),
        ),
    );

    // First frame allocates a 64x64 scratch target.
    let large = Viewport::new(64, 64, 1.0);
    runtime.set_viewport(large.clone());
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, large);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&runtime),
        64 * 64 * 4
    );

    // Shrink to 48x48 (within 4x hysteresis): scratch stays 64x64 without reallocating,
    // while the external render pass viewport must match 48x48 so pixels remain 1:1 aligned.
    let small = Viewport::new(48, 48, 1.0);
    runtime.set_viewport(small.clone());
    runtime.update(Instant::now());
    let pixels = encode_filter_frame(&device, &queue, &mut runtime, small);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&runtime),
        64 * 64 * 4,
        "scratch texture should be reused across modest shrinks without reallocating"
    );

    // Rect covers x=[4..44), y=[4..44); right-edge marker spans x=[40..42].
    assert_eq!(bgra(&pixels, 4, 4), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 43, 43), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 4, 24), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 43, 24), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 24, 43), [0, 255, 0, 255]);
    assert_eq!(bgra(&pixels, 41, 24), [0, 0, 255, 255]);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn self_clipped_rounded_external_avoids_offscreen_scratch_on_srgb() {
    let (device, queue) = gpu_device();
    let observed_clip = Arc::new(Mutex::new(None));
    let observed_clip_clone = Arc::clone(&observed_clip);
    let handler: Arc<ExternalDrawFn<'static>> =
        Arc::new(move |_draw_id, context, _gpu, _pass, _mode| {
            *observed_clip_clone.lock().unwrap() = Some(context.rounded_clip());
        });

    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8UnormSrgb);
    runtime.set_root(
        Padding::all(4.0).unwrap().child(
            DecoratedBox::new(BoxDecoration::new().border_radius(BorderRadius::all(6.0).unwrap()))
                .clip_behavior(ClipBehavior::AntiAlias)
                .child(
                    ExternalSurface::new(7)
                        .self_clipped_rounded_corners(true)
                        .on_draw(handler),
                ),
        ),
    );
    let viewport = Viewport::new(64, 64, 1.0);
    runtime.set_viewport(viewport.clone());
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport);

    assert!(
        matches!(*observed_clip.lock().unwrap(), Some(Some(_))),
        "expected single rounded clip forwarded into ExternalDrawContext"
    );
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&runtime),
        0,
        "self-clipped rounded ExternalSurface must allocate zero offscreen scratch VRAM"
    );
}
