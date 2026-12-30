use super::*;
use harbor_config::BACKGROUND;
use harbor_text::{FaceId, FontSize, FontStyle, GlyphId, GlyphKey, RasterizeResult};

#[test]
fn ascii_and_space_paint_chars_preserve_base_and_suffix_rules() {
    let mut cell = Cell {
        ch: 'x',
        ..Cell::default()
    };
    {
        let mut chars = paint_chars(&cell);
        assert_eq!(chars.next(), Some('x'));
        assert_eq!(chars.next(), None);
    }

    cell.ch = ' ';
    assert!(paint_chars(&cell).next().is_none());
    cell.push_suffix('\u{301}');
    assert_eq!(paint_chars(&cell).collect::<Vec<_>>(), ['\u{301}']);
}

#[test]
fn paint_chars_streams_long_suffix_without_truncation() {
    let mut cell = Cell {
        ch: 'e',
        ..Cell::default()
    };
    cell.set_suffix("\u{301}".repeat(128));
    let mut chars = paint_chars(&cell);
    assert_eq!(chars.next(), Some('e'));
    assert_eq!(chars.filter(|&ch| ch == '\u{301}').count(), 128);
}

#[test]
fn procedural_box_collection_suppresses_only_the_base_and_retains_marks() {
    for scalar in 0x2500..=0x257f {
        let mut cell = Cell {
            ch: char::from_u32(scalar).unwrap(),
            ..Cell::default()
        };
        cell.push_suffix('\u{301}');
        assert_eq!(paint_chars(&cell).collect::<Vec<_>>(), ['\u{301}']);
        assert_eq!(cell.grid_width(), 1);
        assert_eq!(cell.raw_text(), format!("{}\u{301}", cell.ch));
    }
}

#[test]
fn mixed_suffixes_collect_only_paintable_zero_width_scalars() {
    let mut cell = Cell {
        ch: 'e',
        ..Cell::default()
    };
    cell.set_suffix(
        "\u{301}B\u{fe00}\u{fe0f}\u{200d}中\u{e0100}\u{e01ef}\u{327}\u{7}\u{200b}".into(),
    );
    assert_eq!(
        paint_chars(&cell).collect::<Vec<_>>(),
        ['e', '\u{301}', '\u{327}', '\u{200b}']
    );

    cell.ch = '\u{301}';
    cell.isolated_mark = true;
    assert_eq!(
        paint_chars(&cell).collect::<Vec<_>>(),
        ['\u{25cc}', '\u{301}', '\u{301}', '\u{327}', '\u{200b}']
    );
    cell.wide_continuation = true;
    assert!(paint_chars(&cell).next().is_none());
    cell.wide_continuation = false;
    cell.attrs.set(CellAttrs::CONCEAL);
    assert!(paint_chars(&cell).next().is_none());
}

#[test]
fn sequence_fallback_rasterizes_base_not_format_or_joined_scalars() {
    let mut heart = Cell::default();
    heart.set(
        '♥',
        Color::Default,
        Color::Default,
        CellAttrs::default(),
        false,
    );
    heart.push_suffix('\u{fe0f}');
    heart.width = 2;
    assert_eq!(paint_chars(&heart).collect::<Vec<_>>(), ['♥']);
    assert_eq!(heart.raw_text(), "♥️");
    let mut joined = Cell::default();
    joined.set(
        '👩',
        Color::Default,
        Color::Default,
        CellAttrs::default(),
        false,
    );
    joined.push_suffix_str("\u{200d}💻");
    assert_eq!(paint_chars(&joined).collect::<Vec<_>>(), ['👩']);
    assert_eq!(joined.raw_text(), "👩‍💻");
}

