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

/// Converts a native Windows drive-rooted path (`C:\...` or `C:/...`) into
/// the canonical slash-prefixed form (`/C:/...`) expected by [`native_local_path`].
pub fn normalize_windows_drive_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        let mut path = String::with_capacity(raw.len() + 1);
        path.push('/');
        for ch in raw.chars() {
            path.push(if ch == '\\' { '/' } else { ch });
        }
        return Some(path);
    }
    None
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
pub fn inspect_local_directory(path: PathBuf) -> Option<LocalDirectory> {
    use std::os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    };
    use windows::{
        Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_READ, GetDriveTypeW, GetFileInformationByHandle,
            OPEN_EXISTING,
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
    let mut handles = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if !current.is_absolute() {
            continue;
        }
        let name: Vec<_> = current.as_os_str().encode_wide().chain(Some(0)).collect();
        // Do not traverse the final reparse point. Retain each ancestor without
        // write/delete sharing so it cannot be replaced while descending/spawning.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .ok()?;
        let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        {
            return None;
        }
        handles.push(owned);
    }
    Some(LocalDirectory {
        path,
        _handles: handles,
    })
}

#[cfg(not(windows))]
pub fn inspect_local_directory(path: PathBuf) -> Option<LocalDirectory> {
    // Unix PTY creation remains unimplemented; do not follow symlink metadata.
    path.ancestors()
        .all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.is_symlink()))
        .then_some(LocalDirectory { path })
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
        assert_eq!(pinned.path(), special.as_path());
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
        assert_eq!(native_local_path(None, "//server/share"), None);
        assert_eq!(native_local_path(None, "/C:/a/../b"), None);
        assert_eq!(native_local_path(None, "/C:/a\\b"), None);
    }
}
