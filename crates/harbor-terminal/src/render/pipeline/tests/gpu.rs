use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_pipeline_prepares_replayed_updates_and_invalidates_projection() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default())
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
        (crate::input::TerminalPointerPhase::Down, 20.0),
        (crate::input::TerminalPointerPhase::Move, 50.0),
        (crate::input::TerminalPointerPhase::Up, 50.0),
    ] {
        terminal
            .handle_event(crate::input::TerminalEvent::Pointer(
                crate::input::TerminalPointerEvent::new(
                    (x, 20.0),
                    phase,
                    crate::input::TerminalPointerButton::Left,
                    1,
                ),
            ))
            .unwrap();
    }
    assert!(terminal.read_update(now).selection.is_some());

    terminal
        .handle_event(crate::input::TerminalEvent::Preedit(
            crate::input::Preedit::new("ime", None),
        ))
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
        let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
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
                std::mem::size_of::<crate::render::gpu::ColoredInstance>(),
                crate::render::box_drawing::BOX_VERTICES_PER_CELL
                    * std::mem::size_of::<ColoredVertex>(),
                std::mem::size_of::<crate::render::gpu::TexturedInstance>(),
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
                let expected = if layer == 0 || layer == 1 || layer == 3 {
                    0 // No non-default bg spans or box/decoration geometry in this ASCII fixture.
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
        crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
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
        let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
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
                assert!(actual[1] > 0 && actual[1] < rows * cols * 1872, "{mode}");
                assert_eq!(actual[3], rows * cols * 1296, "{mode}");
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
        crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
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
        crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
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

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_selection_renders_under_glyphs_with_contrast_fallback_and_foreground_override() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
        family: Some("Consolas".into()),
        size: 16.0,
        ..harbor_config::FontSettings::default()
    })
    .unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());

    // Col 0: space (shows blended selection background).
    // Col 1: box-drawing full block in Mocha Red (#F38BA8) — must stay unwashed above selection.
    // Col 2: ASCII 'M' in Mocha Green (#A6E3A1) — Text layer must also stay unwashed above selection.
    // Col 3: box-drawing full block with default fg on white SGR bg — must flip to dark bg (#1E1E2E).
    let mut terminal = Terminal::new_headless(2, 6);
    terminal.set_backdrop_available(false);
    terminal
        .put_str(" \x1b[38;2;243;139;168m\u{2588}\x1b[38;2;166;227;161mM\x1b[0;47m\u{2588}\x1b[0m");

    let initial = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new(gpu, (160, 96), fonts, metrics, &initial).unwrap();
    let viewport = pipeline.viewport();
    terminal.pointer.set_viewport(viewport);

    let pad = harbor_config::TEXT_PADDING;
    let y = pad + viewport.line_height * 0.5;
    let x_col = |col: usize| pad + (col as f32 + 0.5) * viewport.cell_width;
    for (phase, col) in [
        (crate::input::TerminalPointerPhase::Down, 0),
        (crate::input::TerminalPointerPhase::Move, 3),
        (crate::input::TerminalPointerPhase::Up, 3),
    ] {
        terminal
            .handle_event(crate::input::TerminalEvent::Pointer(
                crate::input::TerminalPointerEvent::new(
                    (x_col(col), y),
                    phase,
                    crate::input::TerminalPointerButton::Left,
                    1,
                ),
            ))
            .unwrap();
    }
    let selected_update = terminal.read_update(Instant::now());
    assert_eq!(
        selected_update.selection,
        Some(crate::model::SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 3,
            mode: crate::model::SelectionMode::Linear,
        })
    );
    assert!(pipeline.prepare(gpu, &selected_update, false));
    assert!(terminal.acknowledge_update(&selected_update));

    let target = crate::test_gpu::readback::target(&device, "selection-layer", 160, 96, format);
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let render_and_read = |pipeline: &TerminalRenderPipeline| -> Vec<u8> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("selection gpu test pass"),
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
        crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        )
    };
    let sample = |pixels: &[u8], x: u32, y: u32| -> [u8; 4] {
        let idx = ((y * 160 + x) * 4) as usize;
        [
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        ]
    };

    let pixels = render_and_read(&pipeline);
    let mid_y = y as u32;
    // Col 0: #89B4FA38 blended in linear light over #1E1E2E -> sRGB ~(72, 93, 132).
    let sel_bg = sample(&pixels, x_col(0) as u32, mid_y);
    assert!(
        sel_bg[0].abs_diff(72) <= 3 && sel_bg[1].abs_diff(93) <= 3 && sel_bg[2].abs_diff(132) <= 3,
        "expected linear-blended Mocha Blue selection background ~(72, 93, 132), got {sel_bg:?}"
    );
    // Col 1: Mocha Red full block must stay exact (243, 139, 168), unwashed by selection.
    let col1 = sample(&pixels, x_col(1) as u32, mid_y);
    assert!(
        col1[0].abs_diff(243) <= 2 && col1[1].abs_diff(139) <= 2 && col1[2].abs_diff(168) <= 2,
        "expected unwashed Mocha Red #F38BA8 above selection, got {col1:?}"
    );
    // Col 2: ASCII 'M' in Mocha Green (#A6E3A1) should contain a green-dominant glyph pixel
    // (confirming Text layer renders above Selection, not washed out beneath it).
    let c2_left = (pad + 2.0 * viewport.cell_width) as u32;
    let c2_right = (pad + 3.0 * viewport.cell_width).ceil() as u32;
    let c2_top = pad as u32;
    let c2_bottom = (pad + viewport.line_height).ceil() as u32;
    let mut best_green = [0u8; 4];
    let mut best_dist = 0i32;
    for py in c2_top..c2_bottom {
        for px in c2_left..c2_right {
            let p = sample(&pixels, px, py);
            let dist = (p[0] as i32 - sel_bg[0] as i32).abs()
                + (p[1] as i32 - sel_bg[1] as i32).abs()
                + (p[2] as i32 - sel_bg[2] as i32).abs();
            if dist > best_dist {
                best_dist = dist;
                best_green = p;
            }
        }
    }
    assert!(
        best_green[1] > 200 && best_green[1] > best_green[0] + 40,
        "expected crisp Mocha Green glyph pixels above selection, got {best_green:?}"
    );
    // Col 3: default fg on bright white SGR bg must auto-flip to dark #1E1E2E (30, 30, 46).
    let col3 = sample(&pixels, x_col(3) as u32, mid_y);
    assert!(
        col3[0].abs_diff(30) <= 2 && col3[1].abs_diff(30) <= 2 && col3[2].abs_diff(46) <= 2,
        "expected low-contrast cell on white bg to auto-flip to #1E1E2E, got {col3:?}"
    );

    // Explicit selection_foreground overrides selected cell foregrounds, and clearing restores them.
    let mut custom_palette = selected_update.appearance.palette();
    custom_palette.selection_foreground = Some(harbor_config::Rgba::from_rgb8(0x11, 0x22, 0x33));
    pipeline.sync_palette(custom_palette);
    pipeline.text_mut_for_test().prepare_with_dirty(
        gpu,
        &selected_update.snapshot,
        &[],
        &viewport,
        None,
    );
    pipeline
        .boxes
        .prepare_with_dirty(gpu, &selected_update.snapshot, &[], &viewport);
    let override_pixels = render_and_read(&pipeline);
    let col1_override = sample(&override_pixels, x_col(1) as u32, mid_y);
    assert!(
        col1_override[0].abs_diff(0x11) <= 2
            && col1_override[1].abs_diff(0x22) <= 2
            && col1_override[2].abs_diff(0x33) <= 2,
        "expected explicit selection_foreground #112233 on col 1, got {col1_override:?}"
    );

    // Clear selection and restore engine palette -> col 1 returns to #F38BA8 incrementally.
    terminal.pointer.clear_selection_outcome();
    let cleared_update = terminal.read_update(Instant::now());
    assert!(cleared_update.selection.is_none());
    assert!(pipeline.prepare(gpu, &cleared_update, false));
    let restored_pixels = render_and_read(&pipeline);
    let col1_restored = sample(&restored_pixels, x_col(1) as u32, mid_y);
    assert!(
        col1_restored[0].abs_diff(243) <= 2
            && col1_restored[1].abs_diff(139) <= 2
            && col1_restored[2].abs_diff(168) <= 2,
        "expected restored Mocha Red #F38BA8 after clearing selection, got {col1_restored:?}"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_shared_resources_share_pipelines_atlases_and_propagate_growth_and_font_swap() {
    use crate::render::text::sequence_tests::read_draw;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = || {
        crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
        })
        .unwrap()
    };
    let initial_fonts = fonts();
    let metrics = TextMetrics::from_font_metrics(initial_fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, initial_fonts, metrics).unwrap();

    let mut term_a = Terminal::new_headless(4, 16);
    term_a.put_str("PaneA\r\n1234");
    let proj_a0 = term_a.read_update(Instant::now());
    let mut pane_a =
        TerminalRenderPipeline::new_with_shared(gpu, (256, 128), shared.clone(), &proj_a0).unwrap();
    assert!(pane_a.prepare(gpu, &proj_a0, false));
    assert!(term_a.acknowledge_update(&proj_a0));

    let mut term_b = Terminal::new_headless(4, 16);
    term_b.put_str("PaneB\r\nWXYZ");
    let proj_b0 = term_b.read_update(Instant::now());
    let mut pane_b =
        TerminalRenderPipeline::new_with_shared(gpu, (256, 128), shared.clone(), &proj_b0).unwrap();
    assert!(pane_b.prepare(gpu, &proj_b0, false));
    assert!(term_b.acknowledge_update(&proj_b0));

    // Both panes share identical resource handles, textures, and pipelines.
    assert!(pane_a.shared_resources().ptr_eq(pane_b.shared_resources()));
    assert_eq!(
        pane_a.text_for_test().scalar_texture(),
        pane_b.text_for_test().scalar_texture()
    );
    assert!(Arc::ptr_eq(
        &pane_a.text_for_test().pipeline_for_test(),
        &pane_b.text_for_test().pipeline_for_test()
    ));
    assert_eq!(shared.scalar_atlas_side(), 512);

    // Trigger scalar GlyphAtlas growth (512 -> 1024+) from pane_a by packing many CJK glyphs.
    let cjk_batch: String = (0x4E00u32..0x5800u32).filter_map(char::from_u32).collect();
    let rev_before = shared.scalar_atlas_revision();
    let mut term_a_big = Terminal::new_headless(60, 80);
    term_a_big.put_str(&cjk_batch);
    let proj_a1 = term_a_big.read_update(Instant::now());
    assert!(pane_a.prepare(gpu, &proj_a1, false));
    assert!(
        shared.scalar_atlas_side() >= 1024,
        "expected shared scalar atlas to grow >= 1024, got {}",
        shared.scalar_atlas_side()
    );
    assert!(shared.scalar_atlas_revision() > rev_before);

    // Pane B receives an empty-damage update and must detect the revision bump,
    // rebuild UVs against the grown texture, and match a fresh render.
    let proj_b1 = term_b.read_update(Instant::now());
    assert!(matches!(
        proj_b1.damage,
        UpdateDamage::Ranges(ref r) if r.is_empty()
    ));
    assert!(pane_b.prepare(gpu, &proj_b1, false));
    let mut fresh_b =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &proj_b1).unwrap();
    assert!(fresh_b.prepare(gpu, &proj_b1, false));
    assert_eq!(
        read_draw(&device, &queue, |p| pane_b.draw(p)),
        read_draw(&device, &queue, |p| fresh_b.draw(p))
    );

    // Single atomic font swap on SharedTerminalRenderResources updates both panes.
    let swapped_fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
        family: Some("Consolas".into()),
        size: 20.0,
        ..harbor_config::FontSettings::default()
    })
    .unwrap();
    let swapped_metrics = TextMetrics::from_font_metrics(swapped_fonts.font_metrics());
    let candidate = shared.prepare_font_swap(gpu, swapped_fonts).unwrap();
    shared.commit_font_swap(candidate);
    assert_eq!(shared.font_revision(), 1);
    assert_eq!(shared.scalar_atlas_side(), 512);

    assert!(pane_b.prepare(gpu, &proj_b1, false));
    assert_eq!(pane_b.metrics().cell_width, swapped_metrics.cell_width);
    assert_eq!(pane_b.viewport().cell_width, swapped_metrics.cell_width);
    let swapped_fonts_fresh = crate::render::load_system_fonts(&harbor_config::FontSettings {
        family: Some("Consolas".into()),
        size: 20.0,
        ..harbor_config::FontSettings::default()
    })
    .unwrap();
    let mut fresh_swapped = TerminalRenderPipeline::new(
        gpu,
        (256, 128),
        swapped_fonts_fresh,
        swapped_metrics,
        &proj_b1,
    )
    .unwrap();
    assert!(fresh_swapped.prepare(gpu, &proj_b1, false));
    assert_eq!(
        read_draw(&device, &queue, |p| pane_b.draw(p)),
        read_draw(&device, &queue, |p| fresh_swapped.draw(p))
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_shared_kitty_image_cache_evicts_across_panes_and_clear_isolates_owner() {
    use crate::graphics::{DecodedImage, ImagePlacementDescriptor, PlacementZBand};
    use crate::render::image::{ImageLayer, SharedImageCache};
    use std::cell::RefCell;
    use std::rc::Rc;

    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);

    let shared_cache = Rc::new(RefCell::new(SharedImageCache::new(&device, format, 32)));
    let mut pane_a = ImageLayer::new_shared(&device, Rc::clone(&shared_cache));
    let mut pane_b = ImageLayer::new_shared(&device, Rc::clone(&shared_cache));
    let viewport = RenderViewport::with_surface(10.0, 20.0, (100, 100), (100, 100));

    let desc = |id: u32, col: i32| ImagePlacementDescriptor {
        image_id: id,
        image_revision: 1,
        placement_id: id,
        placement_order: u64::from(id),
        z_index: 0,
        z_band: PlacementZBand::AboveText,
        row: 0,
        col,
        cols: 1,
        rows: 1,
        cell_x_offset: 0,
        cell_y_offset: 0,
        src_x: 0,
        src_y: 0,
        src_width: 2,
        src_height: 2,
        image_width: 2,
        image_height: 2,
        clip_row_start: 0,
        clip_row_end: 5,
        clip_col_start: 0,
        clip_col_end: 10,
    };

    let img = Arc::new(DecodedImage {
        width: 2,
        height: 2,
        rgba: vec![200; 16],
    });

    // Both panes use image_id = 1 (16 bytes each -> 32 bytes total, no ID collision).
    pane_a.prepare(gpu, &[desc(1, 0)], &viewport, |_, _| Some(Arc::clone(&img)));
    pane_b.prepare(gpu, &[desc(1, 1)], &viewport, |_, _| Some(Arc::clone(&img)));
    assert_eq!(shared_cache.borrow().vram_bytes(), 32);
    assert_eq!(shared_cache.borrow().cached_texture_count(), 2);

    // Pane A uploads image_id = 2 -> evicts Pane A's image 1 (oldest LRU tick) across shared cache.
    pane_a.prepare(gpu, &[desc(2, 2)], &viewport, |_, _| Some(Arc::clone(&img)));
    assert_eq!(shared_cache.borrow().vram_bytes(), 32);
    assert_eq!(shared_cache.borrow().cached_texture_count(), 2);

    // Clearing Pane A drops only Pane A's texture, preserving Pane B's texture.
    pane_a.clear();
    assert_eq!(shared_cache.borrow().vram_bytes(), 16);
    assert_eq!(shared_cache.borrow().cached_texture_count(), 1);
    drop(pane_b);
    assert_eq!(shared_cache.borrow().vram_bytes(), 0);
    assert_eq!(shared_cache.borrow().cached_texture_count(), 0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_pipeline_preedit_masks_decorated_cells_and_post_commit_cjk_aligns_cleanly() {
    use crate::render::text::sequence_tests::read_draw;
    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let fonts = || {
        crate::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
        })
        .unwrap()
    };
    let metrics = TextMetrics::from_font_metrics(fonts().font_metrics());

    // Row 0 has non-default blue background plus underlined, struck-through, and overlined text; cursor sits at col 2.
    let mut terminal = Terminal::new_headless(4, 16);
    terminal.put_str("\x1b[44;4;9;53mABCDEFGH\x1b[0m\x1b[1;3H");
    let preedit = crate::input::Preedit::new("中文", None);
    terminal
        .handle_event(crate::input::TerminalEvent::Preedit(preedit.clone()))
        .unwrap();
    let update = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &update).unwrap();
    assert!(pipeline.prepare(gpu, &update, false));
    assert!(terminal.acknowledge_update(&update));

    // Reference terminal keeps the exact same blue background with blank undecorated cells in [2, 6).
    let mut masked_ref = Terminal::new_headless(4, 16);
    masked_ref.put_str("\x1b[44;4;9;53mAB\x1b[0;44m    \x1b[44;4;9;53mGH\x1b[0m\x1b[1;3H");
    masked_ref
        .handle_event(crate::input::TerminalEvent::Preedit(preedit))
        .unwrap();
    let ref_update = masked_ref.read_update(Instant::now());
    let mut ref_pipeline =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &ref_update).unwrap();
    assert!(ref_pipeline.prepare(gpu, &ref_update, false));

    let actual = read_draw(&device, &queue, |pass| pipeline.draw(pass));
    let expected = read_draw(&device, &queue, |pass| ref_pipeline.draw(pass));

    let viewport = pipeline.viewport();
    let (span_l, span_t, _, span_b) = viewport.cell_bounds(0, 2);
    let (_, _, span_r, _) = viewport.cell_bounds(0, 5);
    let x0 = span_l.ceil().max(0.0) as usize;
    let x1 = span_r.floor().min(256.0) as usize;
    let y0 = span_t.ceil().max(0.0) as usize;
    let y1 = span_b.floor().min(128.0) as usize;
    assert!(x0 < x1 && y0 < y1);

    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * 256 + x) * 4;
            assert_eq!(
                &actual[i..i + 4],
                &expected[i..i + 4],
                "underlying glyph or decoration bled into preedit span at ({x}, {y})"
            );
        }
    }

    // Clear preedit and verify post-commit CJK overwrite and insert in the middle of a row.
    terminal
        .handle_event(crate::input::TerminalEvent::Preedit(
            crate::input::Preedit::new("", None),
        ))
        .unwrap();

    // Overwrite mode at col 2 with "中".
    terminal.put_str("\x1b[1;3H中");
    let overwrite_update = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &overwrite_update, false));
    assert_eq!(terminal.row_text(0).trim_end(), "AB中 EFGH");
    let mut overwrite_ref = Terminal::new_headless(4, 16);
    overwrite_ref.put_str("\x1b[44;4;9;53mAB\x1b[0m中\x1b[44;4;9;53mEFGH\x1b[0m");
    let overwrite_ref_update = overwrite_ref.read_update(Instant::now());
    let mut overwrite_ref_pipeline =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &overwrite_ref_update)
            .unwrap();
    assert!(overwrite_ref_pipeline.prepare(gpu, &overwrite_ref_update, false));
    assert_eq!(
        read_draw(&device, &queue, |pass| pipeline.draw(pass)),
        read_draw(&device, &queue, |pass| overwrite_ref_pipeline.draw(pass))
    );
    assert!(terminal.acknowledge_update(&overwrite_update));

    // Insert mode (IRM) at col 2 with "文" shifts "中EFGH" right by 2 cells.
    terminal.put_str("\x1b[4h\x1b[1;3H文\x1b[4l");
    let insert_update = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &insert_update, false));
    assert_eq!(terminal.row_text(0).trim_end(), "AB文 中 EFGH");
    let mut insert_ref = Terminal::new_headless(4, 16);
    insert_ref.put_str("\x1b[44;4;9;53mAB\x1b[0m文中\x1b[44;4;9;53mEFGH\x1b[0m");
    let insert_ref_update = insert_ref.read_update(Instant::now());
    let mut insert_ref_pipeline =
        TerminalRenderPipeline::new(gpu, (256, 128), fonts(), metrics, &insert_ref_update).unwrap();
    assert!(insert_ref_pipeline.prepare(gpu, &insert_ref_update, false));
    assert_eq!(
        read_draw(&device, &queue, |pass| pipeline.draw(pass)),
        read_draw(&device, &queue, |pass| insert_ref_pipeline.draw(pass))
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_surface_and_origin_resize_skips_text_and_background_instance_rebuilds() {
    let (device, queue) = crate::test_gpu::device();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 14.0,
        ..harbor_config::FontSettings::default()
    })
    .unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());

    let mut terminal = Terminal::new_headless(12, 24);
    terminal.put_str("\x1b[41mHHH\x1b[0m\r\n\r\n\r\n\r\n\r\n\r\nworld");
    let update = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new(gpu, (400, 360), fonts, metrics, &update).unwrap();

    // Default-bg row merges 3 red cells into 1 RLE span.
    assert_eq!(pipeline.background_for_test().span_count(), 1);
    assert_eq!(pipeline.background_for_test().drawn_instance_count(), 2);
    // Rows 0 and 6 are occupied with a 5-row blank gap -> 2 draw bands.
    assert_eq!(
        pipeline.text_for_test().active_row_bands(),
        vec![(0, 1), (6, 7)]
    );

    // Moving allocation origin and growing surface size with identical cell metrics
    // and grid must not rebuild Background or Text per-cell buffers.
    let mut moved = pipeline.viewport();
    moved.allocation_origin = (32.0, 24.0);
    moved.surface_size = (640, 480);
    assert!(pipeline.sync_viewport(moved, false));
    assert!(!pipeline.background_for_test().is_dirty());
    assert!(!pipeline.text_for_test().is_dirty());

    let bg_writes = crate::render::observations::buffer_write_bytes(|| {
        pipeline.background.prepare_with_dirty(
            gpu,
            &update.snapshot,
            &[],
            &moved,
            update.appearance.clear_rgba(update.backdrop_available),
        );
    });
    let text_writes = crate::render::observations::buffer_write_bytes(|| {
        pipeline
            .text
            .prepare_with_dirty(gpu, &update.snapshot, &[], &moved, None);
    });
    assert_eq!(bg_writes, 0);
    assert_eq!(text_writes, 0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_sticky_prompt_header_renders_updates_palette_and_hides_properly() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default()).unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());

    let mut terminal = Terminal::new_headless(8, 24);
    terminal
        .put_str("\x1b]133;A\x07\x1b[32mprompt\x1b[0m\r\n\x1b]133;B\x07build\r\n\x1b]133;C\x07");
    for i in 0..16 {
        terminal.put_str(&format!("\x1b[44moutput-{i:02}\x1b[0m\r\n"));
    }
    terminal.put_str("\x1b]133;D;0\x07");

    let live = terminal.read_update(Instant::now());
    assert!(live.sticky_prompt.is_none());
    let mut pipeline = TerminalRenderPipeline::new(gpu, (320, 220), fonts, metrics, &live).unwrap();
    assert!(pipeline.prepare(gpu, &live, false));
    assert!(!pipeline.sticky_header_for_test().is_active());

    // Scrolling into output activates the sticky prompt header.
    terminal.command_scroll_up(8);
    let scrolled = terminal.read_update(Instant::now());
    assert!(scrolled.sticky_prompt.is_some());
    assert!(pipeline.prepare(gpu, &scrolled, false));
    assert!(pipeline.sticky_header_for_test().is_active());

    let render_pass = |pipeline: &TerminalRenderPipeline| {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sticky header test target"),
            size: wgpu::Extent3d {
                width: 320,
                height: 220,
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
                label: Some("sticky header pass"),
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
            pipeline.draw(&mut pass);
        }
        queue.submit(Some(encoder.finish()));
    };
    render_pass(&pipeline);

    // Theme palette change re-prepares cleanly.
    terminal.put_bytes(b"\x1b]11;#112233\x07");
    let rethemed = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &rethemed, false));
    assert!(pipeline.sticky_header_for_test().is_active());
    render_pass(&pipeline);

    // 1-row -> 2-row sticky header transition rasterizes unseen glyphs via the shared atlas.
    terminal.put_str("\x1b]133;A\x07Ωλ-top\r\n\x1b]133;B\x07Ж-cmd\r\n\x1b]133;C\x07");
    for i in 0..16 {
        terminal.put_str(&format!("two-{i:02}\r\n"));
    }
    terminal.put_str("\x1b]133;D;0\x07");
    terminal.screen.scroll_to_bottom();
    terminal.command_scroll_up(8);
    let two_row = terminal.read_update(Instant::now());
    assert_eq!(two_row.sticky_prompt.as_ref().unwrap().row_count(), 2);
    assert!(pipeline.prepare(gpu, &two_row, false));
    assert!(pipeline.sticky_header_for_test().is_active());
    {
        let shared = pipeline.shared_resources().inner.borrow();
        assert!(shared.scalar_atlas.glyph_by_char('Ω').is_some());
        assert!(shared.scalar_atlas.glyph_by_char('λ').is_some());
        assert!(shared.scalar_atlas.glyph_by_char('Ж').is_some());
    }
    render_pass(&pipeline);

    // Alternate screen hides sticky header.
    terminal.put_bytes(b"\x1b[?1049h");
    let alt = terminal.read_update(Instant::now());
    assert!(alt.sticky_prompt.is_none());
    assert!(pipeline.prepare(gpu, &alt, false));
    assert!(!pipeline.sticky_header_for_test().is_active());
    terminal.put_bytes(b"\x1b[?1049l");

    // Short viewport (< 5 rows) hides sticky header.
    terminal.resize_if_changed(crate::TerminalSize { rows: 4, cols: 24 });
    terminal.command_scroll_up(4);
    let short = terminal.read_update(Instant::now());
    assert!(short.sticky_prompt.is_none());
    assert!(pipeline.prepare(gpu, &short, false));
    assert!(!pipeline.sticky_header_for_test().is_active());
}

