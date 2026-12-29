use super::super::DwriteState;
use super::*;

fn state() -> DwriteState {
    DwriteState::open_primary_with_sink(
        Some("Consolas"),
        &[],
        32.0,
        Rc::new(crate::lifecycle::TracingFontLifecycleSink),
    )
    .unwrap()
}
fn request(s: &str) -> SequenceRequest {
    SequenceRequest::new(
        s,
        FontSize::new(32.0).unwrap(),
        FontSize::new(96.0).unwrap(),
    )
}

// Use a real native face, but control metadata independently of installed shaping.
fn validation_run() -> OwnedRun {
    let s = state();
    let layout = make_layout(&s.session, &request("♥")).unwrap();
    let mut run = capture(&layout).unwrap().remove(0);
    run.info.utf16_start = 0;
    run.info.utf16_len = 2;
    run.info.glyphs = vec![1, 2];
    run.info.clusters = vec![0, 0];
    run
}

#[test]
fn validation_requires_one_run_covering_the_entire_source() {
    assert_eq!(validate_runs(&[validation_run()], 2), Ok(()));
    for (start, len) in [(1, 1), (0, 1), (0, 3), (2, 2), (0, 0)] {
        let mut run = validation_run();
        run.info.utf16_start = start;
        run.info.utf16_len = len;
        run.info.clusters = vec![0; len as usize];
        assert_eq!(
            validate_runs(&[run], 2),
            Err(UnsupportedReason::UnjoinedSequence),
            "range {start}..{}",
            start + len
        );
    }
    // Even disjoint runs with full coverage are not an atomic retained unit.
    let mut first = validation_run();
    first.info.utf16_len = 1;
    first.info.clusters = vec![0];
    let mut second = validation_run();
    second.info.utf16_start = 1;
    second.info.utf16_len = 1;
    second.info.clusters = vec![0];
    assert_eq!(
        validate_runs(&[first, second], 2),
        Err(UnsupportedReason::UnjoinedSequence)
    );
    assert_eq!(
        validate_runs(&[validation_run(), validation_run()], 2),
        Err(UnsupportedReason::UnjoinedSequence)
    );
}

#[test]
fn validation_requires_valid_identical_clusters_not_one_glyph() {
    for clusters in [
        vec![],
        vec![0],
        vec![0, 0, 0],
        vec![2, 2],
        vec![0, 2],
        vec![0, 1],
    ] {
        let mut run = validation_run();
        run.info.clusters = clusters;
        assert_eq!(
            validate_runs(&[run], 2),
            Err(UnsupportedReason::UnjoinedSequence)
        );
    }
    // A shared nonzero cluster index and multiple glyphs remain valid.
    let mut run = validation_run();
    run.info.clusters = vec![1, 1];
    assert_eq!(validate_runs(&[run], 2), Ok(()));
    let mut run = validation_run();
    run.info.glyphs.clear();
    assert_eq!(
        validate_runs(&[run], 2),
        Err(UnsupportedReason::UnjoinedSequence)
    );
}

#[test]
fn validation_missing_glyph_wins_over_range_cluster_and_run_errors() {
    assert_eq!(validate_runs(&[], 2), Err(UnsupportedReason::MissingGlyph));
    let mut missing = validation_run();
    missing.info.glyphs = vec![0];
    missing.info.utf16_start = 1;
    missing.info.clusters = vec![9];
    assert_eq!(
        validate_runs(&[missing], 2),
        Err(UnsupportedReason::MissingGlyph)
    );
    let mut invalid = validation_run();
    invalid.info.clusters.clear();
    let mut missing = validation_run();
    missing.info.glyphs.push(0);
    assert_eq!(
        validate_runs(&[invalid, missing], 2),
        Err(UnsupportedReason::MissingGlyph)
    );
}

#[test]
fn rejected_shapes_do_not_consume_face_ids() {
    let s = state();
    let mut next_face = 41;
    for source in ["♥\u{10ffff}", "😀😀", "👩\u{200d}", "👩\u{200d}A"] {
        assert!(
            shape(&s.session, &request(source), &mut next_face).is_err(),
            "{source:?}"
        );
        assert_eq!(next_face, 41, "{source:?}");
    }
    let shaped = shape(&s.session, &request("♥"), &mut next_face).unwrap();
    assert_eq!(next_face, 42);
    assert_eq!(shaped.runs[0].info.face, FaceId::new(41));
}

