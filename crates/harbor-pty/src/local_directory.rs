//! Host-side validation and handle pinning for untrusted OSC 7 and OSC 9;9 local directories.

use std::path::{Path, PathBuf};

/// A validated local directory with open ancestor handles pinned until spawn completes.
pub struct LocalDirectory {
    path: PathBuf,
    #[cfg(windows)]
    _handles: Vec<std::os::windows::io::OwnedHandle>,
}

impl LocalDirectory {
    /// Returns the validated native filesystem path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn is_local_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    #[cfg(windows)]
    {
        use windows::{
            Win32::System::SystemInformation::{
                ComputerNameDnsFullyQualified, ComputerNameDnsHostname, ComputerNameNetBIOS,
                GetComputerNameExW,
            },
            core::PWSTR,
        };
        // OS identity only: no DNS resolution or remote authority lookup.
        for kind in [
            ComputerNameNetBIOS,
            ComputerNameDnsHostname,
            ComputerNameDnsFullyQualified,
        ] {
            let mut buffer = [0u16; 256];
            let mut size = buffer.len() as u32;
            if unsafe { GetComputerNameExW(kind, Some(PWSTR(buffer.as_mut_ptr())), &mut size) }
                .is_ok()
                && String::from_utf16(&buffer[..size as usize])
                    .is_ok_and(|name| name.eq_ignore_ascii_case(host))
            {
                return true;
            }
        }
    }
    false
}

/// Metadata paths have already been percent-decoded by Terminal, exactly once.
/// Reject authorities and native remote/device forms before any filesystem probe.
pub fn native_local_path(host: Option<&str>, path: &str) -> Option<PathBuf> {
    if host.is_some_and(|h| !is_local_host(h)) {
        return None;
    }
    if path.contains('\\') || path.chars().any(char::is_control) {
        return None;
    }
    #[cfg(windows)]
    {
        let bytes = path.as_bytes();
        if bytes.len() < 4
            || bytes[0] != b'/'
            || !bytes[1].is_ascii_alphabetic()
            || bytes[2] != b':'
            || bytes[3] != b'/'
        {
            return None;
        }
        let suffix = &path[4..];
        if suffix.contains([':', '?', '*', '<', '>', '|', '"'])
            || suffix
                .split('/')
                .any(|part| part == "." || part == ".." || part.ends_with(['.', ' ']))
        {
            return None;
        }
        Some(PathBuf::from(&path[1..]))
    }
    #[cfg(not(windows))]
    {
        (path.starts_with('/') && !path.starts_with("//")).then(|| PathBuf::from(path))
    }
}

/// Validates and pins a local directory from an already-parsed `(host, path)` OSC 7 or OSC 9;9 pair.
pub fn local_directory(host: Option<&str>, path: &str) -> Option<LocalDirectory> {
    let native = native_local_path(host, path)?;
    inspect_local_directory(native)
}

#[cfg(windows)]
fn strip_and_validate_dos_final_path(raw: &str) -> Option<PathBuf> {
    let stripped = raw.strip_prefix(r"\\?\")?;
    let bytes = stripped.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return None;
    }
    Some(PathBuf::from(stripped))
}

#[cfg(windows)]
fn resolve_verified_local_final_path(
    handle: windows::Win32::Foundation::HANDLE,
) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, GetDriveTypeW,
            GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
        },
        core::PCWSTR,
    };
    const MAX_FINAL_PATH_UTF16: usize = 32768;
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(VOLUME_NAME_DOS.0 | FILE_NAME_NORMALIZED.0);
    let mut buffer = vec![0u16; 260];
    let mut len = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, flags) } as usize;
    if len == 0 || len > MAX_FINAL_PATH_UTF16 {
        return None;
    }
    if len >= buffer.len() {
        buffer.resize(len + 1, 0);
        len = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, flags) } as usize;
        if len == 0 || len >= buffer.len() {
            return None;
        }
    }
    let final_raw = String::from_utf16(&buffer[..len]).ok()?;
    let final_path = strip_and_validate_dos_final_path(&final_raw)?;
    let root: Vec<_> = final_path
        .components()
        .take(2)
        .collect::<PathBuf>()
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    if !matches!(
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
        2 | 3 | 5 | 6
    ) {
        return None;
    }
    Some(final_path)
}

#[cfg(windows)]
pub fn inspect_local_directory(path: PathBuf) -> Option<LocalDirectory> {
    use std::os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    };
    use windows::{
        Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, GetDriveTypeW,
            GetFileInformationByHandle, OPEN_EXISTING,
        },
        core::PCWSTR,
    };
    let root: Vec<_> = path
        .components()
        .take(2)
        .collect::<PathBuf>()
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // Mapped drives are not local merely because they have a drive letter.
    if !matches!(
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
        2 | 3 | 5 | 6
    ) {
        return None;
    }
    let wide_path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Follow local reparse points (junctions, symlinks, OneDrive) and verify the
    // canonical final path stays on a local non-UNC, non-mapped DOS volume.
    let probe = unsafe {
        CreateFileW(
            PCWSTR(wide_path.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    let probe_owned = unsafe { OwnedHandle::from_raw_handle(probe.0) };
    let mut probe_info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(probe, &mut probe_info) }.ok()?;
    if probe_info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return None;
    }
    let final_path = resolve_verified_local_final_path(probe)?;
    drop(probe_owned);

    let mut handles = Vec::new();
    let mut current = PathBuf::new();
    for component in final_path.components() {
        current.push(component);
        if !current.is_absolute() {
            continue;
        }
        let name: Vec<_> = current.as_os_str().encode_wide().chain(Some(0)).collect();
        // Retain each canonical ancestor without write/delete sharing so it cannot
        // be replaced while descending/spawning.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .ok()?;
        let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
            return None;
        }
        let _ = resolve_verified_local_final_path(handle)?;
        handles.push(owned);
    }
    Some(LocalDirectory {
        path: final_path,
        _handles: handles,
    })
}

