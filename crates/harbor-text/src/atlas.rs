use std::cmp::Reverse;

use hashbrown::{HashMap, HashSet};

use crate::contracts::{FontSize, FontStyle, GlyphResolution, ResolutionKey};
use crate::font::FontBook;
use harbor_config::FONT_SIZE;

const ATLAS_PADDING: u32 = 1;
pub const MIN_ATLAS_SIZE: u32 = 512;
pub const MAX_ATLAS_SIZE: u32 = 2048;

// Compatibility path retained for callers that historically imported the key
// through `atlas`.
pub use crate::contracts::GlyphKey;

/// Pixel dimensions and placement of a rasterized glyph bitmap.
///
/// Backend-neutral — does not reference any specific font parser.
#[derive(Clone, Copy, Debug)]
pub struct GlyphBitmapBounds {
    /// Glyph bitmap pixel width.
    pub width: usize,
    /// Glyph bitmap pixel height.
    pub height: usize,
    /// Horizontal offset from origin to left edge of the glyph bitmap.
    pub bearing_x: i32,
    /// Vertical offset from origin to top edge of the glyph bitmap.
    pub bearing_y: i32,
    /// Horizontal distance to advance after rendering this glyph.
    pub advance_width: f32,
}

/// Transient rasterized glyph bitmap returned by `GlyphAtlas` for direct GPU upload.
/// Avoids retaining a permanent multi-MiB full-atlas CPU shadow buffer.
#[derive(Clone, Debug)]
pub struct GlyphUpload {
    /// Pixel x position within the atlas texture.
    pub atlas_x: u32,
    /// Pixel y position within the atlas texture.
    pub atlas_y: u32,
    /// Glyph bitmap width in pixels.
    pub width: u32,
    /// Glyph bitmap height in pixels.
    pub height: u32,
    /// Tightly packed row-major R8 alpha bitmap (`width * height` bytes).
    pub pixels: Vec<u8>,
}

/// Result of an incremental `rasterize_new` call.
pub struct RasterizeResult {
    /// Glyph keys that were newly rasterized and added to the cache.
    pub new_keys: Vec<GlyphKey>,
    /// True when the atlas grew or overflowed and was fully rebuilt.
    /// When true, the caller MUST rebuild all GPU vertices — all UVs changed.
    pub evicted: bool,
    /// `Some(old_side)` when the atlas grew in place (`512→1024→2048`) without
    /// moving existing glyphs, allowing GPU `copy_texture_to_texture` instead of
    /// re-uploading retained bitmaps.
    pub grew_from: Option<u32>,
    /// Bitmaps that must be uploaded to the GPU atlas texture.
    pub uploads: Vec<GlyphUpload>,
}

/// UV rectangle within the atlas texture.
#[derive(Clone, Copy)]
pub struct AtlasUv {
    /// Left UV boundary [0, 1].
    pub left: f32,
    /// Top UV boundary [0, 1].
    pub top: f32,
    /// Right UV boundary [0, 1].
    pub right: f32,
    /// Bottom UV boundary [0, 1].
    pub bottom: f32,
}

/// Atlas placement and metrics for one rasterized glyph.
#[derive(Clone, Copy)]
pub struct AtlasGlyph {
    /// Stable identity for this glyph in the atlas.
    pub key: GlyphKey,
    /// UV sub-region (unit texture coordinates).
    pub uv: AtlasUv,
    /// Glyph pixel width.
    pub width: u32,
    /// Glyph pixel height.
    pub height: u32,
    /// Horizontal offset from glyph origin to left edge of bitmap.
    pub bearing_x: i32,
    /// Vertical offset from glyph origin to top edge of bitmap.
    pub bearing_y: i32,
    /// Horizontal advance in physical pixels at this glyph's raster size.
    pub advance_width: f32,
    /// Pixel x position within the fixed-size atlas.
    pub atlas_x: u32,
    /// Pixel y position within the fixed-size atlas.
    pub atlas_y: u32,
    /// True when at least one rasterized alpha pixel is non-zero.
    pub has_ink: bool,
}

