use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_pipeline_prepares_replayed_updates_and_invalidates_projection() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = harbor_text::load_system_fonts(&harbor_config::FontSettings::default())
        .expect("test system font");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let mut terminal = Terminal::new_headless(4, 8);
    let now = Instant::now();
    let first = terminal.read_update(now);
    let mut renderer =
        TerminalRenderPipeline::new(gpu, (160, 120), fonts, metrics, &first).unwrap();
    renderer.prepare(gpu, &first, true);
    assert!(terminal.acknowledge_update(&first));

    // An unrendered incremental update must still be available on the next live frame.
    terminal.put_str("a");
    let pending = terminal.read_update(now);
    assert!(matches!(pending.damage, UpdateDamage::Ranges(_)));
    renderer.prepare(gpu, &terminal.read_update(now), true);
    assert!(terminal.acknowledge_update(&pending));

    let mut viewport = renderer.viewport();
    viewport.allocation_origin = (3.0, 5.0);
    viewport.surface_size = (256, 256);
    viewport.cell_width *= 1.25; // Physical font metrics after a DPI change.
    viewport.line_height *= 1.25;
    renderer.sync_viewport(viewport, false);
    assert!(renderer.background.is_dirty());
    assert!(renderer.text.is_dirty());
    assert!(renderer.decoration.is_dirty());
    assert!(renderer.selection.is_dirty());
    assert!(renderer.cursor.is_dirty());

    terminal.put_bytes(b"\x1b]11;#445566\x07");
    let updated = terminal.read_update(now);
    renderer.sync_palette(updated.appearance.palette());
    assert!(renderer.background.is_dirty());
    assert!(renderer.text.is_dirty());
    assert!(renderer.decoration.is_dirty());
    renderer.prepare(gpu, &updated, true);
    assert!(terminal.acknowledge_update(&updated));

    let mut recolored = updated.appearance.palette();
    recolored.selection = harbor_config::Rgba::new(0.4, 0.3, 0.2, 0.5);
    renderer.sync_palette(recolored);
    assert!(renderer.selection.is_dirty());
    // The coherent update restores the engine palette before acknowledging.
    renderer.prepare(gpu, &terminal.read_update(now), true);
    assert!(!renderer.selection.is_dirty());

    terminal.put_str("b\nc\nd\ne\nf\n");
    assert!(terminal.read_update(now).snapshot.scroll_count > 0);
    terminal.pointer.set_viewport(viewport);
    for (phase, x) in [
        (crate::TerminalPointerPhase::Down, 20.0),
        (crate::TerminalPointerPhase::Move, 50.0),
        (crate::TerminalPointerPhase::Up, 50.0),
    ] {
        terminal
            .handle_event(crate::TerminalEvent::Pointer(
                crate::TerminalPointerEvent::new(
                    (x, 20.0),
                    phase,
                    crate::TerminalPointerButton::Left,
                    1,
                ),
            ))
            .unwrap();
    }
    assert!(terminal.read_update(now).selection.is_some());

    terminal
        .handle_event(crate::TerminalEvent::Preedit(crate::Preedit::new(
            "ime", None,
        )))
        .unwrap();
    terminal.resize_if_changed(crate::TerminalSize { rows: 5, cols: 9 });
    terminal.invalidate_update(); // Simulate a lost/uncertain projection.
    let replay = terminal.read_update(now);
    assert_eq!(replay.damage, UpdateDamage::FullUpload);
    renderer.sync_viewport(viewport, true);
    renderer.prepare(gpu, &replay, true);
    assert!(terminal.acknowledge_update(&replay));
    assert!(!renderer.text.is_dirty());

    let page = terminal
        .read_content(
            crate::read_model::ReadScope::Visible {
                start_row: 0,
                row_count: 5,
            },
            crate::read_model::ReadBudget::default(),
        )
        .unwrap();
    let ranges: Vec<_> = page
        .fragments
        .iter()
        .filter(|f| !f.units().is_empty())
        .filter_map(|f| f.range(0..1))
        .collect();
    assert!(!ranges.is_empty());
    renderer.prepare_highlights(gpu, &terminal.project_content_ranges(&ranges));
    assert_eq!(terminal.read_update(now).preedit, replay.preedit);
    assert_eq!(terminal.read_update(now).selection, replay.selection);

    // Encode and submit all layers, including preedit and scrollbar, for GPU validation.
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("terminal update test target"),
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
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("terminal update test pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });
        renderer.draw(&mut pass);
    }
    queue.submit(Some(encoder.finish()));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_snapped_output_uploads_follow_engine_damage() {
    use crate::render::observations::buffer_write_bytes;

    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    for (rows, cols) in [(24, 80), (50, 160)] {
        let fonts = harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
        })
        .unwrap();
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let mut terminal = Terminal::new_headless(rows, cols);
        terminal.put_str("xy");
        terminal.put_bytes(b"\x1b[1;1H");
        let initial = terminal.read_update(Instant::now());
        let mut renderer =
            TerminalRenderPipeline::new(gpu, (1600, 1200), fonts, metrics, &initial).unwrap();
        assert!(renderer.prepare(gpu, &initial, false));
        assert!(terminal.acknowledge_update(&initial));
        for (mode, bytes) in [
            ("one_cell", b"\rx".as_slice()),
            ("control_only", b"\x1b[0m".as_slice()),
        ] {
            terminal.process_output(bytes);
            let update = terminal.read_update(Instant::now());
            let ranges = update_dirty_ranges(&update);
            let snap = &update.snapshot;
            let viewport = renderer.viewport();
            let tint = update.appearance.clear_rgba(update.backdrop_available);
            let actual = [
                buffer_write_bytes(|| {
                    renderer
                        .background
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport, tint)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .boxes
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .text
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport, None)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .decoration
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport)
                }),
            ];
            // Fixed slot layouts; use production geometry builders where constants are private.
            let cell_bytes = [
                6 * std::mem::size_of::<ColoredVertex>(),
                crate::render::box_drawing::BOX_VERTICES_PER_CELL
                    * std::mem::size_of::<ColoredVertex>(),
                6 * std::mem::size_of::<TexturedVertex>(),
                crate::render::decoration::build_underline_vertices(
                    &metrics,
                    snap,
                    &viewport,
                    &update.appearance.palette(),
                )
                .len()
                    / (rows * cols)
                    * std::mem::size_of::<ColoredVertex>()
                    + 12 * std::mem::size_of::<ColoredVertex>(),
            ];
            for (layer, (actual, per_cell)) in actual.into_iter().zip(cell_bytes).enumerate() {
                let plan = UploadPolicy::default().decide(rows, cols, per_cell, &ranges, false);
                let expected = if layer == 1 || layer == 3 {
                    0 // No previous or current box/decoration geometry in this ASCII fixture.
                } else {
                    match plan.mode {
                        UploadMode::None => 0,
                        UploadMode::Incremental => plan.dirty_bytes,
                        UploadMode::Full => plan.full_bytes,
                    }
                };
                assert_eq!(actual, expected, "grid={cols}x{rows} mode={mode}");
            }
            println!(
                "grid={cols}x{rows} mode={mode} actual_buffer_bytes_bg_box_text_decoration={actual:?} total={}",
                actual.iter().sum::<usize>()
            );
            assert!(renderer.prepare(gpu, &update, false));
            assert!(terminal.acknowledge_update(&update));
            queue.submit([]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_snapped_local_edits_match_fresh_full_projection() {
    use crate::render::text::sequence_tests::read_draw;
    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let fonts = || {
        harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
        })
        .unwrap()
    };
    let metrics = TextMetrics::from_font_metrics(fonts().font_metrics());
    let mut terminal = Terminal::new_headless(4, 16);
    terminal.put_str("\x1b[41;4m┌─┐ A\x1b[0m\r\nxy中\r\nlast");
    let initial = terminal.read_update(Instant::now());
    let mut renderer =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &initial).unwrap();
    assert!(renderer.prepare(gpu, &initial, false));
    assert!(terminal.acknowledge_update(&initial));
    for bytes in [
        "\x1b[1;2H\x1b[0mz",
        "\x1b[1;2H\x1b[42;4m─",
        "\x1b[2;4H\x1b[0mx",
        "\x1b[0m",
        "\x1b[?1049hALT",
        "\x1b[?1049l",
    ] {
        // A control-only chunk after an edit must not consume pending damage.
        terminal.process_output(bytes.as_bytes());
        terminal.process_output(b"\x1b[0m");
        let update = terminal.read_update(Instant::now());
        assert!(renderer.prepare(gpu, &update, false));
        let mut fresh =
            TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &update).unwrap();
        assert!(fresh.prepare(gpu, &update, false));
        let actual = read_draw(&device, &queue, |pass| renderer.draw(pass));
        let expected = read_draw(&device, &queue, |pass| fresh.draw(pass));
        let differences = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
        assert_eq!(differences, 0, "rendered bytes differ after {bytes:?}");
        assert!(terminal.acknowledge_update(&update));
    }
}