#[test]
#[ignore = "gpu: OSC 133 duration pills render inline, in sticky header, hide on overlap/alt, and follow palette"]
fn gpu_osc133_duration_pills_render_inline_sticky_and_follow_palette() {
    use std::time::Duration;
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default()).unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let t0 = Instant::now();
    let mut terminal = crate::Terminal::new_headless(10, 40);

    // Completed short command emits inline pill.
    terminal.put_str_at("\x1b]133;A\x07$ \x1b]133;B\x07ok\x1b]133;C\x07\r\n", t0);
    terminal.put_str_at("done\r\n\x1b]133;D;0\x07", t0 + Duration::from_millis(42));
    let inline = terminal.read_update(t0 + Duration::from_millis(42));
    let mut pipeline =
        TerminalRenderPipeline::new(gpu, (420, 240), fonts, metrics, &inline).unwrap();
    assert!(pipeline.prepare(gpu, &inline, false));
    assert_eq!(pipeline.text_for_test().command_duration_pill_count(), 1);
    assert_eq!(pipeline.sticky_header_for_test().duration_pill_count(), 0);

    let render_pass = |pipeline: &TerminalRenderPipeline| {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("duration pill test target"),
            size: wgpu::Extent3d {
                width: 420,
                height: 240,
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
                label: Some("duration pill pass"),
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
            pipeline.draw(&mut pass);
        }
        queue.submit(Some(encoder.finish()));
    };
    render_pass(&pipeline);

    // Long completed command scrolled up displays duration pill inside StickyPromptHeader.
    terminal.put_str_at("\x1b]133;A\x07$ \x1b]133;B\x07big\x1b]133;C\x07\r\n", t0);
    for i in 0..20 {
        terminal.put_str(&format!("out-{i:02}\r\n"));
    }
    terminal.put_str_at("\x1b]133;D;2\x07", t0 + Duration::from_millis(1_250));
    terminal.command_scroll_up(8);
    let scrolled = terminal.read_update(t0 + Duration::from_millis(1_250));
    assert!(pipeline.prepare(gpu, &scrolled, false));
    assert!(pipeline.sticky_header_for_test().is_active());
    assert_eq!(pipeline.sticky_header_for_test().duration_pill_count(), 1);
    render_pass(&pipeline);

    // Live terminal theme change re-prepares cleanly.
    terminal.put_bytes(b"\x1b]11;#142030\x07");
    let rethemed = terminal.read_update(t0 + Duration::from_millis(1_300));
    assert!(pipeline.prepare(gpu, &rethemed, false));
    assert_eq!(pipeline.sticky_header_for_test().duration_pill_count(), 1);
    render_pass(&pipeline);

    // Alternate screen hides both inline and sticky duration pills.
    terminal.put_bytes(b"\x1b[?1049h");
    let alt = terminal.read_update(t0 + Duration::from_millis(1_400));
    assert!(pipeline.prepare(gpu, &alt, false));
    assert_eq!(pipeline.text_for_test().command_duration_pill_count(), 0);
    assert_eq!(pipeline.sticky_header_for_test().duration_pill_count(), 0);
}