/// One shelf row in the atlas packing layout.
#[derive(Clone, Copy, Debug)]
struct Shelf {
    /// Top pixel y-coordinate of this shelf.
    y: u32,
    /// Height of this shelf (max glyph height on the shelf).
    height: u32,
    /// Next free x position on this shelf.
    next_x: u32,
}

/// One rasterised glyph (used for repacking).
struct RasterizedGlyph {
    /// Stable identity for this glyph.
    key: GlyphKey,
    /// Raster bounds and placement metrics.
    bounds: GlyphBitmapBounds,
    /// Greyscale bitmap (1 byte/pixel, 0 = transparent, 255 = opaque).
    bitmap: Vec<u8>,
}

impl RasterizedGlyph {
    fn rasterize(fonts: &FontBook, key: GlyphKey) -> Self {
        let (bounds, bitmap) = fonts.rasterize_from_key(key);
        Self {
            key,
            bounds,
            bitmap,
        }
    }
}

enum AddOutcome {
    Incremental,
    Grew,
    Full,
}

/// Shelf-packed placement and pixel storage for the CPU atlas.
///
/// This component has no knowledge of character resolution or font backends.
/// It owns all mutable layout state, including full rebuilds.
struct AtlasStore {
    side: u32,
    height: u32,
    #[cfg(test)]
    pixels: Vec<u8>,
    glyphs: HashMap<GlyphKey, AtlasGlyph>,
    shelves: Vec<Shelf>,
}

impl AtlasStore {
    fn new() -> Self {
        Self {
            side: MIN_ATLAS_SIZE,
            height: MIN_ATLAS_SIZE,
            #[cfg(test)]
            pixels: vec![0; (MIN_ATLAS_SIZE * MIN_ATLAS_SIZE) as usize],
            glyphs: HashMap::new(),
            shelves: Vec::new(),
        }
    }

    fn side(&self) -> u32 {
        self.side
    }

    fn glyph(&self, key: GlyphKey) -> Option<&AtlasGlyph> {
        self.glyphs.get(&key)
    }

    fn rebuild(&mut self, mut glyphs: Vec<RasterizedGlyph>) -> Vec<GlyphUpload> {
        glyphs.sort_by_key(|glyph| Reverse(glyph.bounds.height));
        loop {
            self.glyphs.clear();
            #[cfg(test)]
            self.pixels.fill(0);
            self.shelves.clear();

            let mut all_fit = true;
            for glyph in &glyphs {
                if !self.try_pack(glyph) {
                    all_fit = false;
                    break;
                }
            }
            if all_fit {
                break;
            }
            if self.side < MAX_ATLAS_SIZE {
                self.side = (self.side * 2).min(MAX_ATLAS_SIZE);
                #[cfg(test)]
                {
                    self.pixels = vec![0; (self.side * self.side) as usize];
                }
                continue;
            }
            tracing::warn!("atlas full during full rebuild; dropping glyphs");
            break;
        }
        self.height = self.shelves.last().map_or(1, |s| s.y + s.height);
        glyphs
            .into_iter()
            .filter_map(|g| {
                let placement = self.glyphs.get(&g.key)?;
                Some(GlyphUpload {
                    atlas_x: placement.atlas_x,
                    atlas_y: placement.atlas_y,
                    width: placement.width,
                    height: placement.height,
                    pixels: g.bitmap,
                })
            })
            .collect()
    }

    #[cfg(test)]
    fn add_incremental(&mut self, glyphs: &[RasterizedGlyph]) -> bool {
        for glyph in glyphs {
            if !self.try_pack(glyph) {
                return false;
            }
        }
        self.height = self.shelves.last().map_or(1, |s| s.y + s.height);
        true
    }

    fn add_incremental_or_grow(&mut self, glyphs: &[RasterizedGlyph]) -> AddOutcome {
        let mut grew = false;
        for glyph in glyphs {
            while !self.try_pack(glyph) {
                if !self.grow() {
                    return AddOutcome::Full;
                }
                grew = true;
            }
        }
        self.height = self.shelves.last().map_or(1, |s| s.y + s.height);
        if grew {
            AddOutcome::Grew
        } else {
            AddOutcome::Incremental
        }
    }

