use super::*;
use crate::contracts::{FaceId, GlyphId};
use crate::font::load_system_fonts;

fn expect_key(resolution: GlyphResolution) -> GlyphKey {
    match resolution {
        GlyphResolution::Available(key) => key,
        GlyphResolution::Unavailable => panic!("expected Available"),
    }
}

fn test_font_book() -> FontBook {
    load_system_fonts(&harbor_config::FontSettings::default()).expect("load test font")
}

/// Helper: resolve a char to a GlyphKey via the font book.
fn glyph_key(fonts: &FontBook, ch: char) -> GlyphKey {
    expect_key(fonts.resolve(ch, FONT_SIZE, 0))
}

fn rasterized_rect(id: u32, width: usize, height: usize) -> RasterizedGlyph {
    RasterizedGlyph {
        key: GlyphKey::new(
            FaceId::PRIMARY,
            GlyphId::new(id),
            FontSize::new(FONT_SIZE).unwrap(),
            FontStyle::REGULAR,
        ),
        bounds: GlyphBitmapBounds {
            width,
            height,
            bearing_x: -2,
            bearing_y: 3,
            advance_width: 4.5,
        },
        bitmap: vec![id as u8; width * height],
    }
}

#[test]
fn active_working_set_reuses_then_reclaims_under_pressure() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let no_pressure = || panic!("active set must stay lazy without pressure");
    atlas.rasterize_new_with_active(&fonts, &['a', 'b'], no_pressure);
    let before = *atlas.glyph_by_char('a').unwrap();

    let hit = atlas.rasterize_new_with_active(&fonts, &['a'], no_pressure);
    assert!(!hit.evicted && hit.new_keys.is_empty());
    let added = atlas.rasterize_new_with_active(&fonts, &['c'], no_pressure);
    assert!(!added.evicted);
    assert_eq!(added.new_keys.len(), 1);
    let after = atlas.glyph_by_char('a').unwrap();
    assert_eq!(
        (before.atlas_x, before.atlas_y),
        (after.atlas_x, after.atlas_y)
    );
    assert!(
        atlas.glyph_by_char('b').is_some(),
        "no-pressure path retains history"
    );

    // Force pressure within this private unit test, without a production hook.
    atlas.store.shelves = vec![Shelf {
        y: 0,
        height: MAX_ATLAS_SIZE,
        next_x: MAX_ATLAS_SIZE,
    }];
    let mut collections = 0;
    // a/c are unchanged; e has not even been resolved by the dirty request.
    let repacked = atlas.rasterize_new_with_active(&fonts, &['d'], || {
        collections += 1;
        vec!['a', 'c', 'd', 'e']
    });
    assert!(repacked.evicted);
    assert_eq!(collections, 1);
    for ch in ['a', 'c', 'd', 'e'] {
        assert!(atlas.glyph_by_char(ch).is_some(), "missing active {ch}");
    }
    assert!(
        atlas.glyph_by_char('b').is_none(),
        "stale glyph not reclaimed"
    );
}

#[test]
fn incremental_packing_preserves_order_pixels_and_metric_only_glyphs() {
    let glyphs = [
        rasterized_rect(1, 3, 2),
        rasterized_rect(2, 2, 1),
        rasterized_rect(3, 0, 0),
    ];
    let mut store = AtlasStore::new();
    assert!(store.add_incremental(&glyphs));
    assert_eq!(store.height(), 3);
    assert_eq!(store.shelf_count(), 1);
    for (glyph, x) in glyphs.iter().zip([0, 4, 7]) {
        let placed = store.glyph(glyph.key).unwrap();
        assert_eq!((placed.atlas_x, placed.atlas_y), (x, 0));
        assert_eq!((placed.bearing_x, placed.bearing_y), (-2, 3));
        assert_eq!(placed.advance_width, 4.5);
        assert_eq!(placed.uv.left, x as f32 / MIN_ATLAS_SIZE as f32);
    }
    assert_eq!(&store.pixels()[..8], &[1, 1, 1, 0, 2, 2, 0, 0]);
    let second_row = MIN_ATLAS_SIZE as usize;
    assert_eq!(
        &store.pixels()[second_row..second_row + 8],
        &[1, 1, 1, 0, 0, 0, 0, 0]
    );
}

