use super::*;
use crate::render::observations::{buffer_write_bytes, cell_overlay_work, ime_overlay_work};

fn blank(rows: usize, cols: usize) -> TerminalSnapshot {
    (*Terminal::new_headless(rows, cols)
        .read_update(Instant::now())
        .snapshot)
        .clone()
}

fn mark(snap: &mut TerminalSnapshot, row: usize, col: usize, suffix: &str) {
    let cell = &mut snap.cells[row * snap.cols + col];
    cell.ch = 'e';
    cell.set_suffix(suffix.into());
}

fn prepare(
    layer: &mut Text,
    gpu: TerminalGpuAccess<'_>,
    snap: &TerminalSnapshot,
    dirty: &[DirtyRange],
    viewport: &RenderViewport,
    ime: Option<&Preedit>,
) {
    layer.prepare_with_dirty(gpu, snap, dirty, viewport, ime);
}

fn idle() {
    let cells = cell_overlay_work();
    assert_eq!(cells.inspected_cells, 0, "{cells:?}");
    assert!(
        cells.built_rows.is_empty() && cells.writes.is_empty(),
        "{cells:?}"
    );
    let ime = ime_overlay_work();
    assert_eq!(ime.builds + ime.clears, 0, "{ime:?}");
    assert!(ime.writes.is_empty(), "{ime:?}");
}

fn fresh_pixels(
    layer: &Text,
    gpu: TerminalGpuAccess<'_>,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    ime: Option<&Preedit>,
) -> Vec<u8> {
    let mut fresh = Text::new_at_scale(
        gpu,
        fonts(),
        layer.metrics,
        snap,
        viewport,
        layer.palette,
        layer.raster_scale,
    )
    .unwrap();
    prepare(&mut fresh, gpu, snap, &[], viewport, ime);
    read_draw(gpu.device(), gpu.queue(), |p| fresh.draw(p))
}

