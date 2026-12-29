//! Bounded temporary PNG storage for clipboard image path injection.
//!
//! Files live in Harbor's isolated `clipboard-images` directory protected by a
//! current-user-only DACL on Windows. Error messages intentionally omit image
//! bytes and user file paths to avoid leaking clipboard data into logs.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};

use crate::temp_store::{TempStoreError, TempStoreSpec, cleanup_expired_files, write_managed_file};

/// Maximum accepted raw RGBA8 byte length (`128 MiB`).
pub(crate) const MAX_RAW_RGBA_BYTES: usize = 128 * 1024 * 1024;
/// Maximum accepted encoded PNG byte length (`32 MiB`).
pub(crate) const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
/// Maximum retained PNG files in the temporary directory.
pub(crate) const MAX_FILES: usize = 50;
/// Maximum cumulative byte size of retained PNG files (`128 MiB`).
pub(crate) const MAX_DIR_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum age of retained PNG files before automatic TTL cleanup (`24 hours`).
pub(crate) const FILE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const FILE_PREFIX: &str = "harbor-clip-";
const FILE_SUFFIX: &str = ".png";

#[derive(Clone, Copy, Debug)]
struct StoreLimits {
    max_raw_rgba_bytes: usize,
    max_png_bytes: usize,
    max_files: usize,
    max_dir_bytes: u64,
    file_ttl: Duration,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self {
            max_raw_rgba_bytes: MAX_RAW_RGBA_BYTES,
            max_png_bytes: MAX_PNG_BYTES,
            max_files: MAX_FILES,
            max_dir_bytes: MAX_DIR_BYTES,
            file_ttl: FILE_TTL,
        }
    }
}

/// Content-free and path-free errors returned by the clipboard image store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClipboardImageError {
    InvalidDimensions,
    ImageTooLarge,
    EncodedTooLarge,
    EncodeFailed,
    InsecureDirectory,
    IoFailed,
}

impl fmt::Display for ClipboardImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions => f.write_str("clipboard image dimensions are invalid"),
            Self::ImageTooLarge => {
                f.write_str("clipboard image exceeds the 128 MiB raw size limit")
            }
            Self::EncodedTooLarge => f.write_str("encoded PNG exceeds the 32 MiB per-image limit"),
            Self::EncodeFailed => f.write_str("could not encode clipboard image as PNG"),
            Self::InsecureDirectory => {
                f.write_str("clipboard image temporary directory failed security checks")
            }
            Self::IoFailed => f.write_str("could not write clipboard image temporary file"),
        }
    }
}

impl std::error::Error for ClipboardImageError {}

/// Removes `harbor-clip-*.png` files older than `FILE_TTL` without failing on missing directories.
pub(crate) fn cleanup_expired_images(dir: &Path, now: SystemTime) {
    let _ = cleanup_expired_files(dir, now, FILE_PREFIX, FILE_SUFFIX, FILE_TTL);
}

/// Validates, encodes, evicts stale/oldest entries, and writes a clipboard RGBA buffer as PNG.
pub(crate) fn save_rgba_png(
    dir: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
    now: SystemTime,
) -> Result<PathBuf, ClipboardImageError> {
    save_rgba_png_with_limits(dir, width, height, rgba, now, StoreLimits::default())
}