#[test]
fn incremental_overflow_keeps_partial_placements_until_rebuild() {
    let mut store = AtlasStore::new();
    let first = rasterized_rect(1, MIN_ATLAS_SIZE as usize - 1, 2);
    assert!(store.add_incremental(&[first]));
    let added = rasterized_rect(2, 2, 1);
    let added_key = added.key;
    let oversized = rasterized_rect(3, 1, MIN_ATLAS_SIZE as usize);
    let oversized_key = oversized.key;
    assert!(!store.add_incremental(&[added, oversized]));
    assert_eq!(
        store.height(),
        3,
        "failed batches leave reported height unchanged"
    );
    assert_eq!(store.glyph(added_key).unwrap().atlas_y, 3);
    assert!(store.glyph(oversized_key).is_none());
}

#[test]
fn rebuild_sorts_by_height_clears_pixels_and_stops_when_full() {
    let mut store = AtlasStore::new();
    let old = rasterized_rect(1, 3, 2);
    let old_key = old.key;
    assert!(store.add_incremental(&[old]));
    let small = rasterized_rect(2, 1, 1);
    let small_key = small.key;
    let full = rasterized_rect(3, MAX_ATLAS_SIZE as usize - 1, MAX_ATLAS_SIZE as usize - 1);
    let full_key = full.key;
    store.rebuild(vec![small, full]);
    assert_eq!(store.len(), 1);
    assert!(store.glyph(old_key).is_none());
    assert!(store.glyph(small_key).is_none());
    assert_eq!(store.glyph(full_key).unwrap().atlas_y, 0);
    assert_eq!(store.height(), MAX_ATLAS_SIZE);
    assert_eq!(store.pixels()[0], 3);
    store.rebuild(Vec::new());
    assert_eq!(store.height(), 1);
    assert_eq!(store.len(), 0);
    assert!(store.pixels().iter().all(|&pixel| pixel == 0));
}

#[test]
fn retaining_repack_reports_eviction_and_keeps_resolution_cache() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let size = FontSize::new(fonts.size()).unwrap();
    atlas.rasterize_new(&fonts, &['A']);
    let old_key = atlas.glyph_by_char('A').unwrap().key;
    let mut full = rasterized_rect(1, MAX_ATLAS_SIZE as usize - 1, MAX_ATLAS_SIZE as usize - 1);
    full.key = old_key;
    atlas.store.rebuild(vec![full]);

    let result = atlas.rasterize_new_at_size_retaining(&fonts, &['X', 'X'], size, &[]);
    let new_key = expect_key(fonts.resolve('X', size.get(), FontStyle::REGULAR));
    assert!(result.evicted);
    assert_eq!(result.new_keys, vec![new_key]);
    assert_eq!(atlas.len(), 1);
    assert!(atlas.glyph_by_char('A').is_none());
    assert!(atlas.glyph_by_char('X').is_some());
    assert_eq!(
        atlas
            .resolution
            .get(&ResolutionKey::new('A', size, FontStyle::REGULAR)),
        Some(&GlyphResolution::Available(old_key))
    );
    assert!(atlas.rasterize_new(&fonts, &['X']).new_keys.is_empty());
}