    fn grow(&mut self) -> bool {
        if self.side >= MAX_ATLAS_SIZE {
            return false;
        }
        let old_side = self.side;
        let new_side = (old_side * 2).min(MAX_ATLAS_SIZE);
        #[cfg(test)]
        {
            let mut new_pixels = vec![0u8; (new_side * new_side) as usize];
            let used_rows = self
                .shelves
                .last()
                .map_or(0, |s| s.y + s.height)
                .min(old_side) as usize;
            let old_stride = old_side as usize;
            let new_stride = new_side as usize;
            for row in 0..used_rows {
                let src_start = row * old_stride;
                let dst_start = row * new_stride;
                new_pixels[dst_start..dst_start + old_stride]
                    .copy_from_slice(&self.pixels[src_start..src_start + old_stride]);
            }
            self.pixels = new_pixels;
        }
        self.side = new_side;
        let side_f = new_side as f32;
        for glyph in self.glyphs.values_mut() {
            glyph.uv = AtlasUv {
                left: glyph.atlas_x as f32 / side_f,
                top: glyph.atlas_y as f32 / side_f,
                right: (glyph.atlas_x + glyph.width) as f32 / side_f,
                bottom: (glyph.atlas_y + glyph.height) as f32 / side_f,
            };
        }
        true
    }

    fn len(&self) -> usize {
        self.glyphs.len()
    }

    fn glyph_keys(&self) -> Vec<GlyphKey> {
        self.glyphs.values().map(|glyph| glyph.key).collect()
    }

    fn shelf_count(&self) -> usize {
        self.shelves.len()
    }

    #[cfg(test)]
    fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    fn height(&self) -> u32 {
        self.height
    }
}

impl AtlasStore {
    fn try_pack(&mut self, glyph: &RasterizedGlyph) -> bool {
        if self.pack_onto_existing_shelf(glyph) {
            return true;
        }
        let gw = glyph.bounds.width as u32 + ATLAS_PADDING;
        let gh = glyph.bounds.height as u32 + ATLAS_PADDING;
        let shelf_y = self.shelves.last().map_or(0, |s| s.y + s.height);
        if gw > self.side || shelf_y + gh > self.side {
            return false;
        }
        self.start_new_shelf(glyph);
        true
    }

    fn pack_onto_existing_shelf(&mut self, glyph: &RasterizedGlyph) -> bool {
        let gw = glyph.bounds.width as u32 + ATLAS_PADDING;
        let gh = glyph.bounds.height as u32 + ATLAS_PADDING;
        for index in 0..self.shelves.len() {
            if self.shelves[index].height < gh || self.shelves[index].next_x + gw > self.side {
                continue;
            }
            let x = self.shelves[index].next_x;
            let y = self.shelves[index].y;
            self.blit_glyph(glyph, x, y);
            self.insert_placement(glyph, x, y);
            self.shelves[index].next_x += glyph.bounds.width as u32 + ATLAS_PADDING;
            return true;
        }
        false
    }

    fn start_new_shelf(&mut self, glyph: &RasterizedGlyph) {
        let x = 0;
        let y = self.shelves.last().map_or(0, |s| s.y + s.height);
        self.blit_glyph(glyph, x, y);
        self.insert_placement(glyph, x, y);
        self.shelves.push(Shelf {
            y,
            height: glyph.bounds.height as u32 + ATLAS_PADDING,
            next_x: glyph.bounds.width as u32 + ATLAS_PADDING,
        });
    }

    fn insert_placement(&mut self, glyph: &RasterizedGlyph, x: u32, y: u32) {
        let side = self.side as f32;
        let has_ink = glyph.bitmap.iter().any(|&b| b != 0);
        self.glyphs.insert(
            glyph.key,
            AtlasGlyph {
                key: glyph.key,
                uv: AtlasUv {
                    left: x as f32 / side,
                    top: y as f32 / side,
                    right: (x + glyph.bounds.width as u32) as f32 / side,
                    bottom: (y + glyph.bounds.height as u32) as f32 / side,
                },
                width: glyph.bounds.width as u32,
                height: glyph.bounds.height as u32,
                bearing_x: glyph.bounds.bearing_x,
                bearing_y: glyph.bounds.bearing_y,
                advance_width: glyph.bounds.advance_width,
                atlas_x: x,
                atlas_y: y,
                has_ink,
            },
        );
    }

