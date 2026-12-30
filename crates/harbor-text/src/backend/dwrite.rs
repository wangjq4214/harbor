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

#[cfg(test)]
use std::path::Path;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use anyhow::{Context as _, Result};
use hashbrown::{HashMap, HashSet};
#[cfg(test)]
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory2, IDWriteFontFace, IDWriteFontFallback,
};
#[cfg(test)]
use windows::core::Interface;

mod discovery;
mod rasterizer;
mod registry;
mod resolver;
mod sequence;

#[cfg(test)]
use discovery::{
    create_face_from_path, describe_face, open_factory_fallback_locale, windows_user_locale,
};
use discovery::{
    font_metrics_from_face, localized_string, register_configured_fallbacks, select_family_primary,
    select_family_primary_inner, select_system_primary, select_system_ui_primary, string_from_wide,
};
use rasterizer::{GlyphRasterizer, create_neutral_rendering_params};
#[cfg(test)]
use rasterizer::{is_cjk_script, tight_crop_alpha};
#[cfg(test)]
use registry::{FallbackTextSource, face_fingerprint};
use registry::{NativeFaceRegistry, PRIMARY_FACE_ID, PrimaryDescriptor};
use resolver::GlyphResolver;
#[cfg(test)]
use resolver::{design_advance, glyph_index_on_face};

use crate::atlas::GlyphBitmapBounds;
use crate::contracts::{FaceId, FontStyle, GlyphKey, GlyphResolution};
use crate::lifecycle::FontLifecycleSink;
use crate::metrics::FontMetrics;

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
        let env = discovery::open_factory_fallback_locale()?;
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
        let env = discovery::open_factory_fallback_locale()?;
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

#[cfg(test)]
mod tests;