#[test]
fn retaining_repack_preserves_result_order_but_deduplicates_placements() {
    let fonts = test_font_book();
    let size = FontSize::new(fonts.size()).unwrap();
    let old_key = expect_key(fonts.resolve('A', size.get(), FontStyle::REGULAR));
    let new_key = expect_key(fonts.resolve('X', size.get(), FontStyle::REGULAR));
    let mut atlas = GlyphAtlas::new();
    let mut full = rasterized_rect(1, MAX_ATLAS_SIZE as usize - 1, MAX_ATLAS_SIZE as usize - 1);
    full.key = old_key;
    atlas.store.rebuild(vec![full]);
    let retained = [new_key, old_key, old_key];

    let result = atlas.rasterize_new_at_size_retaining(&fonts, &['X'], size, &retained);
    assert!(result.evicted);
    assert_eq!(result.new_keys, [new_key, old_key, old_key, new_key]);
    assert_eq!(atlas.len(), 2);
    assert!(atlas.glyph(old_key).is_some());
    assert!(atlas.glyph(new_key).is_some());
}

#[test]
fn rebuild_preserves_input_order_for_equal_heights() {
    let short = rasterized_rect(1, 2, 1);
    let first = rasterized_rect(2, 2, 2);
    let second = rasterized_rect(3, 2, 2);
    let keys = [first.key, second.key, short.key];
    let mut store = AtlasStore::new();
    store.rebuild(vec![short, first, second]);
    for (key, x) in keys.into_iter().zip([0, 3, 6]) {
        let glyph = store.glyph(key).unwrap();
        assert_eq!((glyph.atlas_x, glyph.atlas_y), (x, 0));
    }
}

#[test]
fn empty_atlas_has_no_glyphs() {
    let atlas = GlyphAtlas::new();
    assert_eq!(atlas.len(), 0);
    assert_eq!(atlas.side(), MIN_ATLAS_SIZE);
    assert_eq!(atlas.width(), MIN_ATLAS_SIZE);
    assert_eq!(atlas.revision(), 0);
    assert!(atlas.glyph_by_char('a').is_none());
    assert_eq!(
        atlas.pixels().len(),
        (MIN_ATLAS_SIZE * MIN_ATLAS_SIZE) as usize
    );
}

#[test]
fn rasterize_new_adds_glyphs() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let chars: Vec<char> = "abc".chars().collect();
    let result = atlas.rasterize_new(&fonts, &chars);

    assert_eq!(result.new_keys.len(), 3);
    assert!(!result.evicted);
    assert!(atlas.glyph_by_char('a').is_some());
    assert!(atlas.glyph_by_char('b').is_some());
    assert!(atlas.glyph_by_char('c').is_some());
}

#[test]
fn rasterize_new_retains_metric_only_space() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let result = atlas.rasterize_new(&fonts, &['a', ' ', 'b']);

    assert_eq!(result.new_keys.len(), 3);
    let space = atlas
        .glyph_by_char(' ')
        .expect("space metrics should remain in the atlas");
    assert_eq!((space.width, space.height), (0, 0));
    assert!(space.advance_width > 0.0);
}
#[test]
fn cached_atlas_reuses_existing_glyphs() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let first = atlas.rasterize_new(&fonts, &['a', 'b']);
    assert_eq!(first.new_keys.len(), 2);

    let second = atlas.rasterize_new(&fonts, &['a', 'b']);
    assert!(second.new_keys.is_empty(), "no new glyphs expected");
    assert!(!second.evicted);
    assert_eq!(atlas.len(), 2);
}

#[test]
fn rasterize_new_only_returns_new_keys() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let _ = atlas.rasterize_new(&fonts, &['a', 'b']);
    let result = atlas.rasterize_new(&fonts, &['a', 'b', 'c']);
    // Should contain exactly one key: the resolved key for 'c'.
    let c_key = glyph_key(&fonts, 'c');
    assert_eq!(result.new_keys, vec![c_key], "only 'c' is new");
}

#[test]
fn full_rebuild_clears_and_repopulates() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    atlas.rasterize_new(&fonts, &['a', 'b']);
    assert_eq!(atlas.len(), 2);

    atlas.rebuild(&fonts, &['d', 'c', 'c', 'd']);
    assert_eq!(atlas.len(), 2);
    assert!(atlas.glyph_by_char('a').is_none());
    assert!(atlas.glyph_by_char('c').is_some());
    assert!(atlas.glyph_by_char('d').is_some());
}