#[test]
#[ignore = "gpu: scroll-ring fast path must match fresh pipeline pixel-for-pixel"]
fn gpu_scroll_ring_matches_fresh_pipeline_pixel_for_pixel() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let surface_size = (360u32, 320u32);
    // Share one font/atlas resource across live and fresh pipelines so both
    // sample identical DirectWrite glyph bitmaps (avoiding Windows FontCache
    // cold-start ±1/16 alpha variance on hinted fonts like Courier New) while
    // keeping all per-pane scroll-ring, instance-buffer, background-span, and
    // uniform state completely fresh.
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default())
        .expect("test system font");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics).unwrap();
    let render = |pipeline: &TerminalRenderPipeline| -> Vec<u8> {
        let target = crate::test_gpu::readback::target(
            &device,
            "scroll-ring",
            surface_size.0,
            surface_size.1,
            format,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scroll-ring gpu test pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pipeline.draw(&mut pass);
        }
        crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        )
    };
    let assert_matches_fresh = |label: &str, terminal: &Terminal, live_pixels: &[u8]| {
        let snap = terminal.read_update(Instant::now());
        let mut fresh =
            TerminalRenderPipeline::new_with_shared(gpu, surface_size, shared.clone(), &snap)
                .unwrap();
        assert!(fresh.prepare(gpu, &snap, true));
        let fresh_pixels = render(&fresh);
        assert_eq!(
            live_pixels.len(),
            fresh_pixels.len(),
            "{label}: buffer size mismatch"
        );
        if live_pixels != fresh_pixels.as_slice() {
            let first = live_pixels
                .iter()
                .zip(&fresh_pixels)
                .position(|(a, b)| a != b)
                .unwrap();
            let px = first / 4;
            let x = px as u32 % surface_size.0;
            let y = px as u32 / surface_size.0;
            panic!(
                "{label}: first pixel mismatch at ({x}, {y}) live={:?} fresh={:?}",
                &live_pixels[px * 4..px * 4 + 4],
                &fresh_pixels[px * 4..px * 4 + 4]
            );
        }
    };

    let mut terminal = Terminal::new_headless(10, 32);
    // Populate 10 rows with ANSI foregrounds, one non-default background row, and plain rows.
    for row in 0..10 {
        if row == 3 {
            terminal.put_str(&format!("\x1b[44;37mBG-ROW-{row:02} padded\x1b[0m"));
        } else if row % 2 == 0 {
            terminal.put_str(&format!("\x1b[32mLINE-{row:02}\x1b[0m plain"));
        } else {
            terminal.put_str(&format!("ROW-{row:02} default"));
        }
        if row < 9 {
            terminal.put_str("\r\n");
        }
    }
    let init = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new_with_shared(gpu, surface_size, shared.clone(), &init).unwrap();
    assert!(pipeline.prepare(gpu, &init, true));
    assert!(terminal.acknowledge_update(&init));

    // (a) 1-line live scroll up.
    terminal.put_str("\r\nSCROLL-A");
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("1-line scroll", &terminal, &render(&pipeline));

    // (b) 3-line live scroll up.
    terminal.put_str("\r\nSCROLL-B1\r\n\x1b[31mSCROLL-B2\x1b[0m\r\nSCROLL-B3");
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("3-line scroll", &terminal, &render(&pipeline));

    // (c) Viewport history scroll up(2) then down(1).
    terminal.command_scroll_up(2);
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("viewport scroll up 2", &terminal, &render(&pipeline));
    terminal.command_scroll_down(1);
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("viewport scroll down 1", &terminal, &render(&pipeline));
    terminal.command_scroll_to_bottom();
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));

    // (d) Scroll 1 line + in-place edit on row 3.
    terminal.put_str("\r\nSCROLL-D\x1b[3;1HEDIT");
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("scroll+edit", &terminal, &render(&pipeline));

    // (e) Scroll non-default background row completely off-screen (verifies had_spans eviction).
    for i in 0..10 {
        terminal.put_str(&format!("\r\nEVICT-{i:02}"));
        let upd = terminal.read_update(Instant::now());
        assert!(pipeline.prepare(gpu, &upd, true));
        assert!(terminal.acknowledge_update(&upd));
    }
    assert_matches_fresh("evict bg spans", &terminal, &render(&pipeline));
}