#[test]
fn cjk_rasterization_does_not_initialize_offscreen_resources() {
    let s = state();
    for size in [14.0f32, 24.0] {
        for ch in ['中', '国', '永', 'A'] {
            let crate::GlyphResolution::Available(key) = s.resolve(ch, size, 0) else {
                continue;
            };
            let (bounds, pixels) = s.rasterize_cjk(key);
            assert!(bounds.width > 0 && bounds.height > 0, "{ch}@{size}");
            assert_eq!(pixels.len(), bounds.width * bounds.height);
        }
    }
    let crate::GlyphResolution::Available(space) = s.resolve(' ', 24.0, 0) else {
        panic!("missing space");
    };
    let (bounds, pixels) = s.rasterize_cjk(space);
    assert_eq!((bounds.width, bounds.height), (0, 0));
    assert!(pixels.is_empty());
    assert!(bounds.advance_width > 0.0);
    assert!(s.sequence.borrow().offscreen.is_none());
    assert_eq!(s.sequence_cache_stats().offscreen_creations, 0);
}

#[test]
fn directwrite_cjk_matches_direct2d_grayscale_exactly() {
    let s = state();
    let off = Offscreen::new(&s.session.factory).unwrap();
    let neutral = unsafe {
        let defaults = s.session.factory.CreateRenderingParams().unwrap();
        s.session
            .factory
            .CreateCustomRenderingParams(
                1.0,
                0.0,
                0.0,
                defaults.GetClearTypeLevel(),
                defaults.GetPixelGeometry(),
                defaults.GetRenderingMode(),
                DWRITE_GRID_FIT_MODE_DEFAULT,
            )
            .unwrap()
    };

    let d2d_raster = |key: crate::GlyphKey| -> Option<(crate::GlyphBitmapBounds, Vec<u8>)> {
        let faces = s.session.faces.borrow();
        let face = faces.get(key.face_id)?;
        let glyph = u16::try_from(key.glyph_id.get()).ok()?;
        let mut metrics = DWRITE_FONT_METRICS::default();
        unsafe { face.GetMetrics(&mut metrics) };
        let px = key.size.get();
        let advance = super::super::design_advance(face, glyph).ok()?
            * (px / f32::from(metrics.designUnitsPerEm));
        let side = (2 * (px.ceil() as u32 + 4)).min(SEQUENCE_TILE_SIDE);
        let bx = side / 4;
        let by = side * 3 / 4;
        let region = D2D_RECT_U {
            left: 0,
            top: 0,
            right: side,
            bottom: side,
        };
        let run = RunGuard(DWRITE_GLYPH_RUN {
            fontFace: std::mem::ManuallyDrop::new(Some(face.clone())),
            fontEmSize: px,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &advance,
            ..Default::default()
        });
        unsafe {
            let brush = off
                .context
                .CreateSolidColorBrush(&rgba_color([255; 4]), None)
                .unwrap();
            let saved = off.context.GetTextRenderingParams().ok();
            off.context.SetTextRenderingParams(&neutral);
            off.context.BeginDraw();
            off.context.Clear(Some(&D2D1_COLOR_F::default()));
            off.context.DrawGlyphRun(
                Vector2 {
                    X: bx as f32,
                    Y: by as f32,
                },
                &run.0,
                None,
                &brush,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            off.context.EndDraw(None, None).unwrap();
            off.context.SetTextRenderingParams(saved.as_ref());
            off.readback
                .CopyFromBitmap(None, &off.target, Some(&region))
                .unwrap();
            let mapped = off.readback.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let side_usize = side as usize;
            let (mut left, mut top, mut right, mut bottom) = (side_usize, side_usize, 0, 0);
            for y in 0..side_usize {
                let row = std::slice::from_raw_parts(
                    mapped.bits.add(y * mapped.pitch as usize),
                    side_usize * 4,
                );
                for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                    if pixel[3] != 0 {
                        left = left.min(x);
                        top = top.min(y);
                        right = right.max(x + 1);
                        bottom = y + 1;
                    }
                }
            }
            if left == side_usize {
                off.readback.Unmap().unwrap();
                return None;
            }
            let width = right - left;
            let height = bottom - top;
            let mut pixels = Vec::with_capacity(width * height);
            for y in top..bottom {
                let row = std::slice::from_raw_parts(
                    mapped.bits.add(y * mapped.pitch as usize + left * 4),
                    width * 4,
                );
                pixels.extend(row.as_chunks::<4>().0.iter().map(|p| p[3]));
            }
            off.readback.Unmap().unwrap();
            Some((
                crate::GlyphBitmapBounds {
                    width,
                    height,
                    bearing_x: left as i32 - bx as i32,
                    bearing_y: by as i32 - bottom as i32,
                    advance_width: advance,
                },
                pixels,
            ))
        }
    };

    let mut checked = 0usize;
    for size in [14.0f32, 18.0, 24.0] {
        for ch in ['中', '国', '永', '赢'] {
            let crate::GlyphResolution::Available(key) = s.resolve(ch, size, 0) else {
                continue;
            };
            let Some((expected_bounds, expected_pixels)) = d2d_raster(key) else {
                continue;
            };
            let (actual_bounds, actual_pixels) = s.rasterize_cjk(key);
            assert_eq!(
                (
                    actual_bounds.width,
                    actual_bounds.height,
                    actual_bounds.bearing_x,
                    actual_bounds.bearing_y,
                ),
                (
                    expected_bounds.width,
                    expected_bounds.height,
                    expected_bounds.bearing_x,
                    expected_bounds.bearing_y,
                ),
                "bounds mismatch for '{ch}'@{size}"
            );
            assert_eq!(
                actual_pixels, expected_pixels,
                "pixel mismatch for '{ch}'@{size}"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "expected at least one installed CJK glyph");
}

#[test]
fn controlled_native_unavailability_is_cached_then_invalidated() {
    let s = state();
    s.sequence.borrow_mut().offscreen_failed = true;
    let r = request("♥");
    assert_eq!(
        s.present_sequence(&r).outcome,
        SequenceOutcome::Unsupported(UnsupportedReason::NativeCapability)
    );
    assert_eq!(s.sequence_cache_stats().offscreen_creations, 0);
    assert_eq!(s.sequence_cache_stats().shape_calls, 1);
    s.present_sequence(&r);
    assert_eq!(s.sequence_cache_stats().shape_calls, 1);
    s.invalidate_presentations();
    assert!(matches!(
        s.present_sequence(&r).outcome,
        SequenceOutcome::Complete {
            kind: CompleteKind::Monochrome,
            ..
        }
    ));
}

#[test]
fn native_monochrome_honors_foreground_and_alpha() {
    let s = state();
    let mut r = request("♥\u{fe0e}");
    r.foreground = [255, 0, 0, 128];
    let p = s.present_sequence(&r);
    let SequenceOutcome::Complete {
        kind: CompleteKind::Monochrome,
        tile,
        runs,
    } = &p.outcome
    else {
        panic!("{p:?}");
    };
    assert_eq!(runs.iter().map(|r| r.utf16_len).sum::<u32>(), 2);
    assert_ne!(tile.image_formats, 0);
    assert!(
        tile.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[1] == 0 && p[2] == 0 && p[0] == p[3] && p[3] <= 128)
    );
    assert!(
        tile.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0 && p[3] < 128)
    );
    let mut green = r.clone();
    green.foreground = [0, 255, 0, 128];
    let g = s.present_sequence(&green);
    let SequenceOutcome::Complete { tile: g, .. } = &g.outcome else {
        panic!();
    };
    assert_ne!(tile.rgba, g.rgba);
    assert_eq!(s.sequence_cache_stats().shape_calls, 1);
    let mut transparent = r.clone();
    transparent.foreground[3] = 0;
    let p = s.present_sequence(&transparent);
    assert!(
        matches!(&p.outcome, SequenceOutcome::Complete { tile, .. } if tile.rgba.iter().all(|&p| p==0))
    );
}