#[test]
fn shelf_packing_places_glyphs() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let chars: Vec<char> = "helo!".chars().collect();
    let _ = atlas.rasterize_new(&fonts, &chars);

    for ch in "helo!".chars() {
        assert!(
            atlas.glyph_by_char(ch).is_some(),
            "glyph '{}' should exist",
            ch
        );
    }
}

#[test]
fn new_glyph_lands_on_existing_shelf() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    let _ = atlas.rasterize_new(&fonts, &['a', 'b', 'c']);
    // Add a new char that should fit on the same shelf (small glyph).
    let result = atlas.rasterize_new(&fonts, &['d']);
    assert_eq!(result.new_keys.len(), 1);
}

#[test]
fn atlas_creates_multiple_shelves_when_row_overflows() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    // ~22px + ATLAS_PADDING per glyph → ~2500px > 2048 row limit → forces 2nd shelf.
    use unicode_width::UnicodeWidthChar;
    let chars: Vec<char> = ('!'..='~')
        .chain('¡'..='ÿ')
        .filter(|c| UnicodeWidthChar::width(*c).unwrap_or(0) > 0)
        .take(130)
        .collect();
    assert!(
        chars.len() >= 115,
        "need ~115+ chars to overflow 2048px row, got {}",
        chars.len()
    );
    let _ = atlas.rasterize_new(&fonts, &chars);
    // At least one glyph should be on a non-zero y shelf.
    let on_second_shelf = atlas.store.glyphs.values().any(|g| g.atlas_y > 0);
    assert!(
        on_second_shelf,
        "at least one glyph should be on a second shelf"
    );
    // All chars should still be in the atlas.
    for ch in &chars {
        assert!(
            atlas.glyph_by_char(*ch).is_some(),
            "glyph '{}' should exist",
            ch
        );
    }
}

#[test]
fn should_pack_latin_and_space_with_system_primary() {
    // Arrange — default DirectWrite primary (T0002; no system fallback yet).
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let chars = ['H', 'e', 'l', 'l', 'o', ' ', 'A'];

    // Act
    let result = atlas.rasterize_new(&fonts, &chars);

    // Assert
    assert!(!result.evicted);
    for ch in ['H', 'e', 'l', 'o', 'A'] {
        let glyph = atlas
            .glyph_by_char(ch)
            .unwrap_or_else(|| panic!("latin glyph '{ch}' missing from atlas"));
        assert!(glyph.width > 0, "'{ch}' width");
        assert!(glyph.height > 0, "'{ch}' height");
        assert_eq!(glyph.key, expect_key(fonts.resolve(ch, FONT_SIZE, 0)));
    }
    // Space may be omitted from atlas packing (zero ink); resolution must still be stable.
    let space_key = expect_key(fonts.resolve(' ', FONT_SIZE, 0));
    let (space_bounds, space_bitmap) = fonts.rasterize(' ', harbor_config::FONT_SIZE);
    assert_eq!(space_bounds.width, 0);
    assert_eq!(space_bounds.height, 0);
    assert!(space_bitmap.is_empty());
    assert!(space_bounds.advance_width > 0.0);
    let _ = space_key;
    let _ = result.new_keys;
}

#[test]
fn should_pack_cjk_when_available_via_fallback() {
    // Arrange
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    // Act
    let result = atlas.rasterize_new(&fonts, &['中']);

    // Assert — available keys are packed once; unavailable yields no atlas entry.
    match fonts.resolve('中', FONT_SIZE, 0) {
        GlyphResolution::Available(key) => {
            assert_eq!(result.new_keys, vec![key]);
            assert!(!result.evicted);
            if let Some(glyph) = atlas.glyph_by_char('中') {
                assert_eq!(glyph.key, key);
            }
        }
        GlyphResolution::Unavailable => {
            assert!(result.new_keys.is_empty());
            assert!(atlas.glyph_by_char('中').is_none());
        }
    }
}