    fn blit_glyph(&mut self, glyph: &RasterizedGlyph, x: u32, y: u32) {
        #[cfg(test)]
        for row in 0..glyph.bounds.height {
            let dst_start = ((y + row as u32) * self.side + x) as usize;
            let src_start = row * glyph.bounds.width;
            self.pixels[dst_start..dst_start + glyph.bounds.width]
                .copy_from_slice(&glyph.bitmap[src_start..src_start + glyph.bounds.width]);
        }
        #[cfg(not(test))]
        let _ = (glyph, x, y);
    }
}

/// CPU-side glyph resolution cache and rasterization orchestration.
///
/// Shelf packing, placements, pixels, and rebuild layout are delegated to
/// the private `AtlasStore`. Character collection and space filtering remain the caller's
/// responsibility.
pub struct GlyphAtlas {
    resolution: HashMap<ResolutionKey, GlyphResolution>,
    // Repacking only has glyph keys, not the original scalars. Keep the
    // raster choice alongside resolution, without inventing a font style.
    terminal_cjk: Option<HashSet<GlyphKey>>,
    store: AtlasStore,
    font_size: FontSize,
    ascii_cache: [Option<AtlasGlyph>; 95],
    ascii_italic_cache: [Option<AtlasGlyph>; 95],
    revision: u64,
}