fn save_rgba_png_with_limits(
    dir: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
    now: SystemTime,
    limits: StoreLimits,
) -> Result<PathBuf, ClipboardImageError> {
    if width == 0 || height == 0 {
        return Err(ClipboardImageError::InvalidDimensions);
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(ClipboardImageError::ImageTooLarge)?;
    if expected != rgba.len() {
        return Err(ClipboardImageError::InvalidDimensions);
    }
    if expected > limits.max_raw_rgba_bytes {
        return Err(ClipboardImageError::ImageTooLarge);
    }

    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, width, height, ColorType::Rgba8.into())
        .map_err(|_| ClipboardImageError::EncodeFailed)?;
    if png.len() > limits.max_png_bytes {
        return Err(ClipboardImageError::EncodedTooLarge);
    }

    let spec = TempStoreSpec {
        prefix: FILE_PREFIX,
        suffix: FILE_SUFFIX,
        max_files: limits.max_files,
        max_dir_bytes: limits.max_dir_bytes,
        file_ttl: limits.file_ttl,
    };
    write_managed_file(dir, &png, now, &spec).map_err(|err| match err {
        TempStoreError::InsecureDirectory => ClipboardImageError::InsecureDirectory,
        TempStoreError::IoFailed => ClipboardImageError::IoFailed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_store::{ensure_owner_only_dir, is_managed_name};

    fn is_managed_image_name(path: &Path) -> bool {
        is_managed_name(path, FILE_PREFIX, FILE_SUFFIX)
    }
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    fn rgba_pixel_block(width: u32, height: u32, seed: u8) -> Vec<u8> {
        let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = seed.wrapping_add((i % 251) as u8);
        }
        out
    }

    #[test]
    fn saves_valid_lossless_png_with_unique_managed_names() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        let now = SystemTime::now();
        let rgba = rgba_pixel_block(4, 3, 17);

        let p1 = save_rgba_png(&dir, 4, 3, &rgba, now).unwrap();
        let p2 = save_rgba_png(&dir, 4, 3, &rgba, now).unwrap();
        assert_ne!(p1, p2);
        assert!(is_managed_image_name(&p1));
        assert!(p1.exists());

        let decoded = image::load_from_memory(&fs::read(&p1).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (4, 3));
        assert_eq!(decoded.as_raw(), &rgba);
    }

    #[test]
    fn rejects_invalid_dimensions_and_size_caps_without_leaking_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secret-sentinel-dir");
        let now = SystemTime::now();

        assert_eq!(
            save_rgba_png(&dir, 0, 4, &[], now),
            Err(ClipboardImageError::InvalidDimensions)
        );
        assert_eq!(
            save_rgba_png(&dir, 2, 2, &[0; 4], now),
            Err(ClipboardImageError::InvalidDimensions)
        );

        let raw_cap = StoreLimits {
            max_raw_rgba_bytes: 16,
            ..StoreLimits::default()
        };
        let err = save_rgba_png_with_limits(&dir, 4, 2, &[0u8; 32], now, raw_cap).unwrap_err();
        assert_eq!(err, ClipboardImageError::ImageTooLarge);
        assert!(!err.to_string().contains("secret-sentinel-dir"));

        let png_cap = StoreLimits {
            max_png_bytes: 8,
            ..StoreLimits::default()
        };
        let err = save_rgba_png_with_limits(&dir, 4, 4, &rgba_pixel_block(4, 4, 3), now, png_cap)
            .unwrap_err();
        assert_eq!(err, ClipboardImageError::EncodedTooLarge);
        assert!(!err.to_string().contains("secret-sentinel-dir"));
        assert!(!dir.exists());
    }

    #[test]
    fn evicts_oldest_files_fifo_by_count_and_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        ensure_owner_only_dir(&dir).unwrap();
        let now = SystemTime::now();

        let limits_count = StoreLimits {
            max_files: 3,
            max_dir_bytes: 1024 * 1024,
            ..StoreLimits::default()
        };
        let mut created = Vec::new();
        for step in 0..4u64 {
            let ts = now - Duration::from_secs((10 - step) * 10);
            let p = save_rgba_png_with_limits(
                &dir,
                2,
                2,
                &rgba_pixel_block(2, 2, step as u8),
                ts,
                limits_count,
            )
            .unwrap();
            // Ensure mtime matches insertion order deterministically.
            let file = OpenOptions::new().write(true).open(&p).unwrap();
            file.set_modified(ts).unwrap();
            created.push(p);
        }
        assert!(!created[0].exists(), "oldest file should be evicted");
        assert!(created[1].exists());
        assert!(created[2].exists());
        assert!(created[3].exists());

        // Trigger byte-quota eviction with a tiny max_dir_bytes cap.
        let one_size = fs::metadata(&created[3]).unwrap().len();
        let limits_bytes = StoreLimits {
            max_files: 50,
            max_dir_bytes: one_size.saturating_mul(2),
            ..StoreLimits::default()
        };
        let latest =
            save_rgba_png_with_limits(&dir, 2, 2, &rgba_pixel_block(2, 2, 99), now, limits_bytes)
                .unwrap();
        let remaining: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| is_managed_image_name(&e.path()))
            .collect();
        let total: u64 = remaining.iter().map(|e| e.metadata().unwrap().len()).sum();
        assert!(total <= limits_bytes.max_dir_bytes);
        assert!(latest.exists());
    }

    #[test]
    fn cleanup_removes_expired_files_and_keeps_recent_and_unmanaged() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();

        let expired = dir.join("harbor-clip-1000-0000000000000001.png");
        let recent = dir.join("harbor-clip-2000-0000000000000002.png");
        let unmanaged = dir.join("keep.txt");
        for (path, age) in [
            (&expired, FILE_TTL + Duration::from_secs(60)),
            (&recent, Duration::from_secs(60)),
            (&unmanaged, FILE_TTL + Duration::from_secs(60)),
        ] {
            let mut file = fs::File::create(path).unwrap();
            file.write_all(b"x").unwrap();
            file.set_modified(now - age).unwrap();
        }

        cleanup_expired_images(&dir, now);
        assert!(!expired.exists());
        assert!(recent.exists());
        assert!(unmanaged.exists());
    }
}
