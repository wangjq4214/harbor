//! Shared DACL-protected bounded temporary file storage.
//!
//! Used by clipboard image path injection and external editor output snapshots.
//! On Windows, directories are protected with a current-user-only protected DACL
//! and returned paths are normalized away from 8.3 short names.

use std::collections::hash_map::RandomState;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_WRITE_ATTEMPTS: usize = 16;

static NAME_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Retention and naming policy for a managed temporary file directory.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TempStoreSpec<'a> {
    pub(crate) prefix: &'a str,
    pub(crate) suffix: &'a str,
    pub(crate) max_files: usize,
    pub(crate) max_dir_bytes: u64,
    pub(crate) file_ttl: Duration,
}

/// Content-free and path-free errors returned by managed temporary storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TempStoreError {
    InsecureDirectory,
    IoFailed,
}

/// Returns `true` if `path`'s filename matches `<prefix>*<suffix>`.
pub(crate) fn is_managed_name(path: &Path, prefix: &str, suffix: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
}

/// Returns `true` if `meta` describes a reparse point (Windows) or symlink (Unix).
pub(crate) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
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

struct ManagedFileEntry {
    modified: SystemTime,
    name: String,
    path: PathBuf,
    size: u64,
}

fn collect_managed_files(dir: &Path, prefix: &str, suffix: &str) -> Vec<ManagedFileEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_name(&path, prefix, suffix) {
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
        let size = meta.len();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        files.push(ManagedFileEntry {
            modified,
            name,
            path,
            size,
        });
    }
    files
}

/// Removes managed files older than `ttl` without failing on missing directories.
pub(crate) fn cleanup_expired_files(
    dir: &Path,
    now: SystemTime,
    prefix: &str,
    suffix: &str,
    ttl: Duration,
) -> usize {
    let mut removed = 0usize;
    for file in collect_managed_files(dir, prefix, suffix) {
        if now.duration_since(file.modified).is_ok_and(|age| age > ttl)
            && fs::remove_file(&file.path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Ensures `dir` exists as a real owner-only directory, evicts expired/oldest
/// managed files for quota, writes `bytes` with `create_new` + `sync_all`,
/// and returns the expanded long path.
pub(crate) fn write_managed_file(
    dir: &Path,
    bytes: &[u8],
    now: SystemTime,
    spec: &TempStoreSpec<'_>,
) -> Result<PathBuf, TempStoreError> {
    ensure_owner_only_dir(dir)?;
    evict_expired_and_quota(dir, bytes.len() as u64, now, spec);

    let unix_ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for _ in 0..MAX_WRITE_ATTEMPTS {
        let rand = next_random_suffix();
        let path = dir.join(format!(
            "{}{unix_ms}-{rand:016x}{}",
            spec.prefix, spec.suffix
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if file.write_all(bytes).is_err() || file.sync_all().is_err() {
                    let _ = fs::remove_file(&path);
                    return Err(TempStoreError::IoFailed);
                }
                return Ok(to_long_path(path));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(TempStoreError::IoFailed),
        }
    }
    Err(TempStoreError::IoFailed)
}

fn evict_expired_and_quota(
    dir: &Path,
    incoming_bytes: u64,
    now: SystemTime,
    spec: &TempStoreSpec<'_>,
) {
    let mut active = Vec::new();
    let mut total_bytes = 0u64;
    for file in collect_managed_files(dir, spec.prefix, spec.suffix) {
        if now
            .duration_since(file.modified)
            .is_ok_and(|age| age > spec.file_ttl)
        {
            let _ = fs::remove_file(&file.path);
            continue;
        }
        total_bytes = total_bytes.saturating_add(file.size);
        active.push(file);
    }

    // Oldest-first FIFO ordering with filename tie-breaker.
    active.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut remaining_count = active.len();
    for file in active {
        let count_ok = spec.max_files > 0 && remaining_count < spec.max_files;
        let bytes_ok = total_bytes.saturating_add(incoming_bytes) <= spec.max_dir_bytes;
        if count_ok && bytes_ok {
            break;
        }
        if fs::remove_file(&file.path).is_ok() {
            remaining_count = remaining_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(file.size);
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

/// Creates `dir` if missing, rejects symlinks/reparse points/non-directories,
/// and applies a current-user-only protected DACL (or `0o700` on Unix).
pub(crate) fn ensure_owner_only_dir(dir: &Path) -> Result<(), TempStoreError> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            return Err(TempStoreError::InsecureDirectory);
        }
    } else {
        fs::create_dir_all(dir).map_err(|_| TempStoreError::IoFailed)?;
        let meta = fs::symlink_metadata(dir).map_err(|_| TempStoreError::IoFailed)?;
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            return Err(TempStoreError::InsecureDirectory);
        }
    }
    apply_owner_only_dir_dacl(dir)
}

#[cfg(windows)]
fn apply_owner_only_dir_dacl(dir: &Path) -> Result<(), TempStoreError> {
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
            .map_err(|_| TempStoreError::InsecureDirectory)?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return Err(TempStoreError::InsecureDirectory);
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
        ok.map_err(|_| TempStoreError::InsecureDirectory)?;
        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut sid_str_ptr: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid.0, &mut sid_str_ptr) == 0
            || sid_str_ptr.is_null()
        {
            return Err(TempStoreError::InsecureDirectory);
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
        return Err(TempStoreError::InsecureDirectory);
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
        return Err(TempStoreError::InsecureDirectory);
    }
    let _sd_guard = LocalPtr(sd_ptr);

    unsafe {
        SetFileSecurityW(
            PCWSTR(path_wide.as_ptr()),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR(sd_ptr),
        )
        .ok()
        .map_err(|_| TempStoreError::InsecureDirectory)?;
    }
    Ok(())
}

/// Expands Windows 8.3 short path segments into their long form when possible.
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
fn apply_owner_only_dir_dacl(dir: &Path) -> Result<(), TempStoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| TempStoreError::InsecureDirectory)
}

#[cfg(test)]
mod tests {
    use super::*;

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
