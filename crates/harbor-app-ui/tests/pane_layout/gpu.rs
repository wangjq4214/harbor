use super::*;
use harbor_terminal::render::{TerminalGpuAccess, TerminalRenderPipeline, load_system_fonts};
use harbor_widget::{renderer::FrameTarget, scene::primitive::ExternalDrawGpu};

fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rt: &mut Runtime,
    viewport: Viewport,
) -> Vec<u8> {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (width, height) = viewport.physical_size;
    let target = test_gpu::readback::target(device, "mixed pane clipping", width, height, format);
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    rt.prepare_text(queue);
    rt.encode_frame(
        ExternalDrawGpu::new(device, queue, format),
        &mut encoder,
        FrameTarget {
            view: &view,
            clear_color: wgpu::Color::TRANSPARENT,
            copy_source: None,
        },
        viewport,
        false,
    );
    test_gpu::readback::read(
        device,
        queue,
        encoder,
        &target,
        test_gpu::readback::Rows::Tight,
    )
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
#[allow(clippy::arc_with_non_send_sync)]
fn mixed_panes_present_simultaneous_output_clip_and_suspend_hidden_draw_and_blink() {
    let (device, queue) = test_gpu::device();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let fonts = load_system_fonts(&harbor_config::FontSettings::default()).unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let mut rendered_panes = Vec::new();
    for (index, id) in [1u64, 2, 3].into_iter().enumerate() {
        let terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
        terminal.lock().unwrap().put_bytes(
            format!(
                "\x1b[?25l\x1b[48;2;{}m\x1b[2J",
                ["240;10;10", "10;240;10", "10;10;240"][index]
            )
            .as_bytes(),
        );
        let renderer = TerminalRenderPipeline::new(
            TerminalGpuAccess::new(&device, &queue, format),
            (1000, 600),
            load_system_fonts(&harbor_config::FontSettings::default()).unwrap(),
            metrics,
            &terminal.lock().unwrap().read_update(Instant::now()),
        )
        .unwrap();
        let binding = PaneBinding {
            workspace: TabId(1),
            pane: PaneId(id),
            session: SessionId(id),
        };
        let slot: Arc<Mutex<Option<RemoteTerminalHandle>>> = Arc::new(Mutex::new(None));
        let seq = Arc::new(AtomicU64::new(1));
        let event_term = Arc::clone(&terminal);
        let event_seq = Arc::clone(&seq);
        let slot_cb = Arc::clone(&slot);
        let (bridge, handle) = TerminalWidgetBridge::new_remote(
            ExternalDrawId::new(id),
            Some(renderer),
            Arc::new(AtomicBool::new(false)),
            Arc::new(move |ev| {
                let update = {
                    let mut guard = event_term.lock().unwrap();
                    let _ = guard.handle_event(ev);
                    guard.read_update(Instant::now())
                };
                if let Some(h) = slot_cb.lock().unwrap().as_ref() {
                    let next = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    h.apply_projection(next, update.projection().clone(), true);
                }
            }),
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        *slot.lock().unwrap() = Some(handle.clone());
        let update = terminal.lock().unwrap().read_update(Instant::now());
        handle.apply_projection(1, update.projection().clone(), true);
        rendered_panes.push(PaneItem {
            binding,
            terminal,
            bridge,
            handle,
            seq: 1,
            closed: false,
        });
    }
    let [p0, p1, p2]: [PaneItem; 3] = rendered_panes.try_into().ok().unwrap();
    let bindings = [p0.binding, p1.binding, p2.binding];
    let mut f = RemoteLayoutFixture::new([p0, p1, p2], 1000.0, 600);
    f.rt.init_renderer(&device, format);
    f.rt.init_text_renderer(&device, &queue, format).unwrap();

    let mut viewport = Viewport::new(1000, 600, 1.0);
    for scale in [1.0, 1.5, 2.0] {
        viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
        f.rt.set_viewport(viewport.clone());
        f.rt.update(Instant::now());
        f.resize_from_allocations(&viewport, &metrics);
        f.rt.update(Instant::now());
        let pixels = render(&device, &queue, &mut f.rt, viewport.clone());
        let sample = |point: Point| {
            let index = (((point.y * scale) as usize) * viewport.physical_size.0 as usize
                + (point.x * scale) as usize)
                * 4;
            &pixels[index..index + 4]
        };
        for (index, binding) in bindings.iter().enumerate() {
            let rect = allocation(&f.ui, *binding).rect;
            let color = sample(Point::new(rect.min.x + 30.0, rect.min.y + 30.0));
            assert!(
                color[index] > 150 && color[(index + 1) % 3] < 50,
                "pane {index}: {color:?}"
            );
            let corner = sample(Point::new(rect.min.x + 0.1, rect.min.y + 0.1));
            assert!(
                corner[index] < color[index],
                "rounded ancestor clips terminal corner"
            );
            assert!(
                f.panes[index].bridge.activity().0 > 0,
                "every visible bridge draws without focus"
            );
        }
        // Actual rendered bridges publish candidate geometry from each pane,
        // not the outer terminal panel or a sibling's origin.
        for (index, binding) in bindings.iter().enumerate() {
            f.panes[index]
                .terminal
                .lock()
                .unwrap()
                .put_bytes(b"\x1b[2;3H");
            f.panes[index].push_projection();
            f.rt.request_focus(&f.ui.pane_focus(*binding));
            for request in f.ui.drain_actions() {
                if let harbor_app::command::AppCommand::Pane(
                    harbor_app::command::PaneCommand::Focus(target),
                ) = request.command
                    && let Some(pos) = f.panes.iter().position(|p| p.binding == target)
                {
                    f.active_index = pos;
                }
            }
            f.sync(1000.0);
            f.rt.update(Instant::now());
            let effect = f.rt.dispatch(UiEvent::ImePreedit(
                harbor_widget::input::event::ImePreedit::new("x", Some((1, 1))),
            ));
            let position = effect
                .ime
                .and_then(|ime| ime.position)
                .expect("candidate geometry");
            let rect = allocation(&f.ui, *binding).rect;
            assert!(
                (position.x - (rect.min.x + (16.0 + 3.0 * metrics.cell_width) / scale)).abs() < 1.0
            );
            assert!((position.y - (rect.min.y + (16.0 + metrics.line_height) / scale)).abs() < 1.0);
            for (other, pane) in f.panes.iter().enumerate() {
                if other != index {
                    assert!(pane.terminal.lock().unwrap().preedit().is_none());
                }
            }
            f.rt.dispatch(UiEvent::ImePreedit(
                harbor_widget::input::event::ImePreedit::new("", None),
            ));
        }
        let left = allocation(&f.ui, bindings[0]).rect;
        let gap = sample(Point::new(left.max.x + 3.0, left.min.y + 30.0));
        assert!(
            gap[0].abs_diff(gap[1]) < 8 && gap[1].abs_diff(gap[2]) < 8,
            "no terminal paint crosses divider: {gap:?}"
        );
    }

    f.maximized = true;
    f.active_index = 0;
    f.sync(1000.0);
    f.rt.update(Instant::now());
    let hidden = [f.panes[1].bridge.activity(), f.panes[2].bridge.activity()];
    f.panes[1]
        .terminal
        .lock()
        .unwrap()
        .put_bytes(b"\x1b[?25hhidden output");
    f.panes[1].push_projection();
    f.panes[2].terminal.lock().unwrap().put_bytes(b"\x1b[?25h");
    f.panes[2].push_projection();
    for _ in 0..3 {
        f.rt.update(Instant::now());
        render(&device, &queue, &mut f.rt, viewport.clone());
    }
    let quiet_before = f.panes[0].bridge.activity();
    for _ in 0..120 {
        let effects = f.rt.update(Instant::now());
        assert!(!effects.request_redraw);
        assert!(matches!(
            effects.control_flow,
            None | Some(harbor_widget::effects::ControlFlowEffect::Wait)
        ));
    }
    assert_eq!(f.panes[0].bridge.activity().0, quiet_before.0);
    let output_before = f.panes[0].bridge.activity();
    for tick in 0..60 {
        for (index, pane) in f.panes.iter_mut().enumerate() {
            pane.terminal
                .lock()
                .unwrap()
                .put_bytes(format!("\rwork-{index}-{tick}\x1b[K").as_bytes());
            pane.push_projection();
        }
        f.rt.update(Instant::now());
        render(&device, &queue, &mut f.rt, viewport.clone());
    }
    println!(
        "T0005_WORK quiet_updates=120 quiet_draws=0 output_ticks=60 visible_draws={} hidden_draws=0 hidden_schedule_calls=0",
        f.panes[0].bridge.activity().0 - output_before.0
    );
    assert_eq!(f.panes[0].bridge.activity().0 - output_before.0, 60);
    assert_eq!(
        [f.panes[1].bridge.activity(), f.panes[2].bridge.activity()],
        hidden
    );

    let effects = f.rt.update(Instant::now());
    assert!(!effects.request_redraw);
    assert!(matches!(
        effects.control_flow,
        None | Some(harbor_widget::effects::ControlFlowEffect::Wait)
    ));
    f.maximized = false;
    f.sync(1000.0);
    f.rt.update(Instant::now());
    f.resize_from_allocations(&viewport, &metrics);
    f.rt.update(Instant::now());
    render(&device, &queue, &mut f.rt, viewport);
    assert!(f.panes[1].bridge.activity().0 > hidden[0].0);
}
