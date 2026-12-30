use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use anyhow::{Context as _, Result, anyhow};
use hashbrown::{HashMap, HashSet};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_SIMULATIONS_OBLIQUE, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_OBLIQUE,
    DWRITE_GLYPH_METRICS, IDWriteFontFace, IDWriteTextAnalysisSource,
};
use windows::core::ComObjectInner as _;

use super::DirectWriteSession;
use super::rasterizer::is_cjk_script;
use super::registry::{
    FallbackTextSource, PRIMARY_FACE_ID, create_oblique_face, select_italic_family_face,
};
use crate::contracts::{
    FaceId, FontSize, FontStyle, GlyphId, GlyphKey, GlyphResolution, ResolutionKey,
};
use crate::lifecycle::FontLifecycleEvent;

/// Character resolution, fallback mapping, and resolution caching.
pub(super) struct GlyphResolver {
    pub(super) session: Rc<DirectWriteSession>,
    pub(super) resolutions: RefCell<HashMap<ResolutionKey, GlyphResolution>>,
    /// Lazy lookup of the primary family's true italic/oblique sibling font.
    /// Outer `None` = not yet queried; inner `None` = no italic sibling exists.
    pub(super) primary_italic: RefCell<Option<Option<FaceId>>>,
    /// Lazy cache of DirectWrite oblique-simulated faces keyed by base `FaceId`.
    pub(super) oblique_faces: RefCell<HashMap<FaceId, FaceId>>,
    pub(super) sharpen_cjk: bool,
    pub(super) cjk_faces: Rc<RefCell<HashSet<FaceId>>>,
    pub(super) first_fallback_emitted: Cell<bool>,
    #[cfg(test)]
    pub(super) map_calls: Cell<u32>,
}

impl GlyphResolver {
    #[cfg(test)]
    pub(super) fn map_call_count(&self) -> u32 {
        self.map_calls.get()
    }

    pub(super) fn resolve(&self, ch: char, size: f32, style: FontStyle) -> GlyphResolution {
        let Some(size) = FontSize::new(size) else {
            return GlyphResolution::Unavailable;
        };
        let key = ResolutionKey::new(ch, size, style);
        if let Some(cached) = self.resolutions.borrow().get(&key).copied() {
            return cached;
        }
        let result = self.resolve_uncached(ch, size, style);
        if self.sharpen_cjk
            && style == FontStyle::REGULAR
            && let GlyphResolution::Available(glyph_key) = result
            && glyph_key.face_id != PRIMARY_FACE_ID
            && is_cjk_script(ch)
        {
            self.cjk_faces.borrow_mut().insert(glyph_key.face_id);
        }
        self.resolutions.borrow_mut().insert(key, result);
        result
    }

    fn resolve_uncached(&self, ch: char, size: FontSize, style: FontStyle) -> GlyphResolution {
        if style.is_italic() {
            if let Some(italic_id) = self.primary_italic_face_id()
                && let Ok(glyph) = self.glyph_index_for_face(italic_id, ch)
                && glyph != 0
            {
                return GlyphResolution::Available(GlyphKey {
                    face_id: italic_id,
                    glyph_id: GlyphId::new(u32::from(glyph)),
                    size,
                    style,
                });
            }
            if let Ok(primary_glyph) = self.primary_glyph_index(ch)
                && primary_glyph != 0
            {
                let oblique_id = self.oblique_face_id(PRIMARY_FACE_ID);
                return GlyphResolution::Available(GlyphKey {
                    face_id: oblique_id,
                    glyph_id: GlyphId::new(u32::from(primary_glyph)),
                    size,
                    style,
                });
            }
        } else {
            let primary_glyph = match self.primary_glyph_index(ch) {
                Ok(glyph) => glyph,
                Err(_) => return GlyphResolution::Unavailable,
            };
            if primary_glyph != 0 {
                return GlyphResolution::Available(GlyphKey {
                    face_id: PRIMARY_FACE_ID,
                    glyph_id: GlyphId::new(u32::from(primary_glyph)),
                    size,
                    style,
                });
            }
        }
        if let Some(hit) = self.resolve_configured_fallback(ch, size, style) {
            return hit;
        }
        self.map_fallback(ch, size, style)
    }

    fn resolve_configured_fallback(
        &self,
        ch: char,
        size: FontSize,
        style: FontStyle,
    ) -> Option<GlyphResolution> {
        if self.session.configured_fallbacks.is_empty() {
            return None;
        }
        let faces = self.session.faces.borrow();
        for &face_id in &self.session.configured_fallbacks {
            let Some(face) = faces.get(face_id) else {
                continue;
            };
            if let Ok(glyph) = glyph_index_on_face(face, ch)
                && glyph != 0
            {
                drop(faces);
                let effective_face_id = if style.is_italic() {
                    self.oblique_face_id(face_id)
                } else {
                    face_id
                };
                self.emit_first_fallback(ch, effective_face_id);
                return Some(GlyphResolution::Available(GlyphKey::new(
                    effective_face_id,
                    GlyphId::new(u32::from(glyph)),
                    size,
                    style,
                )));
            }
        }
        None
    }

