//! Deterministic Windows Named Pipe endpoint resolution with Installed vs. Portable isolation.

use std::path::{Path, PathBuf};

use crate::PROTOCOL_VERSION;

/// Environment variable overriding the resolved Named Pipe path (primarily for isolated tests).
pub const PIPE_ENV_VAR: &str = "HARBOR_IPC_PIPE";

const PORTABLE_MARKER: &str = "harbor.portable";

/// Installation isolation mode derived from the presence of `harbor.portable`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallMode {
    Installed,
    Portable,
}

/// Resolved local Named Pipe endpoint for this Harbor instance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PipeEndpoint {
    pub pipe_name: String,
    pub mode: InstallMode,
}

/// Resolves the Named Pipe endpoint for the current process, honoring `HARBOR_IPC_PIPE` if set.
pub fn resolve_pipe_name() -> PipeEndpoint {
    let exe = std::env::current_exe().ok();
    let user = current_user_identity();
    let mut endpoint = resolve_pipe_name_for(exe.as_deref(), &user);
    if let Ok(override_pipe) = std::env::var(PIPE_ENV_VAR) {
        let trimmed = override_pipe.trim();
        if !trimmed.is_empty() {
            endpoint.pipe_name = normalize_pipe_name(trimmed);
        }
    }
    endpoint
}

/// Pure, testable endpoint resolver given an executable path and user identity string.
pub fn resolve_pipe_name_for(executable: Option<&Path>, user_identity: &str) -> PipeEndpoint {
    let user_hash = fnv1a64(user_identity.trim().to_ascii_lowercase().as_bytes());
    if let Some(directory) = executable.and_then(Path::parent)
        && directory.join(PORTABLE_MARKER).is_file()
    {
        let canonical = canonical_directory_key(directory);
        let dir_hash = fnv1a64(canonical.as_bytes());
        return PipeEndpoint {
            pipe_name: format!(
                r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}-p{dir_hash:016x}"
            ),
            mode: InstallMode::Portable,
        };
    }

    PipeEndpoint {
        pipe_name: format!(r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}"),
        mode: InstallMode::Installed,
    }
}

fn normalize_pipe_name(raw: &str) -> String {
    if raw.starts_with(r"\\.\pipe\") {
        raw.to_owned()
    } else {
        format!(r"\\.\pipe\{raw}")
    }
}

fn canonical_directory_key(directory: &Path) -> String {
    let resolved: PathBuf =
        std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let text = resolved.to_string_lossy();
    let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text);
    stripped.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn current_user_identity() -> String {
    #[cfg(windows)]
    if let Some(sid_or_name) = windows_user_identity() {
        return sid_or_name;
    }

    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".to_owned());
    if domain.is_empty() {
        user
    } else {
        format!("{domain}\\{user}")
    }
}

#[cfg(windows)]
fn windows_user_identity() -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: `OpenProcessToken` writes a valid token handle on success, closed before returning.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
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
        if ok.is_err() {
            return None;
        }
        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let sid_len = GetLengthSid(token_user.User.Sid) as usize;
        if sid_len == 0 {
            return None;
        }
        let sid_bytes = std::slice::from_raw_parts(token_user.User.Sid.0.cast::<u8>(), sid_len);
        let mut hex = String::with_capacity(sid_len * 2 + 4);
        hex.push_str("sid:");
        for b in sid_bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Some(hex)
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
mod tests;