#[test]
#[ignore = "gpu: resize+scroll without sync_viewport must not panic and must match fresh pipeline"]
fn gpu_scroll_ring_handles_resize_plus_scroll_without_sync_viewport() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let surface_size = (360u32, 360u32);
    // Share one font/atlas resource across live and fresh pipelines so both
    // sample identical DirectWrite glyph bitmaps (avoiding Windows FontCache
    // cold-start ±1/16 alpha variance on hinted fonts like Courier New) while
    // keeping all per-pane scroll-ring, instance-buffer, background-span, and
    // uniform state completely fresh.
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default())
        .expect("test system font");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let shared = SharedTerminalRenderResources::new(gpu, fonts, metrics).unwrap();
    let render = |pipeline: &TerminalRenderPipeline| -> Vec<u8> {
        let target = crate::test_gpu::readback::target(
            &device,
            "resize-scroll",
            surface_size.0,
            surface_size.1,
            format,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("resize-scroll gpu test pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pipeline.draw(&mut pass);
        }
        crate::test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        )
    };
    let assert_matches_fresh = |label: &str, terminal: &Terminal, live_pixels: &[u8]| {
        let snap = terminal.read_update(Instant::now());
        let mut fresh =
            TerminalRenderPipeline::new_with_shared(gpu, surface_size, shared.clone(), &snap)
                .unwrap();
        assert!(fresh.prepare(gpu, &snap, true));
        assert_eq!(
            live_pixels,
            render(&fresh).as_slice(),
            "{label}: pixel mismatch"
        );
    };

    let mut terminal = Terminal::new_headless(10, 24);
    for r in 0..10 {
        terminal.put_str(&format!("\x1b[4{}mR{r:02}\x1b[0m text", (r % 5) + 1));
        if r < 9 {
            terminal.put_str("\r\n");
        }
    }
    let init = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new_with_shared(gpu, surface_size, shared.clone(), &init).unwrap();
    assert!(pipeline.prepare(gpu, &init, true));
    assert!(terminal.acknowledge_update(&init));

    // Grow 10 -> 12 rows + 1-line scroll without calling sync_viewport.
    terminal.resize_if_changed(crate::TerminalSize { rows: 12, cols: 24 });
    terminal.put_str("\r\nGROW-SCROLL");
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("10->12 grow+scroll", &terminal, &render(&pipeline));

    // Shrink 12 -> 10 rows + 1-line scroll without calling sync_viewport.
    terminal.resize_if_changed(crate::TerminalSize { rows: 10, cols: 24 });
    terminal.put_str("\r\nSHRINK-SCROLL");
    let upd = terminal.read_update(Instant::now());
    assert!(pipeline.prepare(gpu, &upd, true));
    assert!(terminal.acknowledge_update(&upd));
    assert_matches_fresh("12->10 shrink+scroll", &terminal, &render(&pipeline));
}

