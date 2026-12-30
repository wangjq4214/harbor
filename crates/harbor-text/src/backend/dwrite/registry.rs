use anyhow::{Context as _, Result, bail};
use hashbrown::HashMap;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_SIMULATIONS_OBLIQUE, DWRITE_FONT_STRETCH, DWRITE_FONT_STYLE,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_OBLIQUE, DWRITE_FONT_WEIGHT,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, IDWriteFactory, IDWriteFactory2, IDWriteFontFace,
    IDWriteFontFile, IDWriteNumberSubstitution, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Impl,
};
use windows::core::{BOOL, Interface, implement};

use super::discovery::system_font_collection;
use crate::contracts::FaceId;

pub(super) const PRIMARY_FACE_ID: FaceId = FaceId::PRIMARY;

/// Primary family and style metadata for DirectWrite fallback mapping.
#[derive(Clone)]
pub(super) struct PrimaryDescriptor {
    pub(super) family_name: Vec<u16>,
    pub(super) weight: DWRITE_FONT_WEIGHT,
    pub(super) style: DWRITE_FONT_STYLE,
    pub(super) stretch: DWRITE_FONT_STRETCH,
}

/// Fingerprint for deduplicating native faces across fallback mappings.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct FaceFingerprint {
    pub(super) reference_key: Vec<u8>,
    pub(super) face_index: u32,
    pub(super) simulations: u32,
}

/// Session-local stable identity and ownership of native faces used for rendering.
pub(super) struct NativeFaceRegistry {
    faces: HashMap<FaceId, IDWriteFontFace>,
    fingerprints: HashMap<FaceFingerprint, FaceId>,
}

impl NativeFaceRegistry {
    pub(super) fn with_primary(face: IDWriteFontFace) -> Result<Self> {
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

    pub(super) fn register(&mut self, face: IDWriteFontFace) -> Result<FaceId> {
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

    pub(super) fn get(&self, face_id: FaceId) -> Option<&IDWriteFontFace> {
        self.faces.get(&face_id)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.faces.len()
    }
}

/// Minimal COM text-analysis source for one Unicode scalar.
#[implement(IDWriteTextAnalysisSource)]
pub(super) struct FallbackTextSource {
    text: Vec<u16>,
    locale: Vec<u16>,
}

impl FallbackTextSource {
    pub(super) fn new(ch: char, locale: &[u16]) -> Self {
        let mut text = vec![0u16; ch.len_utf16()];
        ch.encode_utf16(&mut text);
        Self {
            text,
            locale: locale.to_vec(),
        }
    }

    #[cfg(test)]
    pub(super) fn utf16_len(&self) -> u32 {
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

pub(super) fn face_fingerprint(face: &IDWriteFontFace) -> Result<FaceFingerprint> {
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

pub(super) fn select_italic_family_face(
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

pub(super) fn create_oblique_face(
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