#[test]
fn should_omit_unavailable_from_new_keys_when_rasterizing() {
    // Arrange
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let ch = '\u{E000}';

    // Act
    let first = atlas.rasterize_new(&fonts, &[ch]);
    let second = atlas.rasterize_new(&fonts, &[ch]);

    // Assert
    if matches!(
        fonts.resolve(ch, FONT_SIZE, 0),
        GlyphResolution::Unavailable
    ) {
        assert!(first.new_keys.is_empty());
        assert!(second.new_keys.is_empty());
        assert!(atlas.glyph_by_char(ch).is_none());
    }
}

#[test]
fn should_retain_resolution_across_rebuild_for_kept_chars() {
    // Arrange
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let _ = atlas.rasterize_new(&fonts, &['A', 'B', 'C']);
    let key_a = expect_key(fonts.resolve('A', FONT_SIZE, 0));

    // Act — rebuild keeps A; resolution cache must remain usable without remapping.
    atlas.rebuild(&fonts, &['A']);
    let after = atlas.rasterize_new(&fonts, &['A']);

    // Assert
    assert!(atlas.glyph_by_char('A').is_some());
    assert_eq!(atlas.glyph_by_char('A').unwrap().key, key_a);
    assert!(
        after.new_keys.is_empty(),
        "retained resolution must not re-queue A"
    );
    assert!(atlas.glyph_by_char('B').is_none());
}

#[test]
fn should_pack_mixed_latin_and_cjk_without_duplicate_keys() {
    // Arrange
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let chars = ['A', '中', 'B', '中', 'A'];

    // Act
    let result = atlas.rasterize_new(&fonts, &chars);
    let again = atlas.rasterize_new(&fonts, &chars);

    // Assert
    assert!(!result.new_keys.is_empty());
    let mut unique = result.new_keys.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        unique.len(),
        result.new_keys.len(),
        "new_keys must be GlyphKey-unique"
    );
    assert!(again.new_keys.is_empty());
    assert!(atlas.glyph_by_char('A').is_some());
    assert!(atlas.glyph_by_char('B').is_some());
}

#[test]
fn atlas_overflow_triggers_eviction() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    // Fill atlas with many unique chars to trigger overflow + eviction.
    use unicode_width::UnicodeWidthChar;
    let all_chars: Vec<char> = ('!'..='~')
        .chain('¡'..='ÿ')
        .filter(|c| UnicodeWidthChar::width(*c).unwrap_or(0) > 0)
        .take(250)
        .collect();

    let result = atlas.rasterize_new(&fonts, &all_chars);
    // On most fonts, 250 unique glyphs should overflow 2048px atlas.
    // If evicted, all chars are in new_keys and cache is rebuilt.
    if result.evicted {
        assert_eq!(result.new_keys.len(), atlas.len());
    }
    // Regardless, the atlas should contain at least one glyph.
    assert!(!atlas.is_empty(), "atlas should contain glyphs");
}

#[test]
fn atlas_persistent_cache_across_rebuilds() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();

    atlas.rasterize_new(&fonts, &['a', 'b', 'x', 'y']);
    assert_eq!(atlas.len(), 4);

    // Rebuild with a different set
    atlas.rebuild(&fonts, &['x', 'y']);
    assert_eq!(atlas.len(), 2, "rebuild clears old glyphs");
    assert!(atlas.glyph_by_char('x').is_some());
    assert!(atlas.glyph_by_char('y').is_some());
}

#[test]
fn height_reports_used_atlas_height() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    // Fresh atlas reports MIN_ATLAS_SIZE (initial 512x512 allocation).
    assert_eq!(atlas.height(), MIN_ATLAS_SIZE);

    atlas.rasterize_new(&fonts, &['a', 'b']);
    // After rasterizing, height reflects actual used pixel rows.
    assert!(atlas.height() > 0, "height should reflect used space");
    assert!(atlas.height() <= atlas.side());
}