#[test]
#[ignore = "gpu: self-clipped rounded_clip must clip all terminal layers (AntiAlias and HardEdge)"]
fn gpu_rounded_clip_clips_all_terminal_layers_including_scrollbar_cursor_selection_and_boxes() {
    let (device, queue) = crate::test_gpu::device();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let gpu = TerminalGpuAccess::new(&device, &queue, format);
    let surface_size = (240u32, 160u32);

    let mut terminal = Terminal::new_headless(8, 24);
    terminal.put_str("\x1b[44;4m┌────────────────────┐\x1b[0m\r\n");
    for i in 0..16 {
        terminal.put_str(&format!("\x1b[32;4mSCROLL-{i:02} ───────\x1b[0m\r\n"));
    }
    terminal.put_str("\x1b[41;37m└────────────────────┘\x1b[0m");
    // Scroll slightly so scrollbar thumb is visible along the right edge near corners.
    terminal.command_scroll_up(4);

    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings::default())
        .expect("test system font");
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let init = terminal.read_update(Instant::now());
    let mut pipeline =
        TerminalRenderPipeline::new(gpu, surface_size, fonts, metrics, &init).unwrap();

    // Select the visible viewport to exercise selection quads across corners too.
    let vp_plain = pipeline.viewport();
    terminal.pointer.set_viewport(vp_plain);
    for (phase, pos) in [
        (crate::input::TerminalPointerPhase::Down, (0.0, 0.0)),
        (crate::input::TerminalPointerPhase::Move, (230.0, 150.0)),
        (crate::input::TerminalPointerPhase::Up, (230.0, 150.0)),
    ] {
        let _ = terminal.handle_event(crate::input::TerminalEvent::Pointer(
            crate::input::TerminalPointerEvent::new(
                pos,
                phase,
                crate::input::TerminalPointerButton::Left,
                1,
            ),
        ));
    }

    for hard_edge in [false, true] {
        let mut vp = vp_plain;
        vp.rounded_clip = Some(([0.0, 0.0, 240.0, 160.0], [28.0, 28.0, 28.0, 28.0]));
        vp.rounded_clip_hard_edge = hard_edge;
        pipeline.sync_viewport(vp, false);
        let upd = terminal.read_update(Instant::now());
        assert!(pipeline.prepare(gpu, &upd, true));

        let target = crate::test_gpu::readback::target(
            &device,
            "rounded-clip-all-layers",
            surface_size.0,
            surface_size.1,
            format,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rounded-clip-all-layers pass"),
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
        let alpha_at = |x: u32, y: u32| pixels[((y * surface_size.0 + x) * 4 + 3) as usize];
        // All 4 far corner pixels lie outside radius=28 arc and must have alpha == 0.
        for (cx, cy) in [
            (1, 1),
            (238, 1),
            (1, 158),
            (238, 158),
            (4, 4),
            (235, 4),
            (4, 155),
            (235, 155),
        ] {
            assert_eq!(
                alpha_at(cx, cy),
                0,
                "hard_edge={hard_edge}: corner ({cx}, {cy}) leaked outside rounded clip"
            );
        }
        // Center interior pixel must be opaque.
        assert_eq!(
            alpha_at(120, 80),
            255,
            "hard_edge={hard_edge}: center pixel must remain opaque"
        );
        if hard_edge {
            // HardEdge coverage must be strictly binary (0 or 255) along the corner arc.
            for y in 0..28u32 {
                for x in 0..28u32 {
                    let a = alpha_at(x, y);
                    assert!(
                        a == 0 || a == 255,
                        "hard_edge=true: expected binary alpha at ({x}, {y}), got {a}"
                    );
                }
            }
        }
    }
}