#[test]
fn combining_overlay_emits_mark_and_display_only_cue_quads() {
    let fonts = crate::render::load_system_fonts(&harbor_config::FontSettings {
        family: None,
        size: 16.0,
        ..harbor_config::FontSettings::default()
    })
    .unwrap();
    let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
    let mut atlas = GlyphAtlas::new();
    atlas.rebuild(&fonts, &['e', '\u{0301}', '\u{25cc}']);
    let mut base = Cell::default();
    base.set(
        'e',
        Color::Default,
        Color::Default,
        CellAttrs::default(),
        false,
    );
    base.push_suffix('\u{0301}');
    let mut isolated = Cell::default();
    isolated.set(
        '\u{0301}',
        Color::Default,
        Color::Default,
        CellAttrs::default(),
        false,
    );
    isolated.isolated_mark = true;
    assert_eq!(paint_chars(&base).collect::<Vec<_>>(), ['e', '\u{0301}']);
    assert_eq!(
        paint_chars(&isolated).collect::<Vec<_>>(),
        ['\u{25cc}', '\u{0301}']
    );
    let mut verts = Vec::new();
    let cell_view = OverlayCell {
        x: 0.0,
        baseline: metrics.ascent,
        color: [1.0; 4],
        surface: (100.0, 100.0),
        width: 1,
    };
    for ch in paint_chars(&isolated) {
        append_overlay_glyph(
            &atlas,
            &metrics,
            &mut verts,
            ch,
            &cell_view,
            ch != '\u{25cc}',
        );
    }
    assert_eq!(
        verts.len(),
        12,
        "cue and mark must each contribute a real atlas quad"
    );
    verts.clear();
    append_overlay_glyph(&atlas, &metrics, &mut verts, '\u{0301}', &cell_view, true);
    assert_eq!(
        verts.len(),
        6,
        "combined mark must be painted over its base"
    );
}

#[test]
fn inverse_default_glyph_uses_background_rgb() {
    let mut attrs = CellAttrs::default();
    attrs.set(CellAttrs::INVERSE);
    let color = glyph_color(Color::Default, Color::Default, attrs);
    assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
}

#[test]
fn inverse_default_glyph_ignores_bold_for_color() {
    let mut attrs = CellAttrs::default();
    attrs.set(CellAttrs::BOLD);
    attrs.set(CellAttrs::INVERSE);
    let color = glyph_color(Color::Default, Color::Default, attrs);
    assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
}

#[test]
fn dim_attr_attenuates_foreground_alpha_preserving_inverse() {
    let mut attrs = CellAttrs::default();
    attrs.set(CellAttrs::DIM);
    let color = glyph_color(Color::Default, Color::Default, attrs);
    assert!(
        (color[3] - 0.65).abs() < 1e-5,
        "DIM must attenuate alpha to 0.65, got {}",
        color[3]
    );
    attrs.set(CellAttrs::INVERSE);
    let inv = glyph_color(Color::Default, Color::Default, attrs);
    assert_eq!(inv[..3], [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]]);
    assert!((inv[3] - 0.65).abs() < 1e-5);
}

#[test]
fn italic_cells_collect_italic_style_and_keep_marks_regular() {
    let mut cell = Cell {
        ch: 'L',
        ..Cell::default()
    };
    cell.attrs.set(CellAttrs::ITALIC);
    let collected: Vec<(char, FontStyle)> = paint_styled_chars(&cell).collect();
    assert_eq!(collected, vec![('L', FontStyle::ITALIC)]);

    let mut marked = Cell {
        ch: 'e',
        isolated_mark: true,
        ..Cell::default()
    };
    marked.attrs.set(CellAttrs::ITALIC);
    let marked_collected: Vec<(char, FontStyle)> = paint_styled_chars(&marked).collect();
    assert_eq!(
        marked_collected,
        vec![('\u{25cc}', FontStyle::REGULAR), ('e', FontStyle::REGULAR),]
    );
}

#[test]
fn inverse_named_fg_default_bg_glyph_uses_background_rgb() {
    let mut attrs = CellAttrs::default();
    attrs.set(CellAttrs::INVERSE);
    let color = glyph_color(Color::Named(1), Color::Default, attrs);
    assert_eq!(color, [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0]);
}

