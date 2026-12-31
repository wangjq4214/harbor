use super::*;
use harbor_terminal::Terminal;
use harbor_widget::ext::{ExternalDrawContext, ExternalDrawGpu, ExternalDrawMode};

fn context(logical: Rect, physical: (u32, u32), scale: f32) -> ExternalDrawContext {
    ExternalDrawContext::new(logical, Viewport::new(physical.0, physical.1, scale))
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn remote_bridge_attach_detach_and_shared_font_swap_rebuilds_in_one_frame() {
    use harbor_terminal::render::SharedTerminalRenderResources;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);

    let fonts_14 = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 14.0,
        ..harbor_config::FontSettings::default()
    })
    .expect("14pt fonts");
    let metrics_14 = TextMetrics::from_font_metrics(fonts_14.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts_14, metrics_14)
        .expect("shared render resources");

    let mut term = Terminal::new_headless(4, 16);
    term.put_str("lazy-tab");
    let update = term.read_update(std::time::Instant::now());

    let acks = Arc::new(Mutex::new(Vec::new()));
    let acks_cb = Arc::clone(&acks);
    let (bridge, remote) = TerminalWidgetBridge::new_remote(
        91u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(move |id| acks_cb.lock().unwrap().push(id)),
        Arc::new(|| {}),
    );
    remote.apply_projection(5, update.projection().clone(), true);
    assert!(!bridge.has_renderer());
    assert!(!bridge.detach_renderer());

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("remote lazy bridge target"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(200.0, 140.0)),
        (256, 256),
        1.0,
    );
    let draw = |mode| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("remote lazy bridge pass"),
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
            (bridge.handler)(
                91u64.into(),
                &ctx,
                ExternalDrawGpu::new(&device, &queue, format),
                &mut pass,
                mode,
            );
        }
        queue.submit([encoder.finish()]);
    };

    // Drawing while detached is a safe no-op and sends no ack.
    draw(ExternalDrawMode::Retain);
    assert!(acks.lock().unwrap().is_empty());

    // Attach shared pipeline, draw once, and verify update acked.
    let pipeline = TerminalRenderPipeline::new_with_shared(
        gpu,
        (200, 140),
        shared.clone(),
        update.projection(),
    )
    .expect("attach shared pipeline");
    bridge.attach_renderer(pipeline);
    assert!(bridge.has_renderer());
    draw(ExternalDrawMode::Retain);
    assert_eq!(*acks.lock().unwrap(), vec![5]);

    // Detach drops the pipeline immediately; second detach is false.
    assert!(bridge.detach_renderer());
    assert!(!bridge.has_renderer());
    assert!(!bridge.detach_renderer());

    // Swap fonts atomically on shared resources, re-attach, mark dirty, and draw once.
    let fonts_22 = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 22.0,
        ..harbor_config::FontSettings::default()
    })
    .expect("22pt fonts");
    let candidate = shared
        .prepare_font_swap(gpu, fonts_22)
        .expect("prepare swap");
    shared.commit_font_swap(candidate);
    let swapped_metrics = shared.metrics();
    assert!(swapped_metrics.line_height > metrics_14.line_height);

    let reattached = TerminalRenderPipeline::new_with_shared(
        gpu,
        (200, 140),
        shared.clone(),
        &remote.latest_projection().expect("cached projection"),
    )
    .expect("reattach shared pipeline");
    bridge.attach_renderer(reattached);
    remote.mark_dirty();
    draw(ExternalDrawMode::Retain);

    // Same update_id must not re-ack, and renderer metrics match swapped font.
    assert_eq!(*acks.lock().unwrap(), vec![5]);
    {
        let arc = bridge.renderer();
        let guard = arc.lock().unwrap();
        let r = guard.as_ref().expect("still attached");
        assert_eq!(r.metrics().line_height, swapped_metrics.line_height);
    }

    bridge.retire();
    assert!(!bridge.has_renderer());
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn remote_bridge_damage_tracks_idle_ranges_and_conservative_fallbacks() {
    use harbor_terminal::render::SharedTerminalRenderResources;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 14.0,
        ..harbor_config::FontSettings::default()
    })
    .expect("fonts");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics).expect("shared");

    let mut term = Terminal::new_headless(8, 24);
    term.put_str("seed");
    let update1 = term.read_update(std::time::Instant::now());
    let proj1 = update1.projection().clone();
    term.acknowledge_update(&update1);

    let (bridge, remote) = test_remote_bridge(92u64);
    let pipeline =
        TerminalRenderPipeline::new_with_shared(gpu, (256, 256), shared, &proj1).expect("pipeline");
    bridge.attach_renderer(pipeline);
    remote.apply_projection(1, proj1, true);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("remote damage target"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(256.0, 256.0)),
        (256, 256),
        1.0,
    );
    let full = ctx.scissor_rect();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("remote damage pass"),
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
        (bridge.handler)(
            92u64.into(),
            &ctx,
            ExternalDrawGpu::new(&device, &queue, format),
            &mut pass,
            ExternalDrawMode::Retain,
        );
    }
    queue.submit([encoder.finish()]);

    // Idle frame reports no damage.
    assert_eq!((bridge.damage)(92u64.into(), &ctx), None);

    // Single-row incremental update reports a tight sub-rect.
    term.put_str("a");
    let update2 = term.read_update(std::time::Instant::now());
    let proj2 = update2.projection().clone();
    term.acknowledge_update(&update2);
    remote.apply_projection(2, proj2, true);
    let single = (bridge.damage)(92u64.into(), &ctx).expect("range damage");
    assert!(!single.is_empty());
    assert!(
        single.height < full.height,
        "expected tight row damage, got {single:?} vs full {full:?}"
    );

    // Coalesced second update conservatively falls back to full damage.
    term.put_str("b");
    let update3 = term.read_update(std::time::Instant::now());
    remote.apply_projection(3, update3.projection().clone(), true);
    assert_eq!((bridge.damage)(92u64.into(), &ctx), Some(full));

    // Auxiliary dirty mark also forces full damage.
    remote.mark_presented_for_test(3, std::time::Instant::now());
    remote.mark_dirty();
    assert_eq!((bridge.damage)(92u64.into(), &ctx), Some(full));

    bridge.retire();
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn remote_bridge_clears_consumed_damage_and_skips_idle_live_prepare() {
    use harbor_terminal::render::SharedTerminalRenderResources;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 14.0,
        ..harbor_config::FontSettings::default()
    })
    .expect("fonts");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics).expect("shared");

    let mut term = Terminal::new_headless(8, 24);
    term.put_str("initial-full");
    let update = term.read_update(std::time::Instant::now());
    let mut proj = update.projection().clone();
    proj.damage = harbor_terminal::UpdateDamage::FullUpload;
    term.acknowledge_update(&update);

    let acks = Arc::new(Mutex::new(Vec::new()));
    let acks_cb = Arc::clone(&acks);
    let (bridge, remote) = TerminalWidgetBridge::new_remote(
        93u64,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(move |id| acks_cb.lock().unwrap().push(id)),
        Arc::new(|| {}),
    );
    let pipeline =
        TerminalRenderPipeline::new_with_shared(gpu, (256, 256), shared, &proj).expect("pipeline");
    bridge.attach_renderer(pipeline);
    remote.apply_projection(1, proj, true);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("remote stale damage target"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(256.0, 256.0)),
        (256, 256),
        1.0,
    );
    let draw = |mode| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("remote stale damage pass"),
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
            (bridge.handler)(
                93u64.into(),
                &ctx,
                ExternalDrawGpu::new(&device, &queue, format),
                &mut pass,
                mode,
            );
        }
        queue.submit([encoder.finish()]);
    };

    // First Live draw prepares and clears consumed FullUpload damage.
    draw(ExternalDrawMode::Live);
    assert_eq!(*acks.lock().unwrap(), vec![1]);
    assert_eq!(
        remote.latest_projection().unwrap().damage,
        harbor_terminal::UpdateDamage::Ranges(Vec::new())
    );

    // Subsequent idle Live draw must skip `prepare_projection_and_images` while
    // still consuming `blink.pending_redraw` so `schedule_demand` does not spin.
    let now = std::time::Instant::now();
    {
        let mut state = remote.state.lock().unwrap();
        state.blink.reset(now);
        // Set stale FullUpload damage without dirtying `state.dirty` so only an
        // actual `prepare_projection_and_images` call could clear it back to empty.
        state.projection.as_mut().unwrap().1.damage = harbor_terminal::UpdateDamage::FullUpload;
        assert!(state.blink.pending_redraw());
    }
    assert!((bridge.schedule)(93u64.into(), now).redraw_now);
    assert_eq!((bridge.damage)(93u64.into(), &ctx), None);
    draw(ExternalDrawMode::Live);
    assert_eq!(*acks.lock().unwrap(), vec![1]);
    assert_eq!(
        remote.latest_projection().unwrap().damage,
        harbor_terminal::UpdateDamage::FullUpload,
        "idle Live draw should skip prepare_projection_and_images"
    );
    assert!(
        !remote.state.lock().unwrap().blink.pending_redraw(),
        "idle Live draw must clear blink.pending_redraw"
    );
    assert!(
        !(bridge.schedule)(93u64.into(), now).redraw_now,
        "idle Live draw must clear schedule_demand.redraw_now"
    );

    // Explicit mark_dirty restores FullUpload damage for font swap / reattach.
    remote.mark_dirty();
    assert_eq!(
        remote.latest_projection().unwrap().damage,
        harbor_terminal::UpdateDamage::FullUpload
    );

    bridge.retire();
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn remote_bridge_selection_only_updates_report_incremental_damage() {
    use harbor_terminal::render::SharedTerminalRenderResources;
    use harbor_terminal::snapshot::SelectionBounds;
    use harbor_widget::scene::primitive::ExternalDrawGpu;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 14.0,
        ..harbor_config::FontSettings::default()
    })
    .expect("fonts");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics).expect("shared");

    let mut term = Terminal::new_headless(8, 24);
    term.put_str("row0\r\nrow1 selection target\r\nrow2");
    let update1 = term.read_update(std::time::Instant::now());
    let proj1 = update1.projection().clone();
    term.acknowledge_update(&update1);

    let (bridge, remote) = test_remote_bridge(93u64);
    let pipeline =
        TerminalRenderPipeline::new_with_shared(gpu, (256, 256), shared, &proj1).expect("pipeline");
    bridge.attach_renderer(pipeline);
    remote.apply_projection(1, proj1.clone(), true);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("selection damage target"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let ctx = context(
        Rect::from_min_size(Point::ZERO, Size::new(256.0, 256.0)),
        (256, 256),
        1.0,
    );
    let full = ctx.scissor_rect();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("selection damage pass"),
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
        (bridge.handler)(
            93u64.into(),
            &ctx,
            ExternalDrawGpu::new(&device, &queue, format),
            &mut pass,
            ExternalDrawMode::Retain,
        );
    }
    queue.submit([encoder.finish()]);

    // Select on row 1 (cols 1..=5).
    let mut sel_proj = proj1.clone();
    sel_proj.damage = harbor_terminal::UpdateDamage::Ranges(Vec::new());
    sel_proj.selection = Some(SelectionBounds {
        start_row: 1,
        start_col: 1,
        end_row: 1,
        end_col: 5,
        mode: harbor_terminal::snapshot::SelectionMode::Linear,
    });
    remote.apply_projection(2, sel_proj.clone(), true);
    let select_rect = (bridge.damage)(93u64.into(), &ctx).expect("incremental select damage");
    assert!(
        select_rect.height < full.height && select_rect.width < full.width,
        "expected sub-pane select rect, got {select_rect:?} vs full {full:?}"
    );
    remote.mark_presented_for_test(2, std::time::Instant::now());

    // Extend selection on row 1 (cols 1..=9).
    let mut extend_proj = sel_proj.clone();
    extend_proj.selection = Some(SelectionBounds {
        start_row: 1,
        start_col: 1,
        end_row: 1,
        end_col: 9,
        mode: harbor_terminal::snapshot::SelectionMode::Linear,
    });
    remote.apply_projection(3, extend_proj.clone(), true);
    let extend_rect = (bridge.damage)(93u64.into(), &ctx).expect("incremental extend damage");
    assert!(
        extend_rect.height < full.height && extend_rect.width < full.width,
        "expected sub-pane extend rect, got {extend_rect:?} vs full {full:?}"
    );
    assert!(extend_rect.x > select_rect.x);
    remote.mark_presented_for_test(3, std::time::Instant::now());

    // Shrink selection on row 1 (cols 1..=3).
    let mut shrink_proj = extend_proj.clone();
    shrink_proj.selection = Some(SelectionBounds {
        start_row: 1,
        start_col: 1,
        end_row: 1,
        end_col: 3,
        mode: harbor_terminal::snapshot::SelectionMode::Linear,
    });
    remote.apply_projection(4, shrink_proj.clone(), true);
    let shrink_rect = (bridge.damage)(93u64.into(), &ctx).expect("incremental shrink damage");
    assert!(
        shrink_rect.height < full.height && shrink_rect.width < full.width,
        "expected sub-pane shrink rect, got {shrink_rect:?} vs full {full:?}"
    );
    remote.mark_presented_for_test(4, std::time::Instant::now());

    // Clear selection.
    let mut clear_proj = shrink_proj;
    clear_proj.selection = None;
    remote.apply_projection(5, clear_proj, true);
    let clear_rect = (bridge.damage)(93u64.into(), &ctx).expect("incremental clear damage");
    assert!(
        clear_rect.height < full.height && clear_rect.width < full.width,
        "expected sub-pane clear rect, got {clear_rect:?} vs full {full:?}"
    );

    bridge.retire();
}