/// Paired before/after payload measurement, through the real per-layer queue writes.
#[test]
#[ignore = "gpu: run explicitly for vertex-staging performance evidence"]
fn gpu_vertex_staging_payloads() {
    use crate::render::observations::buffer_write_bytes;
    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    for (rows, cols) in [(24, 80), (50, 160)] {
        let fonts = harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
        })
        .unwrap();
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let mut terminal = Terminal::new_headless(rows, cols);
        for row in 1..=rows {
            terminal.put_str(&format!("\x1b[{row};1H{}", "xy".repeat(cols / 2)));
        }
        let initial = terminal.read_update(Instant::now());
        let mut renderer =
            TerminalRenderPipeline::new(gpu, (1800, 1400), fonts, metrics, &initial).unwrap();
        assert!(renderer.prepare(gpu, &initial, false));
        assert!(terminal.acknowledge_update(&initial));
        for mode in [
            "ascii_full",
            "ascii_edit",
            "ascii_scroll",
            "mixed_full",
            "clear_full",
            "cleared_full",
        ] {
            match mode {
                "ascii_full" | "cleared_full" => terminal.invalidate_update(),
                "ascii_edit" => terminal.process_output(b"\x1b[1;1Hy"),
                "ascii_scroll" => terminal.process_output(b"\x1b[999;1H\r\nxy"),
                "mixed_full" => {
                    for row in 1..=rows {
                        terminal.put_str(&format!(
                            "\x1b[{row};1H\x1b[41;4:3;9;53m{}",
                            "┼".repeat(cols)
                        ));
                    }
                    terminal.put_str("\x1b[0m");
                    terminal.invalidate_update();
                }
                "clear_full" => terminal.process_output(b"\x1b[0m\x1b[2J"),
                _ => unreachable!(),
            }
            let update = terminal.read_update(Instant::now());
            let ranges = update_dirty_ranges(&update);
            let snap = &update.snapshot;
            let viewport = renderer.viewport();
            let tint = update.appearance.clear_rgba(update.backdrop_available);
            let actual = [
                buffer_write_bytes(|| {
                    renderer
                        .background
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport, tint)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .boxes
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .text
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport, None)
                }),
                buffer_write_bytes(|| {
                    renderer
                        .decoration
                        .prepare_with_dirty(gpu, snap, &ranges, &viewport)
                }),
            ];
            println!(
                "grid={cols}x{rows} mode={mode} bg_box_text_decoration_bytes={actual:?} total={}",
                actual.iter().sum::<usize>()
            );
            assert!(actual.iter().sum::<usize>() <= rows * cols * 6672);
            if matches!(
                mode,
                "ascii_full" | "ascii_edit" | "ascii_scroll" | "clear_full" | "cleared_full"
            ) {
                assert_eq!(
                    (actual[1], actual[3]),
                    (0, 0),
                    "empty slots need no writes: {mode}"
                );
            } else {
                assert!(actual[1] > 0 && actual[1] < rows * cols * 3744, "{mode}");
                assert_eq!(actual[3], rows * cols * 2592, "{mode}");
            }
            assert!(terminal.acknowledge_update(&update));
            queue.submit([]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
    }
}