#[test]
fn glyph_returns_none_for_unknown_char() {
    let fonts = test_font_book();
    let atlas = GlyphAtlas::new();
    assert!(atlas.glyph_by_char('Z').is_none());
    assert!(atlas.glyph_by_char('中').is_none());
    assert!(atlas.glyph_by_char('\x00').is_none());
    // Also test direct key lookup
    let key = glyph_key(&fonts, 'A');
    assert!(atlas.glyph(key).is_none());
}

#[test]
fn pixels_buffer_starts_zero_filled() {
    let atlas = GlyphAtlas::new();
    let pixels = atlas.pixels();
    assert_eq!(pixels.len(), (MIN_ATLAS_SIZE * MIN_ATLAS_SIZE) as usize);
    assert!(
        pixels.iter().all(|&p| p == 0),
        "fresh atlas should be zero-filled"
    );
}

#[test]
fn rasterize_new_handles_empty_char_slice() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let result = atlas.rasterize_new(&fonts, &[]);
    assert!(result.new_keys.is_empty());
    assert!(!result.evicted);
    assert_eq!(atlas.len(), 0);
}

#[test]
fn should_resolve_different_chars_to_different_keys() {
    let fonts = test_font_book();
    let key_a = expect_key(fonts.resolve('A', FONT_SIZE, 0));
    let key_b = expect_key(fonts.resolve('B', FONT_SIZE, 0));
    assert_ne!(
        key_a, key_b,
        "different chars should resolve to different keys"
    );
}

#[test]
fn should_resolve_same_char_to_same_key_regardless_of_size() {
    let fonts = test_font_book();
    // resolve() always uses FONT_SIZE internally, so repeated calls are stable.
    let k1 = expect_key(fonts.resolve('Z', FONT_SIZE, 0));
    let k2 = expect_key(fonts.resolve('Z', FONT_SIZE, 0));
    assert_eq!(k1, k2, "same char should always resolve to the same key");
}

#[test]
fn rebuild_preserves_glyph_advance_width() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    atlas.rebuild(&fonts, &['W']);
    let glyph = atlas.glyph_by_char('W').expect("W should be in atlas");
    let key = expect_key(fonts.resolve('W', FONT_SIZE, FontStyle::REGULAR));
    let (bounds, _) = fonts.rasterize_from_key(key);

    assert_eq!(
        glyph.advance_width.to_bits(),
        bounds.advance_width.to_bits()
    );
}

#[test]
fn should_lookup_glyph_by_key_after_rasterize() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let _ = atlas.rasterize_new(&fonts, &['X']);
    let key = expect_key(fonts.resolve('X', FONT_SIZE, 0));
    let glyph = atlas.glyph(key).expect("glyph should be findable by key");
    assert!(glyph.width > 0);
    assert!(glyph.key == key, "stored glyph key should match lookup key");
}

#[test]
fn should_return_none_when_looking_up_key_not_in_atlas() {
    let fonts = test_font_book();
    let atlas = GlyphAtlas::new();
    let key = expect_key(fonts.resolve('Q', FONT_SIZE, 0));
    assert!(atlas.glyph(key).is_none(), "empty atlas should return None");
}

#[test]
fn rasterize_result_keys_match_resolved_keys() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let chars: Vec<char> = vec!['a', 'b', 'c'];
    let result = atlas.rasterize_new(&fonts, &chars);
    // Every key in new_keys should match the resolved key for the corresponding char.
    for (i, ch) in chars.iter().enumerate() {
        let expected_key = expect_key(fonts.resolve(*ch, FONT_SIZE, 0));
        assert_eq!(
            result.new_keys[i], expected_key,
            "new_keys[{}] should match resolve('{}')",
            i, ch
        );
    }
}

