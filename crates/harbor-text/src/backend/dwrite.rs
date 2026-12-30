//! DirectWrite primary-face backend with system font fallback.
//!
//! Owns a factory, system fallback service, primary descriptor, face registry,
//! and resolution cache. Long-lived state holds only those native handles and
//! caches — never a complete font-file byte buffer.
//!
//! Ownership rules:
//! - System `IDWriteFontCollection` is discovery-only and dropped after primary selection.
//! - `CreateFontFileReference` is consumed by `CreateFontFace` and not stored on `DwriteState`.
//! - `MapCharacters` fonts are registered only when they produce a usable nonzero glyph;
//!   rejected mappings never enter `NativeFaceRegistry`.
//! - Configured paths are opened as process-private faces and are not registered
//!   in system font collections.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
#[cfg(test)]
use std::{os::windows::ffi::OsStrExt, path::Path};

use anyhow::{Context as _, Result, anyhow, bail};
use hashbrown::{HashMap, HashSet};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_SIMULATIONS_OBLIQUE, DWRITE_FONT_STRETCH,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STYLE_OBLIQUE, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN,
    DWRITE_GRID_FIT_MODE, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_GRID_FIT_MODE_ENABLED,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_OUTLINE_THRESHOLD_ANTIALIASED,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_RENDERING_MODE, DWRITE_RENDERING_MODE_DEFAULT,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_RENDERING_MODE_OUTLINE,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, DWriteCreateFactory,
    IDWriteFactory, IDWriteFactory2, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace1,
    IDWriteFontFace2, IDWriteFontFallback, IDWriteFontFile, IDWriteLocalizedStrings,
    IDWriteNumberSubstitution, IDWriteRenderingParams2, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Impl,
};
#[cfg(test)]
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_FACE_TYPE, DWRITE_FONT_FILE_TYPE, DWRITE_FONT_SIMULATIONS_NONE, IDWriteFontFace3,
};
use windows::core::{BOOL, ComObjectInner as _, Interface, implement};

mod sequence;
use crate::atlas::GlyphBitmapBounds;
use crate::contracts::{
    FaceId, FontSize, FontStyle, GlyphId, GlyphKey, GlyphResolution, ResolutionKey,
};
use crate::lifecycle::{FontLifecycleEvent, FontLifecycleSink};
use crate::metrics::FontMetrics;

const PRIMARY_FACE_ID: FaceId = FaceId::PRIMARY;
const LOCALE_NAME_MAX: usize = 85;

/// Primary family and style metadata for DirectWrite fallback mapping.
#[derive(Clone)]
struct PrimaryDescriptor {
    family_name: Vec<u16>,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
    stretch: DWRITE_FONT_STRETCH,
}

/// Fingerprint for deduplicating native faces across fallback mappings.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FaceFingerprint {
    reference_key: Vec<u8>,
    face_index: u32,
    simulations: u32,
}

/// Session-local stable identity and ownership of native faces used for rendering.
struct NativeFaceRegistry {
    faces: HashMap<FaceId, IDWriteFontFace>,
    fingerprints: HashMap<FaceFingerprint, FaceId>,
}

impl NativeFaceRegistry {
    fn with_primary(face: IDWriteFontFace) -> Result<Self> {
        let fingerprint = face_fingerprint(&face)?;
        let mut faces = HashMap::new();
        faces.insert(PRIMARY_FACE_ID, face);
        let mut fingerprints = HashMap::new();
        fingerprints.insert(fingerprint, PRIMARY_FACE_ID);
        Ok(Self {
            faces,
            fingerprints,
        })
    }

    fn register(&mut self, face: IDWriteFontFace) -> Result<FaceId> {
        let fingerprint = face_fingerprint(&face)?;
        if let Some(&id) = self.fingerprints.get(&fingerprint) {
            return Ok(id);
        }
        // IDs start at zero and faces are never removed from this session.
        let id = FaceId::new(self.faces.len() as u64);
        self.fingerprints.insert(fingerprint, id);
        self.faces.insert(id, face);
        Ok(id)
    }

    fn get(&self, face_id: FaceId) -> Option<&IDWriteFontFace> {
        self.faces.get(&face_id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.faces.len()
    }
}

/// Minimal COM text-analysis source for one Unicode scalar.
#[implement(IDWriteTextAnalysisSource)]
struct FallbackTextSource {
    text: Vec<u16>,
    locale: Vec<u16>,
}

impl FallbackTextSource {
    fn new(ch: char, locale: &[u16]) -> Self {
        let mut text = vec![0u16; ch.len_utf16()];
        ch.encode_utf16(&mut text);
        Self {
            text,
            locale: locale.to_vec(),
        }
    }