#[test]
fn native_modern_and_legacy_no_color_keep_outline_pixels_and_formats() {
    let s = state();
    let mut r = request("♥");
    r.intent = PresentationIntent::Emoji;
    r.foreground = [0, 255, 0, 128];
    // Shape the primary monochrome face before requesting color dispatch.
    let shaped = shape(&s.session, &request("♥"), &mut 1).unwrap();
    let mut o = Offscreen::new(&s.session.factory).unwrap();
    let modern = o.raster_pass(&shaped, &r, true).unwrap();
    assert_eq!(modern.0, CompleteKind::Monochrome);
    assert_ne!(modern.1.image_formats, 0);
    o.capabilities.colr_v1 = false;
    o.capabilities.bitmap_svg = false;
    o.context7 = None;
    o.context4 = None;
    assert_eq!(o.raster_pass(&shaped, &r, true).unwrap(), modern);
    assert_eq!(o.raster_pass(&shaped, &r, false).unwrap(), modern);
}

#[test]
fn palette_and_current_foreground_layers_use_distinct_native_brushes() {
    let s = state();
    let o = Offscreen::new(&s.session.factory).unwrap();
    unsafe {
        let foreground = o
            .context
            .CreateSolidColorBrush(&rgba_color([0, 255, 0, 128]), None)
            .unwrap();
        let fixed = DWRITE_COLOR_F {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 0.5,
        };
        let current = o.layer_brush(fixed, u16::MAX, &foreground).unwrap();
        assert_eq!(current, foreground);
        let c = current.GetColor();
        assert_eq!((c.r, c.g, c.b, c.a), (0.0, 1.0, 0.0, 128.0 / 255.0));
        let b = o.layer_brush(fixed, 0, &foreground).unwrap();
        let c = b.GetColor();
        assert_eq!((c.r, c.g, c.b, c.a), (1.0, 0.0, 0.0, 0.5));
    }
}