#[test]
fn inverse_named_bg_default_fg_glyph_uses_bg_color() {
    let mut attrs = CellAttrs::default();
    attrs.set(CellAttrs::INVERSE);
    let color = glyph_color(Color::Default, Color::Named(1), attrs);
    assert_eq!(color, Color::Named(1).to_rgba());
}

#[test]
fn injected_default_colors_control_normal_and_inverse_glyphs() {
    let palette = Palette {
        foreground: harbor_config::Rgba::from_rgba8(10, 20, 30, 128),
        background: harbor_config::Rgba::from_rgba8(40, 50, 60, 64),
        ..Palette::default()
    };
    assert_eq!(
        glyph_color_with_palette(
            &palette,
            Color::Default,
            Color::Default,
            CellAttrs::default(),
        ),
        palette.foreground.components()
    );

    let mut inverse = CellAttrs::default();
    inverse.set(CellAttrs::INVERSE);
    assert_eq!(
        glyph_color_with_palette(&palette, Color::Default, Color::Default, inverse,),
        [40.0 / 255.0, 50.0 / 255.0, 60.0 / 255.0, 1.0]
    );
}

#[test]
fn named_color_conversion() {
    let attrs = CellAttrs::default();
    let color = glyph_color(Color::Named(1), Color::Default, attrs);
    assert_eq!(color, Color::Named(1).to_rgba());
}

#[test]
fn should_skip_upload_when_no_new_keys() {
    // Arrange
    let result = RasterizeResult {
        new_keys: Vec::new(),
        evicted: true,
        grew_from: None,
        uploads: Vec::new(),
    };

    // Act
    let action = atlas_gpu_sync(&result);

    // Assert
    assert_eq!(action, AtlasGpuSync::None);
}

#[test]
fn should_choose_incremental_when_new_keys_without_eviction() {
    // Arrange
    let result = RasterizeResult {
        new_keys: vec![GlyphKey::new(
            FaceId::PRIMARY,
            GlyphId::new(1),
            FontSize::new(1.0).expect("valid test font size"),
            FontStyle::REGULAR,
        )],
        evicted: false,
        grew_from: None,
        uploads: Vec::new(),
    };

    // Act
    let action = atlas_gpu_sync(&result);

    // Assert
    assert_eq!(action, AtlasGpuSync::Incremental);
}

#[test]
fn should_choose_full_rebuild_when_evicted() {
    // Arrange
    let result = RasterizeResult {
        new_keys: vec![GlyphKey::new(
            FaceId::new(1),
            GlyphId::new(2),
            FontSize::new(1.0).expect("valid test font size"),
            FontStyle::REGULAR,
        )],
        evicted: true,
        grew_from: None,
        uploads: Vec::new(),
    };

    // Act
    let action = atlas_gpu_sync(&result);

    // Assert
    assert_eq!(action, AtlasGpuSync::FullWithVertexRebuild);
}

#[test]
fn effective_glyph_color_preserves_syntax_and_protects_low_contrast_selection() {
    let palette = Palette::default();
    // Unselected cells always return the ordinary glyph color.
    assert_eq!(
        effective_glyph_color(
            &palette,
            Color::Named(1),
            Color::Default,
            CellAttrs::default(),
            false,
        ),
        palette.resolve(Color::Named(1))
    );
    // Default Mocha #89B4FA38 over #1E1E2E preserves normal foreground and syntax colors.
    for fg in [
        Color::Default,
        Color::Named(1),
        Color::Named(2),
        Color::Named(3),
        Color::Named(4),
        Color::Named(5),
        Color::Named(6),
    ] {
        assert_eq!(
            effective_glyph_color(&palette, fg, Color::Default, CellAttrs::default(), true),
            palette.resolve(fg),
            "syntax color {fg:?} should stay preserved under default Mocha selection"
        );
    }
    // Low-contrast dark comment gray on Mocha blue selection flips to bright foreground.
    assert_eq!(
        effective_glyph_color(
            &palette,
            Color::Bright(0),
            Color::Default,
            CellAttrs::default(),
            true,
        ),
        [
            palette.foreground.components()[0],
            palette.foreground.components()[1],
            palette.foreground.components()[2],
            1.0,
        ]
    );
    // Default foreground on bright white SGR background flips to dark terminal background.
    assert_eq!(
        effective_glyph_color(
            &palette,
            Color::Default,
            Color::Rgb(255, 255, 255),
            CellAttrs::default(),
            true,
        ),
        [
            palette.background.components()[0],
            palette.background.components()[1],
            palette.background.components()[2],
            1.0,
        ]
    );
    // Explicit selection_foreground overrides both normal and inverse cells.
    let sel_fg = harbor_config::Rgba::from_rgb8(0x11, 0x22, 0x33);
    let custom = Palette {
        selection_foreground: Some(sel_fg),
        ..palette
    };
    let mut inverse = CellAttrs::default();
    inverse.set(CellAttrs::INVERSE);
    assert_eq!(
        effective_glyph_color(&custom, Color::Named(1), Color::Default, inverse, true),
        sel_fg.components()
    );
}