fn assert_fresh(
    layer: &Text,
    gpu: TerminalGpuAccess<'_>,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    ime: Option<&Preedit>,
) {
    let actual = read_draw(gpu.device(), gpu.queue(), |p| layer.draw(p));
    assert_pixels_equal(&actual, &fresh_pixels(layer, gpu, snap, viewport, ime), 1.0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn warm_empty_and_populated_overlays_do_no_grid_work_or_writes() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    for rows in [8, 80, 240] {
        for populated in [false, true] {
            let mut snap = blank(rows, 80);
            if populated {
                mark(&mut snap, 1, 0, "\u{301}\u{327}");
                snap.cells[160].ch = '\u{301}';
                snap.cells[160].isolated_mark = true;
            }
            let (mut layer, viewport) = text(gpu, &snap);
            let composition = Preedit::new("MN", None);
            let ime = populated.then_some(&composition);
            prepare(&mut layer, gpu, &snap, &[], &viewport, ime);
            if populated {
                assert!(layer.cell_overlays.count() > 0 && layer.ime_overlay.count() > 0);
            }
            let before = read_draw(&device, &queue, |p| layer.draw(p));
            for _ in 0..3 {
                let bytes =
                    buffer_write_bytes(|| prepare(&mut layer, gpu, &snap, &[], &viewport, ime));
                idle();
                assert_eq!(bytes, 0);
            }
            assert_pixels_equal(&read_draw(&device, &queue, |p| layer.draw(p)), &before, 1.0);
            let replayed: Vec<_> = (0..snap.rows)
                .map(|row| DirtyRange {
                    row,
                    start_col: 0,
                    end_col: snap.cols,
                })
                .collect();
            prepare(&mut layer, gpu, &snap, &replayed, &viewport, ime);
            idle();
            // Row-local ordinary edits must not upload persistent mark geometry.
            snap.cells[0].ch = 'e'; // Already cached in the populated fixture.
            prepare(
                &mut layer,
                gpu,
                &snap,
                &[DirtyRange {
                    row: 0,
                    start_col: 0,
                    end_col: 1,
                }],
                &viewport,
                ime,
            );
            let work = cell_overlay_work();
            assert_eq!(work.inspected_cells, 80);
            assert_eq!(work.built_rows, [0]);
            assert!(work.writes.is_empty());
            assert_eq!(ime_overlay_work().builds, 0);
            assert_fresh(&layer, gpu, &snap, &viewport, ime);
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn local_mark_churn_uploads_only_changed_row_and_clears_removed_paint() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut snap = blank(4, 16);
    mark(&mut snap, 0, 0, "\u{301}");
    mark(&mut snap, 2, 0, "\u{301}\u{327}");
    let (mut layer, viewport) = text(gpu, &snap);
    let dirty = [DirtyRange {
        row: 0,
        start_col: 0,
        end_col: 1,
    }];
    for suffix in ["\u{301}\u{327}", "\u{327}", ""] {
        snap.cells[0].set_suffix(suffix.into());
        prepare(&mut layer, gpu, &snap, &dirty, &viewport, None);
        let work = cell_overlay_work();
        assert_eq!(work.inspected_cells, 16);
        assert_eq!(work.built_rows, [0]);
        assert!(work.writes.iter().all(|(row, _)| *row == 0));
        if !suffix.is_empty() {
            assert_eq!(work.writes.len(), 1);
        }
        assert_fresh(&layer, gpu, &snap, &viewport, None);
        // Replayed damage reuses the shared source row without reconstruction.
        prepare(&mut layer, gpu, &snap, &dirty, &viewport, None);
        idle();
    }
    // Both isolated-mark paint and filtering still match full preparation.
    snap.cells[0].ch = '\u{301}';
    snap.cells[0].isolated_mark = true;
    for hidden in [0, CellAttrs::CONCEAL] {
        snap.cells[0].attrs = CellAttrs::default();
        snap.cells[0].attrs.set(hidden);
        prepare(&mut layer, gpu, &snap, &dirty, &viewport, None);
        assert_fresh(&layer, gpu, &snap, &viewport, None);
    }
    snap.cells[0].attrs = CellAttrs::default();
    snap.cells[0].wide_continuation = true;
    prepare(&mut layer, gpu, &snap, &dirty, &viewport, None);
    assert_fresh(&layer, gpu, &snap, &viewport, None);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn ime_changes_and_cancellation_never_rescan_cell_overlays() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut snap = blank(4, 16);
    mark(&mut snap, 2, 0, "\u{301}");
    snap.cells[32 + 1].ch = 'M';
    snap.cells[32 + 2].ch = 'N';
    let (mut layer, viewport) = text(gpu, &snap);
    for input in ["M", "N", "MN"] {
        let preedit = Preedit::new(input, None);
        prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&preedit));
        assert_eq!(cell_overlay_work().inspected_cells, 0);
        assert!(cell_overlay_work().writes.is_empty());
        assert_eq!(ime_overlay_work().builds, 1);
        assert_fresh(&layer, gpu, &snap, &viewport, Some(&preedit));
        let caret_only = Preedit::new(input, Some((0, 0)));
        prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&caret_only));
        idle();
    }
    snap.cursor_x = 3;
    let preedit = Preedit::new("MN", None);
    prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&preedit));
    assert_eq!(cell_overlay_work().inspected_cells, 0);
    assert_eq!(ime_overlay_work().builds, 1);
    assert_fresh(&layer, gpu, &snap, &viewport, Some(&preedit));
    let empty = Preedit::new("", None);
    for ime in [Some(&empty), None, Some(&empty), None] {
        let was_visible = layer.ime_overlay.count() > 0;
        let bytes = buffer_write_bytes(|| prepare(&mut layer, gpu, &snap, &[], &viewport, ime));
        assert_eq!(bytes, 0);
        assert_eq!(ime_overlay_work().clears, usize::from(was_visible));
        assert_eq!(ime_overlay_work().builds, 0);
        assert_eq!(layer.ime_overlay.count(), 0);
        assert_eq!(cell_overlay_work().inspected_cells, 0);
        assert_fresh(&layer, gpu, &snap, &viewport, ime);
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn palette_geometry_metrics_and_resize_refresh_both_projections() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut snap = blank(4, 16);
    mark(&mut snap, 1, 0, "\u{301}");
    let (mut layer, mut viewport) = text(gpu, &snap);
    let ime = Preedit::new("M", None);
    prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&ime));
    for transition in 0..4 {
        match transition {
            0 => layer.set_palette(Palette {
                foreground: harbor_config::Rgba::from_rgba8(0, 255, 0, 128),
                ..Palette::default()
            }),
            1 => {
                viewport.allocation_origin = (5.0, 7.0);
                layer.invalidate_projection();
            }
            2 => {
                layer.metrics.ascent += 1.0;
                layer.invalidate_projection();
            }
            _ => {
                snap = blank(3, 20);
                mark(&mut snap, 1, 0, "\u{301}");
            }
        }
        prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&ime));
        assert_eq!(cell_overlay_work().built_rows.len(), snap.rows);
        assert_eq!(ime_overlay_work().builds, 1);
        assert_fresh(&layer, gpu, &snap, &viewport, Some(&ime));
        prepare(&mut layer, gpu, &snap, &[], &viewport, Some(&ime));
        idle();
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn referenced_glyph_admission_and_repack_refresh_without_cell_damage() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut snap = blank(4, 16);
    mark(&mut snap, 1, 0, "\u{301}");
    mark(&mut snap, 2, 0, "\u{327}");
    let f = fonts();
    let metrics = TextMetrics::from_font_metrics(f.font_metrics());
    let viewport = RenderViewport::with_surface(
        metrics.cell_width,
        metrics.line_height,
        (256, 128),
        (256, 128),
    );
    let mut atlas = GlyphAtlas::new();
    let palette = Palette::default();
    let mut cells = CellOverlays::default();
    let mut ime = ImeOverlay::default();
    let composition = Preedit::new("M", None);
    let suppressed = std::collections::HashSet::new();
    let update = |cells: &mut CellOverlays, ime: &mut ImeOverlay, atlas: &GlyphAtlas| {
        cells.prepare(
            gpu,
            &snap,
            OverlayView {
                atlas,
                metrics: &metrics,
                palette: &palette,
                viewport: &viewport,
            },
            OverlayDamage {
                suppressed: &suppressed,
                preedit_spans: &[],
                dirty: &[],
                force_full: false,
            },
        );
        ime.prepare(
            gpu,
            &snap,
            Some(&composition),
            OverlayView {
                atlas,
                metrics: &metrics,
                palette: &palette,
                viewport: &viewport,
            },
        );
    };
    update(&mut cells, &mut ime, &atlas);
    assert_eq!(cells.count() + ime.count(), 0);
    atlas.rasterize_new(&f, &['\u{301}', '\u{327}', 'M']);
    update(&mut cells, &mut ime, &atlas);
    assert_eq!(cell_overlay_work().built_rows, [1, 2]);
    assert_eq!(cell_overlay_work().writes.len(), 2);
    assert_eq!(ime_overlay_work().builds, 1);
    assert!(cells.count() > 0 && ime.count() > 0);
    let old = *atlas.glyph_by_char('M').unwrap();
    atlas.rasterize_new(&f, &['Z']);
    let bytes = buffer_write_bytes(|| update(&mut cells, &mut ime, &atlas));
    idle();
    assert_eq!(
        bytes, 0,
        "unrelated additions must not upload dependent geometry"
    );
    atlas.rebuild(&f, &['\u{301}', '\u{327}', 'M', 'Á', '中', 'Q', 'g', 'W']);
    let new = atlas.glyph_by_char('M').unwrap();
    assert_ne!((old.atlas_x, old.atlas_y), (new.atlas_x, new.atlas_y));
    update(&mut cells, &mut ime, &atlas);
    assert_eq!(cell_overlay_work().built_rows, [1, 2]);
    assert_eq!(ime_overlay_work().builds, 1);
    // Fresh retained projections with the current atlas are the full oracle.
    let group_layout = crate::render::gpu::create_texture_bind_group_layout(&device);
    let gpu_atlas = GpuGlyphAtlas::new(&device, &queue, &group_layout, &atlas);
    let vp_layout = crate::render::gpu::create_viewport_bind_group_layout(&device);
    let unclipped = crate::render::gpu::ViewportUniformBuffer::unclipped(&device, &vp_layout);
    let colored_pipeline = crate::render::gpu::create_colored_quad_pipeline(
        gpu.device(),
        gpu.format(),
        "test colored quad pipeline",
    );
    let pipeline = Text::create_pipeline(gpu.device(), gpu.format(), &group_layout);
    let actual = read_draw(&device, &queue, |p| {
        p.set_bind_group(1, unclipped.bind_group(), &[]);
        cells.draw(p, &pipeline, gpu_atlas.bind_group());
        ime.draw(
            p,
            &colored_pipeline,
            unclipped.bind_group(),
            &pipeline,
            gpu_atlas.bind_group(),
        );
    });
    let mut fresh_cells = CellOverlays::default();
    let mut fresh_ime = ImeOverlay::default();
    update(&mut fresh_cells, &mut fresh_ime, &atlas);
    let expected = read_draw(&device, &queue, |p| {
        p.set_bind_group(1, unclipped.bind_group(), &[]);
        fresh_cells.draw(p, &pipeline, gpu_atlas.bind_group());
        fresh_ime.draw(
            p,
            &colored_pipeline,
            unclipped.bind_group(),
            &pipeline,
            gpu_atlas.bind_group(),
        );
    });
    assert_pixels_equal(&actual, &expected, 1.0);
}