#[test]
fn unavailable_color_keeps_a_complete_monochrome_outline() {
    let s = state();
    let r = request("♥"); // primary outline
    let mut next_face = 1;
    let shaped = shape(&s.session, &r, &mut next_face).unwrap();
    let o = Offscreen::new(&s.session.factory).unwrap();
    let mut emoji = r.clone();
    emoji.intent = PresentationIntent::Emoji;
    // An unsupported palette on this controlled outline run must not change the
    // source or discard its complete monochrome presentation.
    emoji.palette = u32::MAX;
    let (kind, tile) = o.raster(&shaped, &emoji).unwrap();
    assert_eq!(kind, CompleteKind::Monochrome);
    assert!(!tile.rgba.is_empty());
}

#[test]
fn partial_or_decomposed_zwj_is_not_certified_complete() {
    let s = state();
    for source in ["👩\u{200d}", "👩\u{200d}\u{200d}💻", "👩\u{200d}A", "😀😀"] {
        let p = s.present_sequence(&request(source));
        assert!(
            matches!(p.outcome, SequenceOutcome::Unsupported(_)),
            "{source:?}: {p:?}"
        );
    }
}

#[test]
fn missing_native_glyph_is_explicit_without_source_replacement() {
    let s = state();
    let r = request("♥\u{10ffff}");
    assert_eq!(
        s.present_sequence(&r).outcome,
        SequenceOutcome::Unsupported(UnsupportedReason::MissingGlyph)
    );
    assert_eq!(r.source, "♥\u{10ffff}");
}

#[test]
fn controlled_older_api_cannot_certify_paint_tree_support() {
    let s = state();
    let r = request("♥️");
    let shaped = shape(&s.session, &r, &mut 1).unwrap();
    let mut o = Offscreen::new(&s.session.factory).unwrap();
    o.context7 = None;
    o.context4 = None;
    o.capabilities.colr_v1 = false;
    o.capabilities.bitmap_svg = false;
    match o.raster(&shaped, &r) {
        Ok((_, tile)) => assert_eq!(
            tile.image_formats & DWRITE_GLYPH_IMAGE_FORMATS_COLR_PAINT_TREE.0 as u32,
            0
        ),
        Err(e) => assert!(matches!(
            e,
            UnsupportedReason::ImageFormat | UnsupportedReason::NativeFailure
        )),
    }
}

#[test]
fn native_bounds_and_crop_reject_overflow_without_clipping() {
    let s = state();
    let r = request("♥\u{fe0e}");
    let mut shaped = shape(&s.session, &r, &mut 1).unwrap();
    // Simulate extreme native bearings/geometry without expanding the font-size
    // public limit. D2D sees these run offsets when computing command bounds.
    shaped.runs[0].info.em_size = 1024.0;
    let o = Offscreen::new(&s.session.factory).unwrap();
    assert_eq!(o.raster(&shaped, &r), Err(UnsupportedReason::RasterLimit));
    let pitch = SEQUENCE_TILE_SIDE * 4 + 16;
    let mut pixels = vec![0; (pitch * SEQUENCE_TILE_SIDE) as usize];
    pixels[(pitch * 2 + 4 * 3) as usize..][..4].copy_from_slice(&[0, 0, 128, 128]);
    let map = D2D1_MAPPED_RECT {
        pitch,
        bits: pixels.as_mut_ptr(),
    };
    let tile = unsafe { crop(map, 1, [-7, -11], false) }.unwrap();
    assert_eq!(
        tile.bounds,
        TileBounds {
            left: -4,
            top: -9,
            width: 1,
            height: 1
        }
    );
    assert_eq!(&*tile.rgba, &[128, 0, 0, 128]);
    pixels[3] = 255;
    assert_eq!(
        unsafe { crop(map, 1, [0, 0], false) },
        Err(UnsupportedReason::RasterLimit)
    );
}

