use std::{cell::RefCell, rc::Rc};

use anyhow::{Context as _, Result, anyhow, bail};
use hashbrown::{HashMap, HashSet};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE, DWRITE_GRID_FIT_MODE_DEFAULT,
    DWRITE_GRID_FIT_MODE_ENABLED, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_OUTLINE_THRESHOLD_ANTIALIASED, DWRITE_RENDERING_MODE, DWRITE_RENDERING_MODE_DEFAULT,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_RENDERING_MODE_OUTLINE,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, IDWriteFactory2,
    IDWriteFontFace, IDWriteFontFace2, IDWriteRenderingParams2,
};
use windows::core::Interface;

use super::registry::NativeFaceRegistry;
use super::resolver::design_advance;
use crate::atlas::GlyphBitmapBounds;
use crate::contracts::{FaceId, FontSize, FontStyle, GlyphKey};

/// Glyph bitmap rasterization using the session's factory and face registry.
pub(super) struct GlyphRasterizer {
    pub(super) factory: IDWriteFactory2,
    pub(super) faces: Rc<RefCell<NativeFaceRegistry>>,
    /// Neutral linear rendering params matching Direct2D's CJK grayscale path.
    pub(super) cjk_rendering_params: Option<IDWriteRenderingParams2>,
    pub(super) cjk_faces: Rc<RefCell<HashSet<FaceId>>>,
    pub(super) recommended_modes:
        RefCell<HashMap<(FaceId, FontSize), (DWRITE_RENDERING_MODE, DWRITE_GRID_FIT_MODE)>>,
}

impl GlyphRasterizer {
    pub(super) fn rasterize(&self, key: GlyphKey) -> (GlyphBitmapBounds, Vec<u8>) {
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

    pub(super) fn rasterize_inner(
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

pub(super) fn is_cjk_script(ch: char) -> bool {
    use icu_properties::{CodePointMapData, props::Script};
    !ch.is_ascii()
        && matches!(
            CodePointMapData::<Script>::new().get(ch),
            Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
        )
}

pub(super) fn create_neutral_rendering_params(
    factory: &IDWriteFactory2,
) -> Result<IDWriteRenderingParams2> {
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

pub(super) fn tight_crop_alpha(
    bounds: GlyphBitmapBounds,
    pixels: Vec<u8>,
) -> (GlyphBitmapBounds, Vec<u8>) {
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