#[cfg(not(windows))]
pub fn inspect_local_directory(path: PathBuf) -> Option<LocalDirectory> {
    let canonical = std::fs::canonicalize(&path).ok()?;
    canonical
        .is_dir()
        .then_some(LocalDirectory { path: canonical })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            s
        } else {
            format!("/{s}")
        }
    }

    #[test]
    fn accepts_valid_local_directories_with_spaces_semicolons_unicode_and_trailing_slash() {
        let base =
            std::env::temp_dir().join(format!("harbor-pty-local-dir-test-{}", std::process::id()));
        let special = base.join("my;dir 项目");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&special).expect("create special dir");

        let meta_path = normalized(&special);
        let pinned = local_directory(None, &meta_path).expect("accept local special dir");
        let canonical = std::fs::canonicalize(&special).expect("canonicalize special dir");
        let canonical_str = canonical.to_string_lossy();
        let expected_dos = canonical_str
            .strip_prefix(r"\\?\")
            .unwrap_or(&canonical_str);
        assert_eq!(pinned.path(), Path::new(expected_dos));
        drop(pinned);

        let with_slash = format!("{meta_path}/");
        assert!(local_directory(None, &with_slash).is_some());
        assert!(local_directory(Some("localhost"), &meta_path).is_some());

        #[cfg(windows)]
        {
            let drive = special.to_string_lossy();
            let root = format!("/{}/", &drive[..2]);
            assert!(local_directory(None, &root).is_some());
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_remote_unc_traversal_forbidden_chars_control_chars_and_missing_dirs() {
        for (host, path) in [
            (Some("remote-host"), "/C:/Windows"),
            (Some("127.0.0.1"), "/C:/Windows"),
            (None, "//remote-host/share"),
            (None, "/C:\\Windows"),
            (None, "/C:/Users/./Alice"),
            (None, "/C:/Users/../Windows"),
            (None, "/C:/Users/trailing."),
            (None, "/C:/Users/trailing "),
            (None, "/C:/bad?name"),
            (None, "/C:/bad*name"),
            (None, "/C:/bad<name"),
            (None, "/C:/bad>name"),
            (None, "/C:/bad|name"),
            (None, "/C:/bad\"name"),
            (None, "/C:/bad:name"),
            (None, "/C:/bad\0name"),
            (None, "/C:/harbor-nonexistent-dir-99999"),
        ] {
            assert!(
                local_directory(host, path).is_none(),
                "must reject host={host:?} path={path:?}"
            );
        }

        assert_eq!(native_local_path(Some("remote-host"), "/C:/Users"), None);
        assert_eq!(
            native_local_path(Some("wsl.localhost"), "/Ubuntu/home/alice"),
            None
        );
        assert_eq!(native_local_path(None, "//server/share"), None);
        assert_eq!(native_local_path(None, "/C:/a/../b"), None);
        assert_eq!(native_local_path(None, "/C:/a\\b"), None);
        assert!(local_directory(Some("wsl.localhost"), "/Ubuntu/home/alice").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn strip_and_validate_dos_final_path_accepts_dos_and_rejects_unc_and_device() {
        assert_eq!(
            strip_and_validate_dos_final_path(r"\\?\C:\Users\Alice\OneDrive\Docs"),
            Some(PathBuf::from(r"C:\Users\Alice\OneDrive\Docs"))
        );
        for invalid in [
            r"\\?\UNC\server\share",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\alice",
            r"\\server\share",
            r"\\?\Volume{12345678-1234-1234-1234-1234567890ab}\foo",
            r"\\?\PIPE\foo",
            r"C:\relative",
            "",
        ] {
            assert_eq!(
                strip_and_validate_dos_final_path(invalid),
                None,
                "must reject final path {invalid:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn follows_local_junction_and_resolves_to_canonical_local_target() {
        let base =
            std::env::temp_dir().join(format!("harbor-pty-junction-test-{}", std::process::id()));
        let target = base.join("real_target");
        let junction = base.join("junction_link");
        let _ = std::fs::remove_dir(&junction);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&target).expect("create target dir");

        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("invoke mklink /J");
        assert!(status.success(), "mklink /J failed: {status}");

        let meta_path = normalized(&junction);
        let pinned = local_directory(None, &meta_path).expect("accept local junction");
        let expected_canonical = std::fs::canonicalize(&target).expect("canonicalize target");
        let expected_str = expected_canonical.to_string_lossy();
        let expected_dos = expected_str.strip_prefix(r"\\?\").unwrap_or(&expected_str);
        assert_eq!(pinned.path(), Path::new(expected_dos));
        drop(pinned);

        let _ = std::fs::remove_dir(&junction);
        let _ = std::fs::remove_dir_all(&base);
    }
}