    #[cfg(test)]
    fn utf16_len(&self) -> u32 {
        self.text.len() as u32
    }
}

impl IDWriteTextAnalysisSource_Impl for FallbackTextSource_Impl {
    fn GetTextAtPosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        unsafe {
            if (textposition as usize) < self.text.len() {
                *textstring = self.text.as_ptr().add(textposition as usize) as *mut u16;
                *textlength = self.text.len() as u32 - textposition;
            } else {
                *textstring = std::ptr::null_mut();
                *textlength = 0;
            }
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        unsafe {
            if textposition == 0 || textposition as usize > self.text.len() {
                *textstring = std::ptr::null_mut();
                *textlength = 0;
            } else {
                *textstring = self.text.as_ptr() as *mut u16;
                *textlength = textposition;
            }
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(
        &self,
    ) -> windows::Win32::Graphics::DirectWrite::DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(
        &self,
        textposition: u32,
        textlength: *mut u32,
        localename: *mut *mut u16,
    ) -> windows::core::Result<()> {
        unsafe {
            if (textposition as usize) < self.text.len() {
                *localename = self.locale.as_ptr() as *mut u16;
                *textlength = self.text.len() as u32 - textposition;
            } else {
                *localename = std::ptr::null_mut();
                *textlength = 0;
            }
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        _textposition: u32,
        textlength: *mut u32,
        numbersubstitution: windows::core::OutRef<'_, IDWriteNumberSubstitution>,
    ) -> windows::core::Result<()> {
        unsafe {
            *textlength = 0;
        }
        numbersubstitution.write(None).ok();
        Ok(())
    }
}

/// Native handles and the session-local face registry shared by its components.
struct DirectWriteSession {
    factory: IDWriteFactory2,
    fallback: IDWriteFontFallback,
    descriptor: PrimaryDescriptor,
    faces: Rc<RefCell<NativeFaceRegistry>>,
    configured_fallbacks: Vec<FaceId>,
    locale: Vec<u16>,
    lifecycle: Rc<dyn FontLifecycleSink>,
}

/// Character resolution, fallback mapping, and resolution caching.
struct GlyphResolver {
    session: Rc<DirectWriteSession>,
    resolutions: RefCell<HashMap<ResolutionKey, GlyphResolution>>,
    /// Lazy lookup of the primary family's true italic/oblique sibling font.
    /// Outer `None` = not yet queried; inner `None` = no italic sibling exists.
    primary_italic: RefCell<Option<Option<FaceId>>>,
    /// Lazy cache of DirectWrite oblique-simulated faces keyed by base `FaceId`.
    oblique_faces: RefCell<HashMap<FaceId, FaceId>>,
    sharpen_cjk: bool,
    cjk_faces: Rc<RefCell<HashSet<FaceId>>>,
    first_fallback_emitted: Cell<bool>,
    #[cfg(test)]
    map_calls: Cell<u32>,
}

/// Glyph bitmap rasterization using the session's factory and face registry.
struct GlyphRasterizer {
    factory: IDWriteFactory2,
    faces: Rc<RefCell<NativeFaceRegistry>>,
    /// Neutral linear rendering params matching Direct2D's CJK grayscale path.
    cjk_rendering_params: Option<IDWriteRenderingParams2>,
    cjk_faces: Rc<RefCell<HashSet<FaceId>>>,
    recommended_modes:
        RefCell<HashMap<(FaceId, FontSize), (DWRITE_RENDERING_MODE, DWRITE_GRID_FIT_MODE)>>,
}

/// Small composition root for one DirectWrite font session.
pub(crate) struct DwriteState {
    session: Rc<DirectWriteSession>,
    resolver: GlyphResolver,
    rasterizer: GlyphRasterizer,
    sequence: RefCell<sequence::SequencePresenter>,
    primary_metrics: FontMetrics,
    selection_warnings: Vec<String>,
}

impl DwriteState {
    pub(crate) fn primary_warning(&self) -> Option<&str> {
        self.selection_warnings.first().map(String::as_str)
    }

    pub(crate) fn selection_warnings(&self) -> &[String] {
        &self.selection_warnings
    }
    pub(crate) fn present_sequence(
        &self,
        request: &crate::SequenceRequest,
    ) -> std::sync::Arc<crate::SequencePresentation> {
        self.sequence.borrow_mut().present(&self.session, request)
    }
    pub(crate) fn presentation_generation(&self) -> crate::PresentationGeneration {
        self.sequence.borrow().generation()
    }
    pub(crate) fn invalidate_presentations(&self) {
        self.sequence.borrow_mut().invalidate();
    }
    pub(crate) fn sequence_cache_stats(&self) -> crate::SequenceCacheStats {
        self.sequence.borrow().stats()
    }
    pub(crate) fn sequence_capabilities(&self) -> crate::SequenceCapabilities {
        self.sequence.borrow_mut().capabilities(&self.session)
    }
    pub(crate) fn trim_idle_offscreen(
        &self,
        now: std::time::Instant,
        max_idle: std::time::Duration,
    ) -> bool {
        self.sequence
            .borrow_mut()
            .trim_idle_offscreen(now, max_idle)
    }
    pub(crate) fn offscreen_idle_deadline(
        &self,
        max_idle: std::time::Duration,
    ) -> Option<std::time::Instant> {
        self.sequence.borrow().offscreen_idle_deadline(max_idle)
    }

    fn from_session(
        session: DirectWriteSession,
        primary_metrics: FontMetrics,
        sharpen_cjk: bool,
    ) -> Self {
        let session = Rc::new(session);
        let faces = Rc::clone(&session.faces);
        let cjk_faces = Rc::new(RefCell::new(HashSet::new()));
        let resolver = GlyphResolver {
            session: Rc::clone(&session),
            resolutions: RefCell::new(HashMap::new()),
            primary_italic: RefCell::new(None),
            oblique_faces: RefCell::new(HashMap::new()),
            sharpen_cjk,
            cjk_faces: Rc::clone(&cjk_faces),
            first_fallback_emitted: Cell::new(false),
            #[cfg(test)]
            map_calls: Cell::new(0),
        };
        let cjk_rendering_params = sharpen_cjk
            .then(|| create_neutral_rendering_params(&session.factory).ok())
            .flatten();
        let rasterizer = GlyphRasterizer {
            factory: session.factory.clone(),
            faces,
            cjk_rendering_params,
            cjk_faces,
            recommended_modes: RefCell::new(HashMap::new()),
        };
        Self {
            session,
            resolver,
            rasterizer,
            sequence: RefCell::new(sequence::SequencePresenter::new()),
            primary_metrics,
            selection_warnings: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn from_primary(
        (factory, fallback, locale): (IDWriteFactory2, IDWriteFontFallback, Vec<u16>),
        (primary_face, descriptor): (IDWriteFontFace, PrimaryDescriptor),
        fallback_families: &[String],
        size: f32,
        lifecycle: Rc<dyn FontLifecycleSink>,
        context_label: &str,
        mut warnings: Vec<String>,
        sharpen_cjk: bool,
    ) -> Result<Self> {
        let primary_metrics = font_metrics_from_face(&primary_face, size)
            .with_context(|| format!("measure {context_label}"))?;
        let mut faces = NativeFaceRegistry::with_primary(primary_face)
            .with_context(|| format!("register {context_label}"))?;
        let configured_fallbacks =
            register_configured_fallbacks(&factory, &mut faces, fallback_families, &mut warnings);
        let mut state = Self::from_session(
            DirectWriteSession {
                factory,
                fallback,
                descriptor,
                faces: Rc::new(RefCell::new(faces)),
                configured_fallbacks,
                locale,
                lifecycle,
            },
            primary_metrics,
            sharpen_cjk,
        );
        state.selection_warnings = warnings;
        Ok(state)
    }

    /// Opens a configured terminal family when usable, otherwise warns and falls back to
    /// the existing system monospace selection policy. Also registers any available
    /// configured fallback families in order.
    pub(crate) fn open_primary_with_sink(
        family: Option<&str>,
        fallback_families: &[String],
        size: f32,
        lifecycle: Rc<dyn FontLifecycleSink>,
    ) -> Result<Self> {
        let env = open_factory_fallback_locale()?;
        let mut warnings = Vec::new();
        let selected = family
            .map(|family| select_family_primary(&env.0, family))
            .transpose();
        let primary = match selected {
            Ok(Some(primary)) => primary,
            Ok(None) => select_system_primary(&env.0)?,
            Err(error) => {
                let requested = family.unwrap_or_default();
                tracing::warn!(family = requested, %error, "configured font family unavailable; using system primary");
                warnings.push(format!(
                    "configured font family `{requested}` unavailable; using system primary: {error}"
                ));
                select_system_primary(&env.0)?
            }
        };
        Self::from_primary(
            env,
            primary,
            fallback_families,
            size,
            lifecycle,
            "DirectWrite primary face",
            warnings,
            true,
        )
    }

    /// Opens a configured UI family when usable, otherwise falls back to the OS
    /// default UI primary face (e.g. Segoe UI). Also registers any available
    /// configured UI fallback families in order.
    pub(crate) fn open_ui_primary_with_sink(
        family: Option<&str>,
        fallback_families: &[String],
        size: f32,
        lifecycle: Rc<dyn FontLifecycleSink>,
    ) -> Result<Self> {
        let env = open_factory_fallback_locale()?;
        let mut warnings = Vec::new();
        let selected = family
            .map(|family| select_family_primary_inner(&env.0, family, false))
            .transpose();
        let primary = match selected {
            Ok(Some(primary)) => primary,
            Ok(None) => select_system_ui_primary(&env.0)?,
            Err(error) => {
                let requested = family.unwrap_or_default();
                tracing::warn!(family = requested, %error, "configured UI font family unavailable; using system UI primary");
                warnings.push(format!(
                    "configured UI font family `{requested}` unavailable; using system UI primary: {error}"
                ));
                select_system_ui_primary(&env.0)?
            }
        };
        Self::from_primary(
            env,
            primary,
            fallback_families,
            size,
            lifecycle,
            "DirectWrite UI primary face",
            warnings,
            false,
        )
    }

    /// Select a system monospace/fixed-pitch primary face and retain it.
    #[cfg(test)]
    pub(crate) fn open_system_primary() -> Result<Self> {
        Self::open_system_primary_with_sink(Rc::new(crate::lifecycle::TracingFontLifecycleSink))
    }

    #[cfg(test)]
    pub(crate) fn open_system_primary_with_sink(
        lifecycle: Rc<dyn FontLifecycleSink>,
    ) -> Result<Self> {
        let env = open_factory_fallback_locale()?;
        let primary = select_system_primary(&env.0)?;
        Self::from_primary(
            env,
            primary,
            &[],
            crate::DEFAULT_FONT_SIZE,
            lifecycle,
            "DirectWrite system primary face",
            Vec::new(),
            true,
        )
    }

    /// Open a process-private primary face from a filesystem font path.
    #[cfg(test)]
    pub(crate) fn open_configured_primary(path: &Path) -> Result<Self> {
        Self::open_configured_primary_with_sink(
            path,
            Rc::new(crate::lifecycle::TracingFontLifecycleSink),
        )
    }

    #[cfg(test)]
    pub(crate) fn open_configured_primary_with_sink(
        path: &Path,
        lifecycle: Rc<dyn FontLifecycleSink>,
    ) -> Result<Self> {
        let env = open_factory_fallback_locale().with_context(|| {
            format!(
                "create DirectWrite factory for configured font {}",
                path.display()
            )
        })?;
        let base: IDWriteFactory = env.0.cast().context("cast factory for configured face")?;
        let primary_face = create_face_from_path(&base, path)
            .with_context(|| format!("load configured font from {}", path.display()))?;
        let descriptor = describe_face(&primary_face)
            .with_context(|| format!("describe configured font {}", path.display()))?;
        Self::from_primary(
            env,
            (primary_face, descriptor),
            &[],
            crate::DEFAULT_FONT_SIZE,
            lifecycle,
            &format!("configured font {}", path.display()),
            Vec::new(),
            true,
        )
    }

    pub fn font_metrics(&self, size: f32) -> FontMetrics {
        let faces = self.session.faces.borrow();
        let Some(primary) = faces.get(PRIMARY_FACE_ID) else {
            return self.primary_metrics;
        };
        font_metrics_from_face(primary, size).unwrap_or(self.primary_metrics)
    }

    pub fn resolve<S: Into<FontStyle>>(&self, ch: char, size: f32, style: S) -> GlyphResolution {
        self.resolver.resolve(ch, size, style.into())
    }

    pub fn rasterize(&self, key: GlyphKey) -> (GlyphBitmapBounds, Vec<u8>) {
        self.rasterizer.rasterize(key)
    }

    #[cfg(test)]
    pub fn map_call_count(&self) -> u32 {
        self.resolver.map_call_count()
    }

    #[cfg(test)]
    pub fn face_count(&self) -> usize {
        self.session.faces.borrow().len()
    }

    #[cfg(test)]
    pub fn primary_family_name(&self) -> String {
        string_from_wide(&self.session.descriptor.family_name)
    }
}

impl GlyphResolver {
    #[cfg(test)]
    fn map_call_count(&self) -> u32 {
        self.map_calls.get()
    }

    fn resolve(&self, ch: char, size: f32, style: FontStyle) -> GlyphResolution {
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

impl GlyphRasterizer {
    pub fn rasterize(&self, key: GlyphKey) -> (GlyphBitmapBounds, Vec<u8>) {
        let use_recommended_mode =
            key.style == FontStyle::REGULAR && self.cjk_faces.borrow().contains(&key.face_id);
        match self.rasterize_inner(key, use_recommended_mode) {
            Ok(result) => result,
            Err(err) => {
                tracing::error!(
                    error = %err,
                    glyph = key.glyph_id.get(),
                    face = key.face_id.get(),
                    "DirectWrite rasterize failed"
                );
                (
                    GlyphBitmapBounds {
                        width: 0,
                        height: 0,
                        bearing_x: 0,
                        bearing_y: 0,
                        advance_width: 0.0,
                    },
                    Vec::new(),
                )
            }
        }
    }

    fn rasterize_inner(
        &self,
        key: GlyphKey,
        use_recommended_mode: bool,
    ) -> Result<(GlyphBitmapBounds, Vec<u8>)> {
        let px = key.size.get();
        let faces = self.faces.borrow();
        let face = faces
            .get(key.face_id)
            .ok_or_else(|| anyhow!("unknown face_id {}", key.face_id.get()))?;
        let glyph = u16::try_from(key.glyph_id.get())
            .map_err(|_| anyhow!("glyph index {} out of u16 range", key.glyph_id.get()))?;
        let advance = {
            let mut metrics = Default::default();
            unsafe {
                face.GetMetrics(&mut metrics);
            }
            if metrics.designUnitsPerEm == 0 {
                bail!("DirectWrite face reported zero designUnitsPerEm");
            }
            let scale = px / f32::from(metrics.designUnitsPerEm);
            design_advance(face, glyph)? * scale
        };

        let (rendering_mode, grid_fit_mode) = if use_recommended_mode {
            self.recommended_mode_for(face, key.face_id, key.size)
        } else {
            (
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_GRID_FIT_MODE_ENABLED,
            )
        };

        let glyph_indices = [glyph];
        let glyph_advances = [advance];
        let glyph_offsets = [DWRITE_GLYPH_OFFSET {
            advanceOffset: 0.0,
            ascenderOffset: 0.0,
        }];
        let mut glyph_run = DWRITE_GLYPH_RUN {
            fontFace: std::mem::ManuallyDrop::new(Some(face.clone())),
            fontEmSize: px,
            glyphCount: 1,
            glyphIndices: glyph_indices.as_ptr(),
            glyphAdvances: glyph_advances.as_ptr(),
            glyphOffsets: glyph_offsets.as_ptr(),
            isSideways: false.into(),
            bidiLevel: 0,
        };

        let analysis_result = unsafe {
            self.factory.CreateGlyphRunAnalysis(
                &glyph_run,
                None,
                rendering_mode,
                DWRITE_MEASURING_MODE_NATURAL,
                grid_fit_mode,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                0.0,
                0.0,
            )
        };
        drop(unsafe { std::mem::ManuallyDrop::take(&mut glyph_run.fontFace) });
        let analysis = analysis_result.context("CreateGlyphRunAnalysis")?;

        let bounds = unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1) }
            .context("GetAlphaTextureBounds")?;
        let width = (bounds.right - bounds.left).max(0) as usize;
        let height = (bounds.bottom - bounds.top).max(0) as usize;
        if width == 0 || height == 0 {
            return Ok((
                GlyphBitmapBounds {
                    width: 0,
                    height: 0,
                    bearing_x: 0,
                    bearing_y: 0,
                    advance_width: advance,
                },
                Vec::new(),
            ));
        }

        let mut pixels = vec![0u8; width * height];
        unsafe {
            analysis
                .CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &bounds, &mut pixels)
                .context("CreateAlphaTexture")?;
        }

        let bitmap_bounds = GlyphBitmapBounds {
            width,
            height,
            bearing_x: bounds.left,
            bearing_y: -bounds.bottom,
            advance_width: advance,
        };

        if use_recommended_mode {
            Ok(tight_crop_alpha(bitmap_bounds, pixels))
        } else {
            Ok((bitmap_bounds, pixels))
        }
    }

    fn recommended_mode_for(
        &self,
        face: &IDWriteFontFace,
        face_id: FaceId,
        size: FontSize,
    ) -> (DWRITE_RENDERING_MODE, DWRITE_GRID_FIT_MODE) {
        if let Some(&cached) = self.recommended_modes.borrow().get(&(face_id, size)) {
            return cached;
        }
        let mode = recommended_cjk_mode(face, size.get(), self.cjk_rendering_params.as_ref());
        self.recommended_modes
            .borrow_mut()
            .insert((face_id, size), mode);
        mode
    }
}

fn is_cjk_script(ch: char) -> bool {
    use icu_properties::{CodePointMapData, props::Script};
    !ch.is_ascii()
        && matches!(
            CodePointMapData::<Script>::new().get(ch),
            Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
        )
}

fn create_neutral_rendering_params(factory: &IDWriteFactory2) -> Result<IDWriteRenderingParams2> {
    unsafe {
        let defaults = factory
            .CreateRenderingParams()
            .context("CreateRenderingParams")?;
        factory
            .CreateCustomRenderingParams(
                1.0,
                0.0,
                0.0,
                defaults.GetClearTypeLevel(),
                defaults.GetPixelGeometry(),
                defaults.GetRenderingMode(),
                DWRITE_GRID_FIT_MODE_DEFAULT,
            )
            .context("CreateCustomRenderingParams")
    }
}

fn recommended_cjk_mode(
    face: &IDWriteFontFace,
    px: f32,
    params: Option<&IDWriteRenderingParams2>,
) -> (DWRITE_RENDERING_MODE, DWRITE_GRID_FIT_MODE) {
    const FALLBACK: (DWRITE_RENDERING_MODE, DWRITE_GRID_FIT_MODE) = (
        DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
        DWRITE_GRID_FIT_MODE_ENABLED,
    );
    let Some(params) = params else {
        return FALLBACK;
    };
    let Ok(face2) = face.cast::<IDWriteFontFace2>() else {
        return FALLBACK;
    };
    let mut rendering_mode = DWRITE_RENDERING_MODE_DEFAULT;
    let mut grid_fit_mode = DWRITE_GRID_FIT_MODE_DEFAULT;
    let ok = unsafe {
        face2
            .GetRecommendedRenderingMode(
                px,
                96.0,
                96.0,
                None,
                false,
                DWRITE_OUTLINE_THRESHOLD_ANTIALIASED,
                DWRITE_MEASURING_MODE_NATURAL,
                params,
                &mut rendering_mode,
                &mut grid_fit_mode,
            )
            .is_ok()
    };
    if !ok {
        return FALLBACK;
    }
    if rendering_mode == DWRITE_RENDERING_MODE_DEFAULT
        || rendering_mode == DWRITE_RENDERING_MODE_OUTLINE
    {
        rendering_mode = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
    }
    if grid_fit_mode == DWRITE_GRID_FIT_MODE_DEFAULT {
        grid_fit_mode = DWRITE_GRID_FIT_MODE_ENABLED;
    }
    (rendering_mode, grid_fit_mode)
}

fn tight_crop_alpha(bounds: GlyphBitmapBounds, pixels: Vec<u8>) -> (GlyphBitmapBounds, Vec<u8>) {
    let w = bounds.width;
    let h = bounds.height;
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for y in 0..h {
        let row = &pixels[y * w..(y + 1) * w];
        for (x, &alpha) in row.iter().enumerate() {
            if alpha != 0 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = y + 1;
            }
        }
    }
    if left == w {
        return (
            GlyphBitmapBounds {
                width: 0,
                height: 0,
                bearing_x: 0,
                bearing_y: 0,
                advance_width: bounds.advance_width,
            },
            Vec::new(),
        );
    }
    if left == 0 && top == 0 && right == w && bottom == h {
        return (bounds, pixels);
    }
    let width = right - left;
    let height = bottom - top;
    let mut cropped = Vec::with_capacity(width * height);
    for y in top..bottom {
        cropped.extend_from_slice(&pixels[y * w + left..y * w + right]);
    }
    (
        GlyphBitmapBounds {
            width,
            height,
            bearing_x: bounds.bearing_x + left as i32,
            bearing_y: bounds.bearing_y + (h - bottom) as i32,
            advance_width: bounds.advance_width,
        },
        cropped,
    )
}

fn open_factory_fallback_locale() -> Result<(IDWriteFactory2, IDWriteFontFallback, Vec<u16>)> {
    let factory: IDWriteFactory = unsafe {
        DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).context("create DirectWrite factory")?
    };
    let factory2: IDWriteFactory2 = factory
        .cast()
        .context("DirectWrite factory does not support IDWriteFactory2")?;
    let fallback = unsafe {
        factory2
            .GetSystemFontFallback()
            .context("GetSystemFontFallback")?
    };
    let locale = windows_user_locale().context("read Windows user locale")?;
    Ok((factory2, fallback, locale))
}

fn windows_user_locale() -> Result<Vec<u16>> {
    let mut buffer = vec![0u16; LOCALE_NAME_MAX];
    let written = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    if written <= 0 {
        bail!("GetUserDefaultLocaleName failed");
    }
    buffer.truncate(written as usize);
    if buffer.last().copied() != Some(0) {
        buffer.push(0);
    }
    Ok(buffer)
}

#[cfg(test)]
fn create_face_from_path(factory: &IDWriteFactory, path: &Path) -> Result<IDWriteFontFace> {
    if path.as_os_str().is_empty() {
        bail!("configured font path is empty");
    }

    let path_display = path.display().to_string();
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let font_file = unsafe {
        factory
            .CreateFontFileReference(windows::core::PCWSTR(wide_path.as_ptr()), None)
            .with_context(|| format!("CreateFontFileReference for {path_display}"))?
    };

    let mut is_supported = BOOL(0);
    let mut file_type = DWRITE_FONT_FILE_TYPE(0);
    let mut face_type = DWRITE_FONT_FACE_TYPE(0);
    let mut number_of_faces = 0;
    unsafe {
        font_file
            .Analyze(
                &mut is_supported,
                &mut file_type,
                Some(&mut face_type),
                &mut number_of_faces,
            )
            .with_context(|| format!("Analyze configured font {path_display}"))?;
    }
    if !is_supported.as_bool() || number_of_faces == 0 {
        bail!("configured font {path_display} is unsupported or contains no faces");
    }

    let font_files = [Some(font_file)];
    unsafe {
        factory
            .CreateFontFace(face_type, &font_files, 0, DWRITE_FONT_SIMULATIONS_NONE)
            .with_context(|| format!("CreateFontFace for configured font {path_display}"))
    }
}

fn font_metrics_from_face(face: &IDWriteFontFace, size: f32) -> Result<FontMetrics> {
    let mut metrics = Default::default();
    unsafe {
        face.GetMetrics(&mut metrics);
    }
    if metrics.designUnitsPerEm == 0 {
        bail!("DirectWrite face reported zero designUnitsPerEm");
    }
    let scale = size / f32::from(metrics.designUnitsPerEm);
    let glyph = glyph_index_on_face(face, 'M')?;
    let advance = design_advance(face, glyph)?;
    // Keep an integer pixel grid without systematically widening every cell.
    let cell_width = (advance * scale).round().max(1.0);
    let ascent = f32::from(metrics.ascent) * scale;
    let descent = f32::from(metrics.descent) * scale;
    let line_gap = f32::from(metrics.lineGap) * scale;
    let line_height = (ascent + descent + line_gap).ceil();
    if cell_width <= 0.0 || line_height <= 0.0 || ascent <= 0.0 {
        bail!(
            "DirectWrite primary metrics non-positive: cell_width={cell_width}, line_height={line_height}, ascent={ascent}"
        );
    }
    FontMetrics::new(cell_width, line_height, ascent.ceil(), descent, line_gap)
        .ok_or_else(|| anyhow!("DirectWrite primary metrics contained invalid dimensions"))
}

fn system_font_collection(factory: &IDWriteFactory2) -> Result<IDWriteFontCollection> {
    let base: IDWriteFactory = factory.cast()?;
    let mut collection: Option<IDWriteFontCollection> = None;
    unsafe {
        base.GetSystemFontCollection(&mut collection, false)
            .context("GetSystemFontCollection")?;
    }
    collection.ok_or_else(|| anyhow!("system font collection was null"))
}

fn select_system_primary(
    factory: &IDWriteFactory2,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    select_first_usable_system_primary(factory, true)
}

fn select_first_usable_system_primary(
    factory: &IDWriteFactory2,
    require_monospaced: bool,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    let collection = system_font_collection(factory)?;
    let family_count = unsafe { collection.GetFontFamilyCount() };
    let mut selected: Option<(IDWriteFontFace, PrimaryDescriptor)> = None;

    for family_index in 0..family_count {
        let family = unsafe { collection.GetFontFamily(family_index) }
            .with_context(|| format!("GetFontFamily({family_index})"))?;
        let font = match unsafe {
            family.GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
        } {
            Ok(font) => font,
            Err(_) => continue,
        };
        if unsafe { font.IsSymbolFont() }.as_bool() {
            continue;
        }
        let face = match unsafe { font.CreateFontFace() } {
            Ok(face) => face,
            Err(_) => continue,
        };
        if require_monospaced {
            let face1: IDWriteFontFace1 = match face.cast() {
                Ok(face1) => face1,
                Err(_) => continue,
            };
            if !unsafe { face1.IsMonospacedFont() }.as_bool() {
                continue;
            }
        }
        if !matches!(glyph_index_on_face(&face, 'M'), Ok(glyph) if glyph != 0) {
            continue;
        }
        let family_name = match localized_family_name_from_family(&family) {
            Ok(name) => name,
            Err(_) => continue,
        };
        let descriptor = PrimaryDescriptor {
            family_name,
            weight: unsafe { font.GetWeight() },
            style: unsafe { font.GetStyle() },
            stretch: unsafe { font.GetStretch() },
        };
        selected = Some((face, descriptor));
        break;
    }

    drop(collection);
    selected.ok_or_else(|| {
        if require_monospaced {
            anyhow!("no usable system monospace face")
        } else {
            anyhow!("no usable system UI face")
        }
    })
}

fn register_configured_fallbacks(
    factory: &IDWriteFactory2,
    faces: &mut NativeFaceRegistry,
    fallback_families: &[String],
    warnings: &mut Vec<String>,
) -> Vec<FaceId> {
    let mut ids = Vec::new();
    for family in fallback_families {
        let face = match select_fallback_family(factory, family) {
            Ok(face) => face,
            Err(error) => {
                tracing::warn!(family, %error, "configured fallback font family unavailable; skipping");
                warnings.push(format!(
                    "configured fallback font family `{family}` unavailable; skipping: {error}"
                ));
                continue;
            }
        };
        match faces.register(face) {
            Ok(face_id) if face_id != PRIMARY_FACE_ID && !ids.contains(&face_id) => {
                ids.push(face_id);
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(family, %error, "failed to register configured fallback font family; skipping");
                warnings.push(format!(
                    "configured fallback font family `{family}` could not be registered; skipping: {error}"
                ));
            }
        }
    }
    ids
}

fn select_fallback_family(factory: &IDWriteFactory2, requested: &str) -> Result<IDWriteFontFace> {
    let collection = system_font_collection(factory)?;
    let wide = requested
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut family_index = 0;
    let mut exists = BOOL::default();
    unsafe {
        collection
            .FindFamilyName(
                windows::core::PCWSTR(wide.as_ptr()),
                &mut family_index,
                &mut exists,
            )
            .context("FindFamilyName")?;
    }
    if !exists.as_bool() {
        bail!("font family `{requested}` was not found");
    }
    let family = unsafe { collection.GetFontFamily(family_index) }?;
    let font = unsafe {
        family.GetFirstMatchingFont(
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        )
    }?;
    unsafe { font.CreateFontFace() }.context("CreateFontFace")
}

fn select_family_primary(
    factory: &IDWriteFactory2,
    requested: &str,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    select_family_primary_inner(factory, requested, true)
}

fn select_family_primary_inner(
    factory: &IDWriteFactory2,
    requested: &str,
    require_monospaced: bool,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    let collection = system_font_collection(factory)?;
    let wide = requested
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut family_index = 0;
    let mut exists = BOOL::default();
    unsafe {
        collection
            .FindFamilyName(
                windows::core::PCWSTR(wide.as_ptr()),
                &mut family_index,
                &mut exists,
            )
            .context("FindFamilyName")?;
    }
    if !exists.as_bool() {
        bail!("font family `{requested}` was not found");
    }
    let family = unsafe { collection.GetFontFamily(family_index) }?;
    let font = unsafe {
        family.GetFirstMatchingFont(
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        )
    }?;
    if unsafe { font.IsSymbolFont() }.as_bool() {
        bail!("font family `{requested}` is a symbol font");
    }
    let face = unsafe { font.CreateFontFace() }?;
    if require_monospaced {
        let face1: IDWriteFontFace1 = face
            .cast()
            .context("configured font does not expose IDWriteFontFace1")?;
        if !unsafe { face1.IsMonospacedFont() }.as_bool() {
            bail!("font family `{requested}` is not monospaced");
        }
    }
    if glyph_index_on_face(&face, 'M')? == 0 {
        bail!("font family `{requested}` has no Latin primary glyph");
    }
    let descriptor = PrimaryDescriptor {
        family_name: localized_family_name_from_family(&family)?,
        weight: unsafe { font.GetWeight() },
        style: unsafe { font.GetStyle() },
        stretch: unsafe { font.GetStretch() },
    };
    Ok((face, descriptor))
}

fn select_system_ui_primary(
    factory: &IDWriteFactory2,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    const CANDIDATES: &[&str] = &["Segoe UI", "Segoe UI Variable Text"];
    for &candidate in CANDIDATES {
        if let Ok(primary) = select_family_primary_inner(factory, candidate, false) {
            return Ok(primary);
        }
    }
    select_first_usable_system_primary(factory, false)
}

#[cfg(test)]
fn describe_face(face: &IDWriteFontFace) -> Result<PrimaryDescriptor> {
    let face3: IDWriteFontFace3 = face
        .cast()
        .context("DirectWrite face does not support IDWriteFontFace3 metadata")?;
    let names = unsafe { face3.GetFamilyNames() }.context("GetFamilyNames")?;
    let family_name = localized_string(&names).context("read primary family name")?;
    Ok(PrimaryDescriptor {
        family_name,
        weight: unsafe { face3.GetWeight() },
        style: unsafe { face3.GetStyle() },
        stretch: unsafe { face3.GetStretch() },
    })
}

fn localized_family_name_from_family(
    family: &windows::Win32::Graphics::DirectWrite::IDWriteFontFamily,
) -> Result<Vec<u16>> {
    let names = unsafe { family.GetFamilyNames() }.context("GetFamilyNames")?;
    localized_string(&names)
}

fn localized_string(names: &IDWriteLocalizedStrings) -> Result<Vec<u16>> {
    let count = unsafe { names.GetCount() };
    if count == 0 {
        bail!("localized string list is empty");
    }
    let index = 0u32;
    let length = unsafe { names.GetStringLength(index) }.context("GetStringLength")?;
    let mut buffer = vec![0u16; length as usize + 1];
    unsafe {
        names.GetString(index, &mut buffer).context("GetString")?;
    }
    if buffer.last().copied() != Some(0) {
        buffer.push(0);
    }
    Ok(buffer)
}

fn glyph_index_on_face(face: &IDWriteFontFace, ch: char) -> Result<u16> {
    let codepoints = [u32::from(ch)];
    let mut glyphs = [0u16; 1];
    unsafe {
        face.GetGlyphIndices(codepoints.as_ptr(), 1, glyphs.as_mut_ptr())
            .context("GetGlyphIndices")?;
    }
    Ok(glyphs[0])
}

fn design_advance(face: &IDWriteFontFace, glyph: u16) -> Result<f32> {
    let glyphs = [glyph];
    let mut metrics = [DWRITE_GLYPH_METRICS::default(); 1];
    unsafe {
        face.GetDesignGlyphMetrics(glyphs.as_ptr(), 1, metrics.as_mut_ptr(), false)
            .context("GetDesignGlyphMetrics")?;
    }
    Ok(metrics[0].advanceWidth as f32)
}

fn face_fingerprint(face: &IDWriteFontFace) -> Result<FaceFingerprint> {
    let mut number_of_files = 0u32;
    unsafe {
        face.GetFiles(&mut number_of_files, None)
            .context("GetFiles count")?;
    }
    if number_of_files == 0 {
        bail!("DirectWrite face reported zero font files");
    }
    let mut files: Vec<Option<IDWriteFontFile>> = vec![None; number_of_files as usize];
    unsafe {
        face.GetFiles(&mut number_of_files, Some(files.as_mut_ptr()))
            .context("GetFiles")?;
    }
    let mut reference_key = Vec::new();
    for file in files.into_iter().flatten() {
        let mut key_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut key_size = 0u32;
        unsafe {
            file.GetReferenceKey(&mut key_ptr as *mut *mut std::ffi::c_void, &mut key_size)
                .context("GetReferenceKey")?;
        }
        if !key_ptr.is_null() && key_size > 0 {
            let bytes =
                unsafe { std::slice::from_raw_parts(key_ptr as *const u8, key_size as usize) };
            reference_key.extend_from_slice(bytes);
        }
        reference_key.push(0xff);
    }
    let face_index = unsafe { face.GetIndex() };
    let simulations = unsafe { face.GetSimulations() };
    Ok(FaceFingerprint {
        reference_key,
        face_index,
        simulations: simulations.0 as u32,
    })
}

fn select_italic_family_face(
    factory: &IDWriteFactory2,
    family_name: &[u16],
    weight: DWRITE_FONT_WEIGHT,
    stretch: DWRITE_FONT_STRETCH,
) -> Option<IDWriteFontFace> {
    let collection = system_font_collection(factory).ok()?;
    let mut family_index = 0u32;
    let mut exists = BOOL::default();
    unsafe {
        collection
            .FindFamilyName(
                windows::core::PCWSTR(family_name.as_ptr()),
                &mut family_index,
                &mut exists,
            )
            .ok()?;
    }
    if !exists.as_bool() {
        return None;
    }
    let family = unsafe { collection.GetFontFamily(family_index) }.ok()?;
    let font =
        unsafe { family.GetFirstMatchingFont(weight, stretch, DWRITE_FONT_STYLE_ITALIC) }.ok()?;
    let style = unsafe { font.GetStyle() };
    let simulations = unsafe { font.GetSimulations() };
    let is_italic = style == DWRITE_FONT_STYLE_ITALIC
        || style == DWRITE_FONT_STYLE_OBLIQUE
        || (simulations.0 & DWRITE_FONT_SIMULATIONS_OBLIQUE.0) != 0;
    if !is_italic {
        return None;
    }
    unsafe { font.CreateFontFace() }.ok()
}

fn create_oblique_face(
    factory: &IDWriteFactory2,
    face: &IDWriteFontFace,
) -> Result<IDWriteFontFace> {
    let base: IDWriteFactory = factory.cast().context("cast factory for oblique face")?;
    let mut number_of_files = 0u32;
    unsafe {
        face.GetFiles(&mut number_of_files, None)
            .context("GetFiles count for oblique face")?;
    }
    if number_of_files == 0 {
        bail!("DirectWrite face reported zero font files");
    }
    let mut files: Vec<Option<IDWriteFontFile>> = vec![None; number_of_files as usize];
    unsafe {
        face.GetFiles(&mut number_of_files, Some(files.as_mut_ptr()))
            .context("GetFiles for oblique face")?;
    }
    let face_type = unsafe { face.GetType() };
    let face_index = unsafe { face.GetIndex() };
    let simulations = unsafe { face.GetSimulations() } | DWRITE_FONT_SIMULATIONS_OBLIQUE;
    unsafe { base.CreateFontFace(face_type, &files, face_index, simulations) }
        .context("CreateFontFace oblique")
}

fn string_from_wide(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

#[cfg(test)]
mod tests;