    fn map_fallback(&self, ch: char, size: FontSize, style: FontStyle) -> GlyphResolution {
        #[cfg(test)]
        self.map_calls.set(self.map_calls.get() + 1);

        let source = FallbackTextSource::new(ch, &self.session.locale).into_object();
        let analysis: IDWriteTextAnalysisSource = source.to_interface();
        let text_length = ch.len_utf16() as u32;
        let mut mapped_length = 0u32;
        let mut mapped_font = None;
        let mut scale = 0.0f32;
        let family = windows::core::PCWSTR(self.session.descriptor.family_name.as_ptr());

        let map_result = unsafe {
            self.session.fallback.MapCharacters(
                &analysis,
                0,
                text_length,
                None,
                family,
                self.session.descriptor.weight,
                if style.is_italic() {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    self.session.descriptor.style
                },
                self.session.descriptor.stretch,
                &mut mapped_length,
                &mut mapped_font,
                &mut scale,
            )
        };
        if map_result.is_err() {
            return GlyphResolution::Unavailable;
        }
        if mapped_length < text_length || scale <= 0.0 {
            return GlyphResolution::Unavailable;
        }
        let Some(font) = mapped_font else {
            return GlyphResolution::Unavailable;
        };
        let face = match unsafe { font.CreateFontFace() } {
            Ok(face) => face,
            Err(_) => return GlyphResolution::Unavailable,
        };
        let glyph = match glyph_index_on_face(&face, ch) {
            Ok(glyph) if glyph != 0 => glyph,
            _ => return GlyphResolution::Unavailable,
        };
        let face_id = match self.session.faces.borrow_mut().register(face) {
            Ok(id) => id,
            Err(_) => return GlyphResolution::Unavailable,
        };
        let effective_face_id = if style.is_italic() {
            let font_style = unsafe { font.GetStyle() };
            let simulations = unsafe { font.GetSimulations() };
            let has_slant = font_style == DWRITE_FONT_STYLE_ITALIC
                || font_style == DWRITE_FONT_STYLE_OBLIQUE
                || (simulations.0 & DWRITE_FONT_SIMULATIONS_OBLIQUE.0) != 0;
            if has_slant {
                face_id
            } else {
                self.oblique_face_id(face_id)
            }
        } else {
            face_id
        };
        let effective_size = size.get() * scale;
        let Some(effective_size) = FontSize::new(effective_size) else {
            return GlyphResolution::Unavailable;
        };
        let key = GlyphKey::new(
            effective_face_id,
            GlyphId::new(u32::from(glyph)),
            effective_size,
            style,
        );
        self.emit_first_fallback(ch, effective_face_id);
        GlyphResolution::Available(key)
    }

    fn emit_first_fallback(&self, ch: char, face_id: FaceId) {
        if self.first_fallback_emitted.replace(true) {
            return;
        }
        self.session
            .lifecycle
            .emit(FontLifecycleEvent::FirstFallback {
                scalar: ch,
                face_id,
            });
    }

    fn primary_glyph_index(&self, ch: char) -> Result<u16> {
        let faces = self.session.faces.borrow();
        let face = faces
            .get(PRIMARY_FACE_ID)
            .ok_or_else(|| anyhow!("primary face missing from registry"))?;
        glyph_index_on_face(face, ch)
    }

    fn glyph_index_for_face(&self, face_id: FaceId, ch: char) -> Result<u16> {
        let faces = self.session.faces.borrow();
        let face = faces
            .get(face_id)
            .ok_or_else(|| anyhow!("face {face_id} missing from registry"))?;
        glyph_index_on_face(face, ch)
    }

    fn primary_italic_face_id(&self) -> Option<FaceId> {
        if let Some(cached) = *self.primary_italic.borrow() {
            return cached;
        }
        let d = &self.session.descriptor;
        let found =
            select_italic_family_face(&self.session.factory, &d.family_name, d.weight, d.stretch)
                .and_then(|face| self.session.faces.borrow_mut().register(face).ok())
                .filter(|&id| id != PRIMARY_FACE_ID);
        *self.primary_italic.borrow_mut() = Some(found);
        found
    }

    fn oblique_face_id(&self, base_id: FaceId) -> FaceId {
        if let Some(&cached) = self.oblique_faces.borrow().get(&base_id) {
            return cached;
        }
        let base_face = self.session.faces.borrow().get(base_id).cloned();
        let registered = base_face
            .and_then(|face| create_oblique_face(&self.session.factory, &face).ok())
            .and_then(|oblique| self.session.faces.borrow_mut().register(oblique).ok())
            .unwrap_or(base_id);
        self.oblique_faces.borrow_mut().insert(base_id, registered);
        registered
    }
}

pub(super) fn glyph_index_on_face(face: &IDWriteFontFace, ch: char) -> Result<u16> {
    let codepoints = [u32::from(ch)];
    let mut glyphs = [0u16; 1];
    unsafe {
        face.GetGlyphIndices(codepoints.as_ptr(), 1, glyphs.as_mut_ptr())
            .context("GetGlyphIndices")?;
    }
    Ok(glyphs[0])
}

pub(super) fn design_advance(face: &IDWriteFontFace, glyph: u16) -> Result<f32> {
    let glyphs = [glyph];
    let mut metrics = [DWRITE_GLYPH_METRICS::default(); 1];
    unsafe {
        face.GetDesignGlyphMetrics(glyphs.as_ptr(), 1, metrics.as_mut_ptr(), false)
            .context("GetDesignGlyphMetrics")?;
    }
    Ok(metrics[0].advanceWidth as f32)
}