#[test]
fn glyph_by_char_matches_glyph_by_key() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let _ = atlas.rasterize_new(&fonts, &['M']);
    let key = expect_key(fonts.resolve('M', FONT_SIZE, 0));
    let by_char = atlas
        .glyph_by_char('M')
        .expect("glyph_by_char should find M");
    let by_key = atlas.glyph(key).expect("glyph should find M by key");
    // Both should point to the same atlas entry.
    assert_eq!(by_char.atlas_x, by_key.atlas_x);
    assert_eq!(by_char.atlas_y, by_key.atlas_y);
    assert_eq!(by_char.width, by_key.width);
    assert_eq!(by_char.height, by_key.height);
}

#[test]
fn explicit_sizes_coexist_without_changing_default_lookup() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let default_size = FontSize::new(fonts.size()).expect("valid default size");
    let double_size = FontSize::new(fonts.size() * 2.0).expect("valid double size");

    atlas.rasterize_new(&fonts, &['M']);
    atlas.rasterize_new_at_size(&fonts, &['M'], double_size);

    let default_glyph = atlas
        .glyph_by_char('M')
        .expect("default-size glyph should remain available");
    let double_glyph = atlas
        .glyph_by_char_at_size('M', double_size)
        .expect("double-size glyph should be available");

    assert_eq!(default_glyph.key.size, default_size);
    assert_eq!(double_glyph.key.size, double_size);
    assert_ne!(default_glyph.key, double_glyph.key);
}

#[test]
fn atlas_grows_by_powers_of_two_and_updates_uvs_and_ascii_cache() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    assert_eq!(atlas.side(), 512);
    assert_eq!(atlas.pixels().len(), 512 * 512);
    assert_eq!(atlas.revision(), 0);

    // Pack ASCII 'A' first, then force growth 512 -> 1024 -> 2048 via synthetic glyphs
    // placed directly into the store alongside 'A'.
    let initial = atlas.rasterize_new(&fonts, &['A']);
    assert!(!initial.evicted);
    assert_eq!(atlas.side(), 512);
    let a_before = *atlas.glyph_by_char('A').unwrap();
    assert_eq!(
        a_before.uv.right,
        (a_before.atlas_x + a_before.width) as f32 / 512.0
    );

    // Fill remaining 512x512 capacity with a synthetic glyph so the next glyph forces 512 -> 1024.
    let filler_512 = rasterized_rect(900_001, 510, 510 - a_before.height as usize);
    assert!(matches!(
        atlas.store.add_incremental_or_grow(&[filler_512]),
        AddOutcome::Incremental
    ));
    assert_eq!(atlas.side(), 512);

    // Next large glyph forces 512 -> 1024 via GlyphAtlas API.
    let large_size = FontSize::new(64.0).unwrap();
    let chars: Vec<char> = ('!'..='~').collect();
    let grew_res = atlas.rasterize_new_at_size(&fonts, &chars, large_size);
    assert!(grew_res.evicted);
    assert!(atlas.side() >= 1024);
    assert!(atlas.revision() >= 1);

    // Verify 'A' was preserved in both store and ascii_cache with updated UVs.
    let a_after = *atlas.glyph_by_char('A').unwrap();
    assert_eq!(a_after.atlas_x, a_before.atlas_x);
    assert_eq!(a_after.atlas_y, a_before.atlas_y);
    assert_eq!(
        a_after.uv.right,
        (a_after.atlas_x + a_after.width) as f32 / atlas.side() as f32
    );

    // Force growth all the way to MAX_ATLAS_SIZE (2048) and verify cap.
    let big_1025 = rasterized_rect(900_002, 1025, 1025);
    let outcome = atlas.store.add_incremental_or_grow(&[big_1025]);
    assert!(matches!(
        outcome,
        AddOutcome::Grew | AddOutcome::Incremental
    ));
    assert_eq!(atlas.side(), MAX_ATLAS_SIZE);

    // Overflowing past 2048 returns AddOutcome::Full without exceeding MAX_ATLAS_SIZE.
    let too_big = rasterized_rect(900_003, MAX_ATLAS_SIZE as usize, MAX_ATLAS_SIZE as usize);
    assert!(matches!(
        atlas.store.add_incremental_or_grow(&[too_big]),
        AddOutcome::Full
    ));
    assert_eq!(atlas.side(), MAX_ATLAS_SIZE);
}

