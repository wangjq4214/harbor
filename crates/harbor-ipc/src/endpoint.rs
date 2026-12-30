//! Deterministic Windows Named Pipe endpoint resolution with Installed, Portable, Dev, and Named-Instance isolation.

use std::path::{Path, PathBuf};

use crate::PROTOCOL_VERSION;

/// Environment variable overriding the resolved Named Pipe path (primarily for isolated tests).
pub const PIPE_ENV_VAR: &str = "HARBOR_IPC_PIPE";

/// Environment variable selecting an explicit named Harbor instance.
pub const INSTANCE_ENV_VAR: &str = "HARBOR_INSTANCE";

/// Installation isolation mode for a resolved Harbor IPC endpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallMode {
    Installed,
    Portable,
    Dev,
    NamedInstance,
}

/// Resolved local Named Pipe endpoint for this Harbor instance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PipeEndpoint {
    pub pipe_name: String,
    pub mode: InstallMode,
    /// Filesystem-safe key isolating persisted `tab-groups.json`, `window-state.json`,
    /// and `workspace-state.json` for dev/named/raw-pipe runs.
    pub instance_key: Option<String>,
    /// Trimmed explicit instance name from `--instance` or `HARBOR_INSTANCE`.
    pub instance_name: Option<String>,
    /// True when `--pipe` or `HARBOR_IPC_PIPE` overrode the resolved pipe name.
    pub pipe_overridden: bool,
}

impl PipeEndpoint {
    /// Returns whether this endpoint represents Portable Distribution Mode (`harbor.portable`).
    pub fn is_portable(&self) -> bool {
        self.mode == InstallMode::Portable
    }

    /// Returns explicit `--pipe` / `--instance` CLI arguments matching this endpoint.
    pub fn cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.pipe_overridden {
            args.push("--pipe".to_owned());
            args.push(self.pipe_name.clone());
        }
        if let Some(instance) = &self.instance_name {
            args.push("--instance".to_owned());
            args.push(instance.clone());
        }
        args
    }

    /// Propagates explicit `--pipe` and `--instance` overrides (env + CLI args) to a sibling process command.
    pub fn apply_to_command(&self, cmd: &mut std::process::Command) {
        if self.pipe_overridden {
            cmd.env(PIPE_ENV_VAR, &self.pipe_name);
        }
        if let Some(instance) = &self.instance_name {
            cmd.env(INSTANCE_ENV_VAR, instance);
        }
        let args = self.cli_args();
        if !args.is_empty() {
            cmd.args(args);
        }
    }

    /// Returns the system tray tooltip distinguishing Installed, Portable, Dev, and named instances.
    pub fn tray_tooltip(&self) -> String {
        match self.mode {
            InstallMode::Portable => "Harbor (Portable)".to_owned(),
            InstallMode::NamedInstance => match self.instance_name.as_deref() {
                Some(name) => format!("Harbor ({name})"),
                None => "Harbor (Dev)".to_owned(),
            },
            InstallMode::Dev => "Harbor (Dev)".to_owned(),
            InstallMode::Installed => {
                if self.pipe_overridden {
                    "Harbor (Dev)".to_owned()
                } else {
                    "Harbor".to_owned()
                }
            }
        }
    }
}

/// Resolves the Named Pipe endpoint for the current process, where CLI overrides outrank environment variables.
pub fn resolve_pipe_name_with_overrides(
    instance_override: Option<&str>,
    pipe_override: Option<&str>,
) -> PipeEndpoint {
    let exe = std::env::current_exe().ok();
    let user = current_user_identity();
    let env_instance = std::env::var(INSTANCE_ENV_VAR).ok();
    let env_pipe = std::env::var(PIPE_ENV_VAR).ok();
    let effective_instance = instance_override
        .and_then(non_empty_trimmed)
        .or_else(|| env_instance.as_deref().and_then(non_empty_trimmed));
    let effective_pipe = pipe_override
        .and_then(non_empty_trimmed)
        .or_else(|| env_pipe.as_deref().and_then(non_empty_trimmed));
    resolve_endpoint_for(
        exe.as_deref(),
        &user,
        cfg!(debug_assertions),
        effective_instance,
        effective_pipe,
    )
}

/// Pure, testable Installed/Portable endpoint resolver (release defaults, no overrides).
pub fn resolve_pipe_name_for(executable: Option<&Path>, user_identity: &str) -> PipeEndpoint {
    resolve_endpoint_for(executable, user_identity, false, None, None)
}

/// Pure, testable endpoint resolver enforcing `pipe > instance > portable > debug-dev > installed`.
pub fn resolve_endpoint_for(
    executable: Option<&Path>,
    user_identity: &str,
    is_debug: bool,
    instance_override: Option<&str>,
    pipe_override: Option<&str>,
) -> PipeEndpoint {
    let user_hash = fnv1a64(user_identity.trim().to_ascii_lowercase().as_bytes());
    let mut endpoint = if let Some(instance) = instance_override.and_then(non_empty_trimmed) {
        let inst_hash = fnv1a64(instance.to_ascii_lowercase().as_bytes());
        PipeEndpoint {
            pipe_name: format!(
                r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}-i{inst_hash:016x}"
            ),
            mode: InstallMode::NamedInstance,
            instance_key: Some(format!("named-{inst_hash:016x}")),
            instance_name: Some(instance.to_owned()),
            pipe_overridden: false,
        }
    } else if let Some(directory) = harbor_config::portable_dir_for(executable) {
        let canonical = canonical_directory_key(directory);
        let dir_hash = fnv1a64(canonical.as_bytes());
        PipeEndpoint {
            pipe_name: format!(
                r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}-p{dir_hash:016x}"
            ),
            mode: InstallMode::Portable,
            instance_key: None,
            instance_name: None,
            pipe_overridden: false,
        }
    } else if is_debug {
        let dir_key = executable
            .and_then(Path::parent)
            .map(canonical_directory_key)
            .unwrap_or_else(|| "unknown".to_owned());
        let dir_hash = fnv1a64(dir_key.as_bytes());
        PipeEndpoint {
            pipe_name: format!(
                r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}-d{dir_hash:016x}"
            ),
            mode: InstallMode::Dev,
            instance_key: Some(format!("dev-{dir_hash:016x}")),
            instance_name: None,
            pipe_overridden: false,
        }
    } else {
        PipeEndpoint {
            pipe_name: format!(r"\\.\pipe\harbor-server-v{PROTOCOL_VERSION}-{user_hash:016x}"),
            mode: InstallMode::Installed,
            instance_key: None,
            instance_name: None,
            pipe_overridden: false,
        }
    };

    if let Some(raw_pipe) = pipe_override.and_then(non_empty_trimmed) {
        let normalized = normalize_pipe_name(raw_pipe);
        endpoint.pipe_name = normalized;
        endpoint.pipe_overridden = true;
        if matches!(endpoint.mode, InstallMode::Installed | InstallMode::Dev) {
            let pipe_hash = fnv1a64(endpoint.pipe_name.to_ascii_lowercase().as_bytes());
            endpoint.instance_key = Some(format!("pipe-{pipe_hash:016x}"));
        }
    }

    endpoint
}

fn non_empty_trimmed(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub fn normalize_pipe_name(raw: &str) -> String {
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