#[test]
#[ignore = "gpu: sparse slot clearing and capacity reuse pixel readback"]
fn gpu_sparse_slots_clear_hidden_tail_after_shrink_and_regrow() {
    use crate::render::{observations::buffer_write_bytes, text::sequence_tests::read_draw};
    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let fonts = || {
        harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
        })
        .unwrap()
    };
    let metrics = TextMetrics::from_font_metrics(fonts().font_metrics());
    let mut terminal = Terminal::new_headless(4, 16);
    terminal.put_str("\x1b[?1049h\x1b[4;12H\x1b[41;4:3;9;53m┼┼┼\x1b[0m");
    let first = terminal.read_update(Instant::now());
    let mut renderer =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &first).unwrap();
    assert!(renderer.prepare(gpu, &first, false));
    assert!(terminal.acknowledge_update(&first));
    // Rectangular alternate-screen resize discards the last rows. The GPU allocation
    // retains their old nonzero slots while the current grid is smaller.
    for (rows, cols) in [(2, 16), (4, 8), (4, 16), (5, 20), (4, 16)] {
        terminal.resize_if_changed(crate::TerminalSize { rows, cols });
        terminal.process_output(b"\x1b[0m\x1b[2J");
        let update = terminal.read_update(Instant::now());
        assert!(renderer.prepare(gpu, &update, false));
        let mut fresh =
            TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &update).unwrap();
        assert!(fresh.prepare(gpu, &update, false));
        assert_eq!(
            read_draw(&device, &queue, |p| renderer.draw(p)),
            read_draw(&device, &queue, |p| fresh.draw(p)),
            "old geometry after resize to {cols}x{rows}"
        );
        assert!(terminal.acknowledge_update(&update));
        terminal.invalidate_update();
        let empty = terminal.read_update(Instant::now());
        let view = renderer.viewport();
        renderer.boxes.invalidate_projection();
        assert_eq!(
            buffer_write_bytes(|| renderer.boxes.prepare_with_dirty(
                gpu,
                &empty.snapshot,
                &[],
                &view
            )),
            0
        );
        renderer.decoration.invalidate_projection();
        assert_eq!(
            buffer_write_bytes(|| renderer.decoration.prepare_with_dirty(
                gpu,
                &empty.snapshot,
                &[],
                &view
            )),
            0
        );
        assert!(terminal.acknowledge_update(&empty));
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_srgb_target_preserves_default_background_and_ansi_colors_without_double_gamma() {
    let (device, queue) = crate::test_gpu::device();
    let fonts = || {
        harbor_text::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
        })
        .unwrap()
    };
    let metrics = TextMetrics::from_font_metrics(fonts().font_metrics());

    for format in [
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let gpu = TerminalGpuAccess::new(&device, &queue, format);
        let is_bgra = format == wgpu::TextureFormat::Bgra8UnormSrgb;
        let to_rgba = |px: [u8; 4]| -> [u8; 4] {
            if is_bgra {
                [px[2], px[1], px[0], px[3]]
            } else {
                px
            }
        };

        // 1) Opaque default background (#1e1e2e -> [30, 30, 46, 255]) & explicit TrueColor cell (#405070)
        //    plus opaque block glyph with ANSI foreground.
        let mut terminal = Terminal::new_headless(2, 8);
        terminal.set_backdrop_available(false);
        terminal.put_str("\x1b[48;2;64;80;112m \x1b[0m\x1b[38;2;128;160;200m\u{2588}");
        let update = terminal.read_update(Instant::now());
        let mut pipeline =
            TerminalRenderPipeline::new(gpu, (160, 96), fonts(), metrics, &update).unwrap();
        assert!(pipeline.prepare(gpu, &update, false));

        let target = crate::test_gpu::readback::target(&device, "srgb-terminal", 160, 96, format);
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("srgb terminal opaque pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pipeline.draw(&mut pass);
        }
        let pixels = crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        );
        let sample = |x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * 160 + x) * 4) as usize;
            to_rgba([
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ])
        };

        // Margin outside text grid still shows exact default #1e1e2e background (30, 30, 46).
        let default_bg = sample(4, 4);
        assert!(
            default_bg[0].abs_diff(30) <= 1
                && default_bg[1].abs_diff(30) <= 1
                && default_bg[2].abs_diff(46) <= 1
                && default_bg[3] == 255,
            "{format:?}: expected opaque #1e1e2e background, got {default_bg:?}"
        );

        let pad = harbor_config::TEXT_PADDING;
        let mid_y = (pad + metrics.line_height * 0.5) as u32;
        let cell0_x = (pad + metrics.cell_width * 0.5) as u32;
        let truecolor_bg = sample(cell0_x, mid_y);
        assert!(
            truecolor_bg[0].abs_diff(64) <= 1
                && truecolor_bg[1].abs_diff(80) <= 1
                && truecolor_bg[2].abs_diff(112) <= 1
                && truecolor_bg[3] == 255,
            "{format:?}: expected #405070 cell bg, got {truecolor_bg:?}"
        );

        let cell1_x = (pad + metrics.cell_width * 1.5) as u32;
        let block_fg = sample(cell1_x, mid_y);
        assert!(
            block_fg[0].abs_diff(128) <= 2
                && block_fg[1].abs_diff(160) <= 2
                && block_fg[2].abs_diff(200) <= 2
                && block_fg[3] == 255,
            "{format:?}: expected #80a0c8 glyph fg, got {block_fg:?}"
        );

        // 2) Translucent default background (backdrop_available = true, alpha = 0.85).
        //    In sRGB render target, hardware blends linear(30/255)*0.85 + 0 and encodes sRGB,
        //    which ExternalComposite later adjusts for DWM; without double-gamma it must stay dark
        //    (well below the double-gamma ~#606075 wash-out).
        terminal.set_backdrop_available(true);
        let update_translucent = terminal.read_update(Instant::now());
        assert!(pipeline.prepare(gpu, &update_translucent, false));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("srgb terminal translucent pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pipeline.draw(&mut pass);
        }
        let translucent_pixels = crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        );
        let idx = ((4 * 160 + 4) * 4) as usize;
        let translucent_bg = to_rgba([
            translucent_pixels[idx],
            translucent_pixels[idx + 1],
            translucent_pixels[idx + 2],
            translucent_pixels[idx + 3],
        ]);
        assert!(
            translucent_bg[0].abs_diff(27) <= 2
                && translucent_bg[1].abs_diff(27) <= 2
                && translucent_bg[2].abs_diff(43) <= 2
                && translucent_bg[3].abs_diff(217) <= 1,
            "{format:?}: expected linear-premultiplied translucent #1e1e2e (not ~96..117), got {translucent_bg:?}"
        );
    }
}
