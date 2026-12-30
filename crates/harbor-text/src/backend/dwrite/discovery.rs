#[cfg(test)]
use std::{os::windows::ffi::OsStrExt, path::Path};

use anyhow::{Context as _, Result, anyhow, bail};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFactory2,
    IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace1, IDWriteFontFallback,
    IDWriteLocalizedStrings,
};
#[cfg(test)]
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_FACE_TYPE, DWRITE_FONT_FILE_TYPE, DWRITE_FONT_SIMULATIONS_NONE, IDWriteFontFace3,
};
use windows::core::{BOOL, Interface};

use super::registry::{NativeFaceRegistry, PRIMARY_FACE_ID, PrimaryDescriptor};
use super::resolver::{design_advance, glyph_index_on_face};
use crate::contracts::FaceId;
use crate::metrics::FontMetrics;

const LOCALE_NAME_MAX: usize = 85;

pub(super) fn open_factory_fallback_locale()
-> Result<(IDWriteFactory2, IDWriteFontFallback, Vec<u16>)> {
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

pub(super) fn windows_user_locale() -> Result<Vec<u16>> {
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
pub(super) fn create_face_from_path(
    factory: &IDWriteFactory,
    path: &Path,
) -> Result<IDWriteFontFace> {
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

pub(super) fn font_metrics_from_face(face: &IDWriteFontFace, size: f32) -> Result<FontMetrics> {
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

pub(super) fn system_font_collection(factory: &IDWriteFactory2) -> Result<IDWriteFontCollection> {
    let base: IDWriteFactory = factory.cast()?;
    let mut collection: Option<IDWriteFontCollection> = None;
    unsafe {
        base.GetSystemFontCollection(&mut collection, false)
            .context("GetSystemFontCollection")?;
    }
    collection.ok_or_else(|| anyhow!("system font collection was null"))
}

pub(super) fn select_system_primary(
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

pub(super) fn register_configured_fallbacks(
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

pub(super) fn select_family_primary(
    factory: &IDWriteFactory2,
    requested: &str,
) -> Result<(IDWriteFontFace, PrimaryDescriptor)> {
    select_family_primary_inner(factory, requested, true)
}

pub(super) fn select_family_primary_inner(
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

pub(super) fn select_system_ui_primary(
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
pub(super) fn describe_face(face: &IDWriteFontFace) -> Result<PrimaryDescriptor> {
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

pub(super) fn localized_string(names: &IDWriteLocalizedStrings) -> Result<Vec<u16>> {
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

pub(super) fn string_from_wide(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}