#[test]
fn ordinary_wide_glyph_preserves_native_aspect_ratio_without_horizontal_squeezing() {
    let glyph = harbor_text::AtlasGlyph {
        key: GlyphKey::new(
            FaceId::PRIMARY,
            GlyphId::new(1),
            FontSize::new(22.0).expect("valid test font size"),
            FontStyle::REGULAR,
        ),
        uv: harbor_text::AtlasUv {
            left: 0.1,
            top: 0.2,
            right: 0.3,
            bottom: 0.4,
        },
        width: 15,
        height: 15,
        bearing_x: -1,
        bearing_y: -1,
        advance_width: 13.0,
        atlas_x: 0,
        atlas_y: 0,
        has_ink: true,
    };
    let cell_x = 26.0;
    let baseline = 24.0;
    let cell_width = 13.0;
    let surface = (200.0, 100.0);

    let _ = cell_width;
    let inst = ordinary_glyph_instance(&glyph, cell_x, baseline, [1.0; 4]);
    let verts = instance_to_quad(&inst, (0.0, 0.0), surface);

    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for v in verts {
        let x = (v.position[0] + 1.0) * surface.0 * 0.5;
        let y = (1.0 - v.position[1]) * surface.1 * 0.5;
        left = left.min(x);
        top = top.min(y);
        right = right.max(x);
        bottom = bottom.max(y);
    }

    assert!((left - (cell_x + glyph.bearing_x as f32)).abs() < 0.001);
    assert!(((right - left) - glyph.width as f32).abs() < 0.001);
    assert!(((bottom - top) - glyph.height as f32).abs() < 0.001);
    let expected_uv =
        gpu::pack_unorm16x4([glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom])
            .map(|v| f32::from(v) / 65535.0);
    assert_eq!(verts[0].tex_coords, [expected_uv[0], expected_uv[1]]);
    assert_eq!(verts[2].tex_coords, [expected_uv[2], expected_uv[3]]);
}

#[test]
fn active_row_bands_trim_edges_and_large_gaps_while_merging_small_gaps() {
    assert!(compute_active_row_bands(&[]).is_empty());
    assert!(compute_active_row_bands(&[0, 0, 0, 0]).is_empty());
    // Leading/trailing blanks trimmed; 3-row gap merges; 4-row gap splits.
    let counts = [0, 0, 5, 0, 0, 0, 3, 0, 0, 0, 0, 2, 0];
    assert_eq!(compute_active_row_bands(&counts), vec![(2, 7), (11, 12)]);
}

#[test]
fn gpu_instance_and_vertex_struct_sizes_are_compacted() {
    assert_eq!(std::mem::size_of::<gpu::ColoredInstance>(), 20);
    assert_eq!(std::mem::size_of::<gpu::TexturedInstance>(), 28);
    assert_eq!(std::mem::size_of::<gpu::PackedColoredVertex>(), 12);
    assert_eq!(std::mem::size_of::<gpu::ViewportUniform>(), 80);
}
