//! Bounded temporary PNG storage for clipboard image path injection.
//!
//! Files live in Harbor's isolated `clipboard-images` directory protected by a
//! current-user-only DACL on Windows. Error messages intentionally omit image
//! bytes and user file paths to avoid leaking clipboard data into logs.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};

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
const MAX_WRITE_ATTEMPTS: usize = 16;

static NAME_COUNTER: AtomicU64 = AtomicU64::new(1);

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
    let _ = cleanup_expired_images_with(dir, now, FILE_TTL);
}

fn cleanup_expired_images_with(dir: &Path, now: SystemTime, ttl: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_image_name(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > ttl) && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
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

    ensure_owner_only_dir(dir)?;
    let _ = cleanup_expired_images_with(dir, now, limits.file_ttl);
    evict_for_quota(
        dir,
        png.len() as u64,
        limits.max_files,
        limits.max_dir_bytes,
    );

    let unix_ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for _ in 0..MAX_WRITE_ATTEMPTS {
        let rand = next_random_suffix();
        let path = dir.join(format!("{FILE_PREFIX}{unix_ms}-{rand:016x}{FILE_SUFFIX}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if file.write_all(&png).is_err() || file.sync_all().is_err() {
                    let _ = fs::remove_file(&path);
                    return Err(ClipboardImageError::IoFailed);
                }
                return Ok(to_long_path(path));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ClipboardImageError::IoFailed),
        }
    }
    Err(ClipboardImageError::IoFailed)
}

fn is_managed_image_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with(FILE_PREFIX) && name.ends_with(FILE_SUFFIX))
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn evict_for_quota(dir: &Path, incoming_bytes: u64, max_files: usize, max_dir_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, String, PathBuf, u64)> = Vec::new();
    let mut total_bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_image_name(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        total_bytes = total_bytes.saturating_add(size);
        files.push((modified, name, path, size));
    }

    // Oldest-first FIFO ordering with filename tie-breaker.
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut remaining_count = files.len();
    for (_, _, path, size) in files {
        let count_ok = max_files > 0 && remaining_count < max_files;
        let bytes_ok = total_bytes.saturating_add(incoming_bytes) <= max_dir_bytes;
        if count_ok && bytes_ok {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining_count = remaining_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

fn next_random_suffix() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u64(NAME_COUNTER.fetch_add(1, Ordering::Relaxed));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    hasher.write_u128(nanos);
    hasher.finish()
}

pub(crate) fn ensure_owner_only_dir(dir: &Path) -> Result<(), ClipboardImageError> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            return Err(ClipboardImageError::InsecureDirectory);
        }
    } else {
        fs::create_dir_all(dir).map_err(|_| ClipboardImageError::IoFailed)?;
        let meta = fs::symlink_metadata(dir).map_err(|_| ClipboardImageError::IoFailed)?;
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            return Err(ClipboardImageError::InsecureDirectory);
        }
    }
    apply_owner_only_dir_dacl(dir)
}

#[cfg(windows)]
fn apply_owner_only_dir_dacl(dir: &Path) -> Result<(), ClipboardImageError> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, SetFileSecurityW, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::PCWSTR;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    struct LocalPtr(*mut c_void);
    impl Drop for LocalPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
            }
        }
    }

    const SDDL_REVISION_1: u32 = 1;

    // Query current process owner SID string.
    let owner_sid = unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|_| ClipboardImageError::InsecureDirectory)?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return Err(ClipboardImageError::InsecureDirectory);
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        ok.map_err(|_| ClipboardImageError::InsecureDirectory)?;
        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut sid_str_ptr: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid.0, &mut sid_str_ptr) == 0
            || sid_str_ptr.is_null()
        {
            return Err(ClipboardImageError::InsecureDirectory);
        }
        let _sid_guard = LocalPtr(sid_str_ptr.cast::<c_void>());
        let mut len = 0usize;
        while *sid_str_ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(sid_str_ptr, len))
    };

    if !owner_sid.starts_with("S-1-")
        || !owner_sid
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
    {
        return Err(ClipboardImageError::InsecureDirectory);
    }

    // Inherit full access to owner on both the directory and files created inside it.
    let sddl = format!("D:P(A;OICI;FA;;;{owner_sid})");
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let path_wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut sd_ptr: *mut c_void = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd_ptr,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || sd_ptr.is_null() {
        return Err(ClipboardImageError::InsecureDirectory);
    }
    let _sd_guard = LocalPtr(sd_ptr);

    unsafe {
        SetFileSecurityW(
            PCWSTR(path_wide.as_ptr()),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR(sd_ptr),
        )
        .ok()
        .map_err(|_| ClipboardImageError::InsecureDirectory)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn to_long_path(path: PathBuf) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let needed = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), None) };
    if needed == 0 {
        return path;
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf)) };
    if written == 0 || (written as usize) > buf.len() {
        return path;
    }
    PathBuf::from(std::ffi::OsString::from_wide(&buf[..written as usize]))
}

#[cfg(not(windows))]
pub(crate) fn to_long_path(path: PathBuf) -> PathBuf {
    path
}

#[cfg(not(windows))]
fn apply_owner_only_dir_dacl(dir: &Path) -> Result<(), ClipboardImageError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| ClipboardImageError::InsecureDirectory)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn to_long_path_preserves_existing_file_and_expands_windows_short_names() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("long-file-name-check.png");
        fs::write(&file, b"ok").unwrap();
        let expanded = to_long_path(file.clone());
        assert!(expanded.exists());
        assert_eq!(expanded.file_name(), file.file_name());
        #[cfg(windows)]
        {
            let text = expanded.to_string_lossy();
            assert!(
                !text.contains("ADMINI~1"),
                "expected expanded long path without 8.3 short segment, got {text}"
            );
        }
    }
}