#[test]
fn byte_budget_evicts_before_entry_limit_and_releases_on_invalidation() {
    let s = state();
    // Controlled maximum-size tiles fill the CPU byte budget with only eight
    // entries. Exercise the actual presentation insertion/eviction logic, not a
    // second test-only cache implementation or an entry-count-only assertion.
    {
        let mut cache = s.sequence.borrow_mut();
        for n in 0..8 {
            let r = request(&format!("synthetic {n}"));
            let result = Arc::new(SequencePresentation {
                generation: cache.generation,
                outcome: SequenceOutcome::Complete {
                    kind: CompleteKind::Color,
                    tile: PresentationTile {
                        bounds: TileBounds {
                            left: 0,
                            top: 0,
                            width: SEQUENCE_TILE_SIDE,
                            height: SEQUENCE_TILE_SIDE,
                        },
                        image_formats: 0x100,
                        rgba: Arc::from(vec![
                            0u8;
                            (SEQUENCE_TILE_SIDE * SEQUENCE_TILE_SIDE * 4) as usize
                        ]),
                    },
                    runs: Vec::new(),
                },
            });
            cache.stats.pixel_bytes += pixel_bytes(&result);
            cache.rasters.push_back((r, result));
        }
        assert_eq!(cache.stats.pixel_bytes, SEQUENCE_PIXEL_BUDGET);
    }
    assert!(matches!(
        s.present_sequence(&request("♥")).outcome,
        SequenceOutcome::Complete { .. }
    ));
    let stats = s.sequence_cache_stats();
    assert_eq!(stats.rasters, 8);
    assert!(stats.pixel_bytes < SEQUENCE_PIXEL_BUDGET);
    s.invalidate_presentations();
    let stats = s.sequence_cache_stats();
    assert_eq!((stats.shapes, stats.rasters, stats.pixel_bytes), (0, 0, 0));
}

#[test]
fn multiple_font_books_on_same_thread_share_one_offscreen_device() {
    std::thread::spawn(|| {
        let first = state();
        let second = state();
        let req = request("♥");
        assert!(matches!(
            first.present_sequence(&req).outcome,
            SequenceOutcome::Complete { .. }
        ));
        assert!(matches!(
            second.present_sequence(&req).outcome,
            SequenceOutcome::Complete { .. }
        ));
        assert_eq!(first.sequence_cache_stats().offscreen_creations, 1);
        assert_eq!(second.sequence_cache_stats().offscreen_creations, 0);
        let first_offscreen = first
            .sequence
            .borrow()
            .offscreen
            .as_ref()
            .map(Rc::clone)
            .expect("first presenter should hold shared offscreen");
        let second_offscreen = second
            .sequence
            .borrow()
            .offscreen
            .as_ref()
            .map(Rc::clone)
            .expect("second presenter should hold shared offscreen");
        assert!(Rc::ptr_eq(&first_offscreen, &second_offscreen));
        drop((first_offscreen, second_offscreen, first, second));
        assert!(
            SHARED_OFFSCREEN.with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade).is_none())
        );
    })
    .join()
    .expect("shared offscreen thread should not panic");
}

#[test]
fn trim_idle_offscreen_drops_device_but_keeps_caches_warm() {
    let s = state();
    let req = request("♥");
    assert!(matches!(
        s.present_sequence(&req).outcome,
        SequenceOutcome::Complete { .. }
    ));
    let before = s.sequence_cache_stats();
    assert!(s.sequence.borrow().offscreen.is_some());
    let now = std::time::Instant::now();
    // Not yet idle for 30s.
    assert!(!s.trim_idle_offscreen(now, std::time::Duration::from_secs(30)));
    assert!(s.sequence.borrow().offscreen.is_some());
    // Idle past threshold drops offscreen while keeping shapes/rasters cached.
    assert!(s.trim_idle_offscreen(
        now + std::time::Duration::from_secs(31),
        std::time::Duration::from_secs(30),
    ));
    assert!(s.sequence.borrow().offscreen.is_none());
    let after = s.sequence_cache_stats();
    assert_eq!(after.shapes, before.shapes);
    assert_eq!(after.rasters, before.rasters);
    assert_eq!(after.pixel_bytes, before.pixel_bytes);
    // Warm cache hit does not recreate the offscreen device.
    assert!(matches!(
        s.present_sequence(&req).outcome,
        SequenceOutcome::Complete { .. }
    ));
    assert!(s.sequence.borrow().offscreen.is_none());
}