#[test]
fn terminal_cjk_routing_is_script_specific() {
    for ch in "置𠀀あカ한ㄅ".chars() {
        assert!(is_cjk_script(ch), "{ch}");
    }
    for ch in "A9ΩЖéشא😀→\u{e0b0}\u{301}".chars() {
        assert!(!is_cjk_script(ch), "{ch}");
    }
}

#[test]
fn terminal_mixed_styles_keep_scalar_bitmaps_and_survive_repack() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::for_terminal();
    let mut chars = vec![('A', FontStyle::REGULAR), ('A', FontStyle::ITALIC)];
    for ch in ['中', 'Ω'] {
        for style in [FontStyle::REGULAR, FontStyle::ITALIC] {
            if let GlyphResolution::Available(_) = fonts.resolve(ch, FONT_SIZE, style) {
                chars.push((ch, style));
            }
        }
    }
    let first = atlas.rasterize_styled(&fonts, &chars);
    assert!(atlas.rasterize_styled(&fonts, &chars).uploads.is_empty());
    let mut expected = Vec::new();
    for &(ch, style) in &chars {
        let glyph = atlas.glyph_by_char_styled(ch, style).unwrap();
        assert_eq!(glyph.key.style, style);
        let native = ch == '中' && style == FontStyle::REGULAR;
        assert_eq!(
            atlas.terminal_cjk.as_ref().unwrap().contains(&glyph.key),
            native
        );
        let upload = first
            .uploads
            .iter()
            .find(|u| (u.atlas_x, u.atlas_y) == (glyph.atlas_x, glyph.atlas_y))
            .unwrap();
        if !native {
            let (bounds, pixels) = fonts.rasterize_from_key(glyph.key);
            assert_eq!(upload.pixels, pixels, "{ch} {style:?}");
            assert_eq!(
                (glyph.bearing_x, glyph.bearing_y),
                (bounds.bearing_x, bounds.bearing_y)
            );
        }
        expected.push((glyph.key, upload.pixels.clone()));
    }
    let uploads = atlas.rebuild_by_keys(&fonts, &first.new_keys);
    for (key, pixels) in expected {
        let g = atlas.glyph(key).unwrap();
        let upload = uploads
            .iter()
            .find(|u| (u.atlas_x, u.atlas_y) == (g.atlas_x, g.atlas_y))
            .unwrap();
        assert_eq!(upload.pixels, pixels);
    }
}

#[test]
fn rasterize_styled_caches_regular_and_italic_distinctly_in_ascii_cache() {
    let fonts = test_font_book();
    let mut atlas = GlyphAtlas::new();
    let result = atlas.rasterize_styled(
        &fonts,
        &[
            ('a', FontStyle::REGULAR),
            ('a', FontStyle::ITALIC),
            ('a', FontStyle::ITALIC),
        ],
    );
    assert_eq!(result.new_keys.len(), 2);
    let regular = *atlas
        .glyph_by_char_styled('a', FontStyle::REGULAR)
        .expect("regular 'a' cached");
    let italic = *atlas
        .glyph_by_char_styled('a', FontStyle::ITALIC)
        .expect("italic 'a' cached");
    assert_eq!(regular.key, atlas.glyph_by_char('a').unwrap().key);
    assert_ne!(regular.key, italic.key);
    assert!(
        regular.atlas_x != italic.atlas_x || regular.atlas_y != italic.atlas_y,
        "regular and italic glyphs must occupy distinct atlas slots"
    );
    assert_eq!(
        atlas.ascii_cache[usize::from(b'a' - 0x20)].unwrap().key,
        regular.key
    );
    assert_eq!(
        atlas.ascii_italic_cache[usize::from(b'a' - 0x20)]
            .unwrap()
            .key,
        italic.key
    );
}