fn is_cjk_script(ch: char) -> bool {
    use icu_properties::{CodePointMapData, props::Script};
    !ch.is_ascii()
        && matches!(
            CodePointMapData::<Script>::new().get(ch),
            Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
        )
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl GlyphAtlas {
    pub fn new() -> Self {
        Self {
            resolution: HashMap::new(),
            terminal_cjk: None,
            store: AtlasStore::new(),
            font_size: FontSize::new(FONT_SIZE).expect("default font size must be valid"),
            ascii_cache: [None; 95],
            ascii_italic_cache: [None; 95],
            revision: 0,
        }
    }

    /// Terminal cells use native grayscale coverage for upright CJK glyphs.
    /// UI atlases retain the default scalar path.
    pub fn for_terminal() -> Self {
        Self {
            terminal_cjk: Some(HashSet::new()),
            ..Self::new()
        }
    }

    fn resolve_key(&mut self, fonts: &FontBook, request: ResolutionKey) -> Option<GlyphKey> {
        let resolution = self.resolution.entry(request).or_insert_with(|| {
            let ResolutionKey {
                scalar,
                size,
                style,
            } = request;
            let resolved = fonts.resolve(scalar, size.get(), style);
            if let Some(cjk) = &mut self.terminal_cjk
                && style == FontStyle::REGULAR
                && let GlyphResolution::Available(key) = resolved
                && is_cjk_script(scalar)
            {
                cjk.insert(key);
            }
            resolved
        });
        match *resolution {
            GlyphResolution::Available(key) => Some(key),
            GlyphResolution::Unavailable => None,
        }
    }

    fn rasterize_keys(&self, fonts: &FontBook, keys: &[GlyphKey]) -> Vec<RasterizedGlyph> {
        let mut glyphs = Vec::with_capacity(keys.len());
        let mut cjk = Vec::new();
        for &key in keys {
            if self
                .terminal_cjk
                .as_ref()
                .is_some_and(|set| set.contains(&key))
            {
                cjk.push(key);
            } else {
                glyphs.push(RasterizedGlyph::rasterize(fonts, key));
            }
        }
        if !cjk.is_empty() {
            let bitmaps = fonts.rasterize_cjk(&cjk);
            glyphs.extend(cjk.into_iter().zip(bitmaps).map(|(key, (bounds, bitmap))| {
                RasterizedGlyph {
                    key,
                    bounds,
                    bitmap,
                }
            }));
        }
        glyphs
    }

    fn set_font_size(&mut self, size: FontSize) {
        if self.font_size != size {
            self.font_size = size;
            self.refresh_ascii_cache();
        }
    }

    fn refresh_ascii_cache(&mut self) {
        for byte in 0x20_u8..=0x7e_u8 {
            let ch = byte as char;
            let idx = usize::from(byte - 0x20);
            let regular = ResolutionKey::new(ch, self.font_size, FontStyle::REGULAR);
            self.ascii_cache[idx] = match self.resolution.get(&regular) {
                Some(GlyphResolution::Available(key)) => self.store.glyph(*key).copied(),
                _ => None,
            };
            let italic = ResolutionKey::new(ch, self.font_size, FontStyle::ITALIC);
            self.ascii_italic_cache[idx] = match self.resolution.get(&italic) {
                Some(GlyphResolution::Available(key)) => self.store.glyph(*key).copied(),
                _ => None,
            };
        }
    }

    /// Given a slice of chars, rasterizes any not yet in the persistent cache.
    ///
    /// Chars should be pre-filtered (no spaces) and deduplicated by the caller
    /// for best performance, but this method sorts and deduplicates internally.
    ///
    /// Returns `RasterizeResult` with newly added glyph keys and an eviction flag.
    /// When `evicted` is true, all UVs have changed and the caller must rebuild
    /// all GPU vertices.
    pub fn rasterize_new(&mut self, fonts: &FontBook, chars: &[char]) -> RasterizeResult {
        let size = FontSize::new(fonts.size()).expect("configured font size must be valid");
        self.set_font_size(size);
        self.rasterize_new_at_size(fonts, chars, size)
    }

    /// Adds requested glyphs incrementally, collecting the full active set only
    /// when packing fails. The callback must include unchanged visible glyphs and
    /// overlays; entries outside that set are reclaimable during the repack.
    pub fn rasterize_new_with_active(
        &mut self,
        fonts: &FontBook,
        chars: &[char],
        active: impl FnOnce() -> Vec<char>,
    ) -> RasterizeResult {
        let size = FontSize::new(fonts.size()).expect("configured font size must be valid");
        self.set_font_size(size);
        self.rasterize_new_at_size_with_retention(fonts, chars, size, |atlas| {
            active()
                .into_iter()
                .filter_map(|ch| {
                    atlas.resolve_key(fonts, ResolutionKey::new(ch, size, FontStyle::REGULAR))
                })
                .collect()
        })
    }

    /// Rasterizes uncached `(char, FontStyle)` pairs at the configured font size.
    pub fn rasterize_styled(
        &mut self,
        fonts: &FontBook,
        styled_chars: &[(char, FontStyle)],
    ) -> RasterizeResult {
        let size = FontSize::new(fonts.size()).expect("configured font size must be valid");
        self.set_font_size(size);
        let retained_keys = self.store.glyph_keys();
        self.rasterize_styled_at_size_with_retention(fonts, styled_chars, size, |_| retained_keys)
    }

    /// Adds requested `(char, FontStyle)` glyphs incrementally, collecting the full
    /// active styled set only when packing fails.
    pub fn rasterize_styled_with_active(
        &mut self,
        fonts: &FontBook,
        styled_chars: &[(char, FontStyle)],
        active: impl FnOnce() -> Vec<(char, FontStyle)>,
    ) -> RasterizeResult {
        let size = FontSize::new(fonts.size()).expect("configured font size must be valid");
        self.set_font_size(size);
        self.rasterize_styled_at_size_with_retention(fonts, styled_chars, size, |atlas| {
            active()
                .into_iter()
                .filter_map(|(ch, style)| {
                    atlas.resolve_key(fonts, ResolutionKey::new(ch, size, style))
                })
                .collect()
        })
    }

    /// Rasterizes uncached glyphs at an explicit physical font size.
    ///
    /// Unlike [`Self::rasterize_new`], this does not change the default size used
    /// by the legacy character lookup path.
    pub fn rasterize_new_at_size(
        &mut self,
        fonts: &FontBook,
        chars: &[char],
        size: FontSize,
    ) -> RasterizeResult {
        let retained_keys = self.store.glyph_keys();
        self.rasterize_new_at_size_retaining(fonts, chars, size, &retained_keys)
    }

    /// Rasterizes at an explicit size and, if repacking is required, evicts
    /// entries not present in `retained_keys`.
    pub fn rasterize_new_at_size_retaining(
        &mut self,
        fonts: &FontBook,
        chars: &[char],
        size: FontSize,
        retained_keys: &[GlyphKey],
    ) -> RasterizeResult {
        self.rasterize_new_at_size_with_retention(fonts, chars, size, |_| retained_keys.to_vec())
    }

    fn rasterize_new_at_size_with_retention(
        &mut self,
        fonts: &FontBook,
        chars: &[char],
        size: FontSize,
        retained_keys: impl FnOnce(&mut Self) -> Vec<GlyphKey>,
    ) -> RasterizeResult {
        let styled: Vec<(char, FontStyle)> =
            chars.iter().map(|&ch| (ch, FontStyle::REGULAR)).collect();
        self.rasterize_styled_at_size_with_retention(fonts, &styled, size, retained_keys)
    }

    fn rasterize_styled_at_size_with_retention(
        &mut self,
        fonts: &FontBook,
        styled_chars: &[(char, FontStyle)],
        size: FontSize,
        retained_keys: impl FnOnce(&mut Self) -> Vec<GlyphKey>,
    ) -> RasterizeResult {
        if styled_chars.is_empty() {
            return RasterizeResult {
                new_keys: Vec::new(),
                evicted: false,
                grew_from: None,
                uploads: Vec::new(),
            };
        }
        let mut styled_chars: Vec<(char, FontStyle)> = styled_chars.to_vec();
        styled_chars.sort_unstable();
        styled_chars.dedup();

        // Collect only new available glyphs (not yet cached), deduplicated by GlyphKey.
        let mut new_keys = Vec::new();
        let mut queued: HashSet<GlyphKey> = HashSet::new();
        for &(ch, style) in &styled_chars {
            let request = ResolutionKey::new(ch, size, style);
            let Some(key) = self.resolve_key(fonts, request) else {
                continue;
            };
            if self.store.glyph(key).is_some() || !queued.insert(key) {
                continue;
            }
            new_keys.push(key);
        }

        if new_keys.is_empty() {
            return RasterizeResult {
                new_keys: Vec::new(),
                evicted: false,
                grew_from: None,
                uploads: Vec::new(),
            };
        }

        let new_glyphs = self.rasterize_keys(fonts, &new_keys);
        let old_side = self.store.side();

        tracing::debug!(
            new_glyphs = new_glyphs.len(),
            total_glyphs = self.store.len() + new_glyphs.len(),
            "rasterizing new glyphs"
        );

        match self.store.add_incremental_or_grow(&new_glyphs) {
            AddOutcome::Incremental => {
                if size == self.font_size {
                    self.refresh_ascii_cache();
                }
                let uploads = self.collect_uploads(new_glyphs);
                RasterizeResult {
                    new_keys,
                    evicted: false,
                    grew_from: None,
                    uploads,
                }
            }
            AddOutcome::Grew => {
                self.revision = self
                    .revision
                    .checked_add(1)
                    .expect("glyph atlas revision overflow");
                self.refresh_ascii_cache();
                let uploads = self.collect_uploads(new_glyphs);
                RasterizeResult {
                    new_keys,
                    evicted: true,
                    grew_from: Some(old_side),
                    uploads,
                }
            }
            AddOutcome::Full => {
                tracing::debug!("atlas full; evicting and rebuilding");
                let all_keys: Vec<GlyphKey> = retained_keys(self)
                    .into_iter()
                    .chain(new_keys.iter().copied())
                    .collect();
                let uploads = self.rebuild_by_keys(fonts, &all_keys);
                RasterizeResult {
                    new_keys: all_keys,
                    evicted: true,
                    grew_from: None,
                    uploads,
                }
            }
        }
    }

    fn collect_uploads(&self, glyphs: Vec<RasterizedGlyph>) -> Vec<GlyphUpload> {
        glyphs
            .into_iter()
            .filter_map(|g| {
                let placement = self.store.glyph(g.key)?;
                Some(GlyphUpload {
                    atlas_x: placement.atlas_x,
                    atlas_y: placement.atlas_y,
                    width: placement.width,
                    height: placement.height,
                    pixels: g.bitmap,
                })
            })
            .collect()
    }

    /// Drops bitmap placement and rebuilds the atlas from scratch.
    ///
    /// Resolution cache is retained. `chars` should be pre-filtered and
    /// deduplicated by the caller. Glyphs are sorted by height descending.
    /// Returns the packed glyph bitmaps for uploading to the GPU atlas texture.
    pub fn rebuild(&mut self, fonts: &FontBook, chars: &[char]) -> Vec<GlyphUpload> {
        let size = FontSize::new(fonts.size()).expect("configured font size must be valid");
        self.font_size = size;
        let style = FontStyle::REGULAR;
        let mut keys: Vec<GlyphKey> = Vec::new();
        let mut seen: HashSet<GlyphKey> = HashSet::new();
        for ch in chars {
            let request = ResolutionKey::new(*ch, size, style);
            if let Some(key) = self.resolve_key(fonts, request)
                && seen.insert(key)
            {
                keys.push(key);
            }
        }
        self.rebuild_by_keys(fonts, &keys)
    }

    /// Rebuild the atlas from resolved glyph keys (internal).
    fn rebuild_by_keys(&mut self, fonts: &FontBook, keys: &[GlyphKey]) -> Vec<GlyphUpload> {
        let mut unique_keys: Vec<GlyphKey> = keys.to_vec();
        unique_keys.sort();
        unique_keys.dedup();

        let glyphs = self.rasterize_keys(fonts, &unique_keys);
        let uploads = self.store.rebuild(glyphs);
        self.revision = self
            .revision
            .checked_add(1)
            .expect("glyph atlas revision overflow");
        self.refresh_ascii_cache();

        tracing::debug!(
            glyphs = self.store.len(),
            atlas_height = self.store.height(),
            shelves = self.store.shelf_count(),
            "glyph atlas full rebuild"
        );
        uploads
    }

    /// Looks up a cached glyph by its stable key. Returns `None` if not cached.
    pub fn glyph(&self, key: GlyphKey) -> Option<&AtlasGlyph> {
        self.store.glyph(key)
    }

    /// Looks up a cached glyph by character. Returns `None` if not cached
    /// or if the character resolved as unavailable.
    pub fn glyph_by_char(&self, ch: char) -> Option<&AtlasGlyph> {
        self.glyph_by_char_styled(ch, FontStyle::REGULAR)
    }

    /// Looks up a cached glyph by character and style. Returns `None` if not cached
    /// or if the character resolved as unavailable.
    pub fn glyph_by_char_styled(&self, ch: char, style: FontStyle) -> Option<&AtlasGlyph> {
        if (0x20..=0x7e).contains(&(ch as u32)) {
            if style == FontStyle::REGULAR {
                return self.ascii_cache[ch as usize - 0x20].as_ref();
            }
            if style == FontStyle::ITALIC {
                return self.ascii_italic_cache[ch as usize - 0x20].as_ref();
            }
        }
        self.glyph_by_char_at_size_styled(ch, self.font_size, style)
    }

    /// Looks up a cached glyph by character at an explicit physical font size.
    pub fn glyph_by_char_at_size(&self, ch: char, size: FontSize) -> Option<&AtlasGlyph> {
        self.glyph_by_char_at_size_styled(ch, size, FontStyle::REGULAR)
    }

    /// Looks up a cached glyph by character, physical font size, and style.
    pub fn glyph_by_char_at_size_styled(
        &self,
        ch: char,
        size: FontSize,
        style: FontStyle,
    ) -> Option<&AtlasGlyph> {
        let request = ResolutionKey::new(ch, size, style);
        match self.resolution.get(&request)? {
            GlyphResolution::Available(key) => self.store.glyph(*key),
            GlyphResolution::Unavailable => None,
        }
    }

    pub fn len(&self) -> usize {
        self.store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(test)]
    pub fn pixels(&self) -> &[u8] {
        self.store.pixels()
    }

    pub fn height(&self) -> u32 {
        self.store.height()
    }

    pub fn side(&self) -> u32 {
        self.store.side()
    }

    pub fn width(&self) -> u32 {
        self.store.side()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