#[test]
#[ignore = "Windows native fonts and GPU; run explicitly"]
fn sequence_capacity_release_invalidates_marks_beyond_content_damage() {
    use harbor_text::{
        CompleteKind, PresentationTile, SequenceOutcome, SequencePresentation, TileBounds,
    };
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut snap = blank(4, 16);
    for row in [0, 1] {
        let cell = &mut snap.cells[row * 16];
        cell.ch = '😀';
        cell.width = 2;
        cell.set_suffix("\u{301}".into());
    }
    snap.cells[16].fg = Color::Rgb(255, 0, 0);
    mark(&mut snap, 2, 0, "\u{327}");
    let (mut layer, viewport) = text(gpu, &snap);
    let mut requests: Vec<_> = layer.with_color_atlas(|a| a.entries.keys().cloned().collect());
    assert_eq!(requests.len(), 2);
    requests.sort_by_key(|r| r.foreground == [255, 0, 0, 255]);
    let presentation_gen = layer.with_fonts(|f| f.presentation_generation());
    layer.with_color_atlas_mut(|a| a.clear_all());
    layer
        .sequences
        .sync_atlas_for_test(&requests, presentation_gen, |_| SequencePresentation {
            generation: presentation_gen,
            outcome: SequenceOutcome::Complete {
                kind: CompleteKind::Color,
                tile: PresentationTile {
                    bounds: TileBounds {
                        left: 0,
                        top: 0,
                        width: 512,
                        height: 512,
                    },
                    image_formats: 0,
                    rgba: std::sync::Arc::from([128u8, 0, 0, 128].repeat(512 * 512)),
                },
                runs: vec![],
            },
        });
    layer.invalidate_projection();
    prepare(&mut layer, gpu, &snap, &[], &viewport, None);
    assert!(layer.sequences.is_suppressed(0));
    assert!(!layer.sequences.is_suppressed(16));
    let previous = layer.cell_overlays.count();
    assert!(previous >= 12);
    snap.cells[0] = Cell::default();
    prepare(
        &mut layer,
        gpu,
        &snap,
        &[DirtyRange {
            row: 0,
            start_col: 0,
            end_col: 2,
        }],
        &viewport,
        None,
    );
    assert!(layer.sequences.is_suppressed(16));
    assert_eq!(cell_overlay_work().built_rows, [0, 1]);
    assert_eq!(cell_overlay_work().inspected_cells, 32);
    assert_eq!(layer.cell_overlays.count(), previous - 6);
    assert!(
        cell_overlay_work().writes.is_empty(),
        "suppression clears drawings without uploading unaffected rows"
    );
    let mut full = CellOverlays::default();
    layer.with_scalar_atlas(|atlas| {
        full.prepare(
            gpu,
            &snap,
            OverlayView {
                atlas,
                metrics: &layer.metrics,
                palette: &layer.palette,
                viewport: &viewport,
            },
            OverlayDamage {
                suppressed: layer.sequences.suppressed_cells(),
                preedit_spans: &[],
                dirty: &[],
                force_full: true,
            },
        );
    });
    let actual = read_draw(&device, &queue, |p| layer.draw(p));
    let expected = read_draw(&device, &queue, |p| {
        layer.draw_with_custom_overlays(p, &full, (snap.rows * snap.cols * 6) as u32);
    });
    assert_pixels_equal(&actual, &expected, 1.0);
}

#[test]
#[ignore = "Windows native fonts and GPU; run explicitly"]
fn structural_and_rejected_updates_preserve_overlay_damage_until_resume() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut engine = Terminal::new_headless(4, 16);
    engine.put_str("e\u{301}\r\n\u{301}");
    let first = engine.read_update(Instant::now());
    let f = fonts();
    let metrics = TextMetrics::from_font_metrics(f.font_metrics());
    let mut pipeline = TerminalRenderPipeline::new(gpu, (256, 128), f, metrics, &first).unwrap();
    assert!(pipeline.prepare(gpu, &first, false));
    assert!(engine.acknowledge_update(&first));
    for step in 0..7 {
        match step {
            0 => engine.put_str("\x1b[1;1He\u{327}\x1b[3;1H\u{301}"),
            1 => engine.put_str("\r\ne\u{301}\r\ne\u{327}\r\n\u{301}\r\nend"),
            2 => {
                engine.command_scroll_to_top();
            }
            3 => {
                engine.command_scroll_to_bottom();
            }
            4 => engine.put_str("\x1b[?1049he\u{327}"),
            5 => engine.put_str("\x1b[?1049l"),
            _ => engine.resize(3, 12),
        }
        let skipped = engine.read_update(Instant::now());
        let mut rejected = skipped.clone();
        std::sync::Arc::make_mut(&mut rejected.projection.snapshot).cols = 0;
        assert!(!pipeline.prepare(gpu, &rejected, false));
        assert!(!engine.acknowledge_update(&rejected));
        engine.put_str("\x1b[2;4He\u{327}");
        assert!(!engine.acknowledge_update(&skipped));
        let current = engine.read_update(Instant::now());
        assert!(pipeline.prepare(gpu, &current, false));
        assert!(pipeline.text_for_test().cell_overlays.count() > 0);
        assert_fresh(
            pipeline.text_for_test(),
            gpu,
            &current.snapshot,
            &pipeline.viewport(),
            current.preedit.as_ref(),
        );
        assert!(engine.acknowledge_update(&current));
        let clean = engine.read_update(Instant::now());
        assert!(pipeline.prepare(gpu, &clean, false));
        // Even review's conservative full damage can reuse shared source rows.
        idle();
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn preedit_masks_underlying_cells_with_opaque_backdrop_without_rescanning_overlays() {
    let (device, queue) = test_gpu();
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut filled = blank(4, 16);
    for (col, ch) in "ABCDEFGH".chars().enumerate() {
        filled.cells[col].ch = ch;
    }
    filled.cursor_x = 1;
    filled.cursor_y = 0;
    // Reference has blanks in the preedit span [1, 5) ("中 a" => width 2 + 1 + 1 = 4 -> [1, 5)).
    let mut masked_ref = filled.clone();
    for col in 1..5 {
        masked_ref.cells[col].ch = ' ';
    }

    let (mut layer, viewport) = text(gpu, &filled);
    let (mut ref_layer, _) = text(gpu, &masked_ref);
    let preedit = Preedit::new("中 a", None);

    prepare(&mut layer, gpu, &filled, &[], &viewport, None);
    let without_ime = read_draw(&device, &queue, |p| layer.draw(p));

    prepare(&mut layer, gpu, &filled, &[], &viewport, Some(&preedit));
    assert_eq!(cell_overlay_work().inspected_cells, 0);
    assert!(cell_overlay_work().writes.is_empty());
    assert!(layer.ime_overlay.count() > 0);
    assert!(layer.ime_overlay.underline_count() >= 6);

    prepare(
        &mut ref_layer,
        gpu,
        &masked_ref,
        &[],
        &viewport,
        Some(&preedit),
    );
    let actual = read_draw(&device, &queue, |p| layer.draw(p));
    let expected = read_draw(&device, &queue, |p| ref_layer.draw(p));

    let (span_l, span_t, _, span_b) = viewport.cell_bounds(0, 1);
    let (_, _, span_r, _) = viewport.cell_bounds(0, 4);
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
                "underlying glyph bled into preedit span at ({x}, {y})"
            );
        }
    }

    // Characters after the preedit span remain untouched.
    let (after_l, _, _, _) = viewport.cell_bounds(0, 5);
    let (_, _, after_r, _) = viewport.cell_bounds(0, 7);
    let ax0 = after_l.ceil().max(0.0) as usize;
    let ax1 = after_r.floor().min(256.0) as usize;
    for y in y0..y1 {
        for x in ax0..ax1 {
            let i = (y * 256 + x) * 4;
            assert_eq!(
                &actual[i..i + 4],
                &without_ime[i..i + 4],
                "following text changed after preedit span at ({x}, {y})"
            );
        }
    }
}
