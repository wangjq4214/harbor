//! Detached Windows update applier: MSI upgrade / guided downgrade and Portable ZIP atomic swap.

use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use flate2::Crc;
use flate2::read::DeflateDecoder;
use serde_json::{Value, json};

use crate::updater::core::{MsiScope, verify_file_sha256_and_size};

/// Runtime payload entries replaced atomically as a unit in Portable ZIP mode.
/// `harbor.portable`, `config.toml`, and local JSON/tmp state are intentionally excluded.
pub const PORTABLE_SWAP_ENTRIES: &[&str] = &[
    "harbor.exe",
    "harbor-server.exe",
    "conpty",
    "LICENSE",
    "config.example.toml",
];

/// Required relative file paths inside a valid Harbor Portable ZIP archive.
pub const REQUIRED_PORTABLE_FILES: &[&str] = &[
    "harbor.exe",
    "harbor-server.exe",
    "conpty/conpty.dll",
    "conpty/x64/OpenConsole.exe",
    "conpty/arm64/OpenConsole.exe",
    "conpty/x86/OpenConsole.exe",
    "conpty/LICENSE",
    "conpty/VERSION",
    "LICENSE",
    "config.example.toml",
];

/// Target installation mode stored in the detached applier plan JSON.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyTarget {
    Portable {
        root_dir: PathBuf,
    },
    Msi {
        scope: MsiScope,
        install_dir: PathBuf,
        product_code: Option<String>,
        is_downgrade: bool,
    },
}

/// Self-contained handoff plan consumed by `harbor-server.exe --apply-update <plan.json>`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyUpdatePlan {
    pub package_path: PathBuf,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub wait_pids: Vec<u32>,
    pub relaunch_args: Vec<String>,
    pub target: ApplyTarget,
}

impl ApplyUpdatePlan {
    pub fn write_json(&self, path: &Path) -> Result<(), String> {
        let target_json = match &self.target {
            ApplyTarget::Portable { root_dir } => json!({
                "kind": "portable",
                "root_dir": root_dir.to_string_lossy(),
            }),
            ApplyTarget::Msi {
                scope,
                install_dir,
                product_code,
                is_downgrade,
            } => json!({
                "kind": "msi",
                "scope": match scope {
                    MsiScope::PerUser => "per_user",
                    MsiScope::PerMachine => "per_machine",
                },
                "install_dir": install_dir.to_string_lossy(),
                "product_code": product_code,
                "is_downgrade": is_downgrade,
            }),
        };
        let doc = json!({
            "schema_version": 1,
            "package_path": self.package_path.to_string_lossy(),
            "expected_sha256": self.expected_sha256,
            "expected_size": self.expected_size,
            "wait_pids": self.wait_pids,
            "relaunch_args": self.relaunch_args,
            "target": target_json,
        });
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("create plan dir '{}': {err}", parent.display()))?;
        }
        fs::write(
            path,
            serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?,
        )
        .map_err(|err| format!("write apply plan '{}': {err}", path.display()))
    }

    pub fn read_json(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|err| format!("read apply plan '{}': {err}", path.display()))?;
        let val: Value =
            serde_json::from_str(&raw).map_err(|err| format!("parse apply plan JSON: {err}"))?;
        let obj = val
            .as_object()
            .ok_or_else(|| "apply plan root must be a JSON object".to_owned())?;
        if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err("unsupported apply plan schema_version".to_owned());
        }
        let str_field = |m: &serde_json::Map<String, Value>, k: &str| -> Result<String, String> {
            m.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("apply plan missing string field '{k}'"))
        };
        let package_path = PathBuf::from(str_field(obj, "package_path")?);
        let expected_sha256 = str_field(obj, "expected_sha256")?;
        let expected_size = obj
            .get("expected_size")
            .and_then(Value::as_u64)
            .ok_or_else(|| "apply plan missing 'expected_size'".to_owned())?;
        let wait_pids = obj
            .get("wait_pids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                    .collect()
            })
            .unwrap_or_default();
        let relaunch_args = obj
            .get("relaunch_args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let target_obj = obj
            .get("target")
            .and_then(Value::as_object)
            .ok_or_else(|| "apply plan missing 'target' object".to_owned())?;
        let target = match str_field(target_obj, "kind")?.as_str() {
            "portable" => ApplyTarget::Portable {
                root_dir: PathBuf::from(str_field(target_obj, "root_dir")?),
            },
            "msi" => {
                let scope = match str_field(target_obj, "scope")?.as_str() {
                    "per_user" => MsiScope::PerUser,
                    "per_machine" => MsiScope::PerMachine,
                    other => return Err(format!("invalid MSI scope '{other}'")),
                };
                let install_dir = PathBuf::from(str_field(target_obj, "install_dir")?);
                let product_code = target_obj
                    .get("product_code")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let is_downgrade = target_obj
                    .get("is_downgrade")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                ApplyTarget::Msi {
                    scope,
                    install_dir,
                    product_code,
                    is_downgrade,
                }
            }
            other => return Err(format!("invalid apply target kind '{other}'")),
        };
        Ok(Self {
            package_path,
            expected_sha256,
            expected_size,
            wait_pids,
            relaunch_args,
            target,
        })
    }
}

/// Builds ordered `msiexec.exe` argument vectors preserving scope and `APPLICATIONFOLDER`.
pub fn build_msi_commands(
    package_path: &Path,
    scope: MsiScope,
    install_dir: &Path,
    product_code: Option<&str>,
    is_downgrade: bool,
) -> Result<Vec<Vec<String>>, String> {
    let dir_str = install_dir.to_string_lossy();
    if dir_str.contains('"') || dir_str.contains('\0') {
        return Err(
            "MSI install directory contains unsupported quote or NUL characters".to_owned(),
        );
    }
    let mut commands = Vec::new();
    if is_downgrade {
        let code = product_code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "guided MSI downgrade requires the installed product code".to_owned())?;
        commands.push(vec!["/x".to_owned(), code.to_owned(), "/qb".to_owned()]);
    }

    let mut install_args = vec![
        "/i".to_owned(),
        package_path.to_string_lossy().into_owned(),
        "/qb".to_owned(),
    ];
    match scope {
        MsiScope::PerUser => {
            install_args.push("ALLUSERS=2".to_owned());
            install_args.push("MSIINSTALLPERUSER=1".to_owned());
        }
        MsiScope::PerMachine => {
            install_args.push("ALLUSERS=1".to_owned());
        }
    }
    install_args.push(format!("APPLICATIONFOLDER={dir_str}"));
    commands.push(install_args);
    Ok(commands)
}

#[cfg(windows)]
fn quote_msi_arg(arg: &str) -> String {
    if let Some(value) = arg.strip_prefix("APPLICATIONFOLDER=") {
        format!("APPLICATIONFOLDER=\"{value}\"")
    } else if arg.contains([' ', '\t']) && !arg.contains('"') {
        format!("\"{arg}\"")
    } else {
        arg.to_owned()
    }
}

#[cfg(windows)]
fn run_msiexec(args: &[String]) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    let mut cmd = std::process::Command::new("msiexec.exe");
    for arg in args {
        cmd.raw_arg(quote_msi_arg(arg));
    }
    let status = cmd
        .status()
        .map_err(|err| format!("failed to launch msiexec.exe: {err}"))?;
    // 0 = ERROR_SUCCESS, 3010 = ERROR_SUCCESS_REBOOT_REQUIRED.
    if matches!(status.code(), Some(0 | 3010)) {
        Ok(())
    } else {
        Err(format!(
            "msiexec.exe exited with status {:?} for args {:?}",
            status.code(),
            args
        ))
    }
}

#[cfg(not(windows))]
fn run_msiexec(args: &[String]) -> Result<(), String> {
    let status = std::process::Command::new("msiexec.exe")
        .args(args)
        .status()
        .map_err(|err| format!("failed to launch msiexec.exe: {err}"))?;
    if matches!(status.code(), Some(0 | 3010)) {
        Ok(())
    } else {
        Err(format!(
            "msiexec.exe exited with status {:?} for args {:?}",
            status.code(),
            args
        ))
    }
}

/// Sanitizes a ZIP entry name and rejects absolute paths or `..` traversal (Zip-Slip).
fn sanitize_zip_rel_path(name: &str) -> Result<Option<PathBuf>, String> {
    if name.contains('\0') {
        return Err("ZIP entry contains NUL byte".to_owned());
    }
    let normalized = name.replace('\\', "/");
    if normalized.ends_with('/') {
        return Ok(None);
    }
    let mut clean = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("ZIP entry escapes extraction root: '{name}'"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(clean))
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, String> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| "truncated ZIP header".to_owned())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, String> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| "truncated ZIP header".to_owned())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Extracts a ZIP archive (Store method 0 and Deflate method 8) with CRC-32 and Zip-Slip checks.
pub fn extract_zip_archive(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let data = fs::read(zip_path)
        .map_err(|err| format!("failed to read ZIP '{}': {err}", zip_path.display()))?;
    if data.len() < 22 {
        return Err("ZIP archive is too small".to_owned());
    }

    // Locate End of Central Directory (EOCD) signature PK\x05\x06.
    let search_start = data.len().saturating_sub(22 + 65_535);
    let eocd_off = (search_start..=data.len() - 22)
        .rev()
        .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
        .ok_or_else(|| "ZIP End of Central Directory record not found".to_owned())?;

    let entry_count = read_u16_le(&data, eocd_off + 10)? as usize;
    let cd_size = read_u32_le(&data, eocd_off + 12)? as usize;
    let cd_offset = read_u32_le(&data, eocd_off + 16)? as usize;
    if cd_offset.saturating_add(cd_size) > data.len() {
        return Err("ZIP central directory extends beyond end of file".to_owned());
    }

    fs::create_dir_all(dest_dir).map_err(|err| {
        format!(
            "failed to create extract dir '{}': {err}",
            dest_dir.display()
        )
    })?;

    let mut pos = cd_offset;
    for _ in 0..entry_count {
        if data.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err("invalid ZIP central directory entry signature".to_owned());
        }
        let method = read_u16_le(&data, pos + 10)?;
        let expected_crc = read_u32_le(&data, pos + 16)?;
        let comp_size = read_u32_le(&data, pos + 20)? as usize;
        let uncomp_size = read_u32_le(&data, pos + 24)? as usize;
        let name_len = read_u16_le(&data, pos + 28)? as usize;
        let extra_len = read_u16_le(&data, pos + 30)? as usize;
        let comment_len = read_u16_le(&data, pos + 32)? as usize;
        let local_off = read_u32_le(&data, pos + 42)? as usize;

        let name_start = pos + 46;
        let name_end = name_start + name_len;
        let name_bytes = data
            .get(name_start..name_end)
            .ok_or_else(|| "truncated ZIP entry name".to_owned())?;
        let name = String::from_utf8_lossy(name_bytes);
        pos = name_end + extra_len + comment_len;

        let Some(rel_path) = sanitize_zip_rel_path(&name)? else {
            continue;
        };

        if data.get(local_off..local_off + 4) != Some(b"PK\x03\x04") {
            return Err(format!("invalid local header for ZIP entry '{name}'"));
        }
        let local_name_len = read_u16_le(&data, local_off + 26)? as usize;
        let local_extra_len = read_u16_le(&data, local_off + 28)? as usize;
        let payload_start = local_off + 30 + local_name_len + local_extra_len;
        let payload_end = payload_start
            .checked_add(comp_size)
            .ok_or_else(|| format!("ZIP entry size overflow for '{name}'"))?;
        let compressed = data
            .get(payload_start..payload_end)
            .ok_or_else(|| format!("truncated payload for ZIP entry '{name}'"))?;

        let decoded = match method {
            0 => compressed.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(uncomp_size.min(64 * 1024 * 1024));
                DeflateDecoder::new(compressed)
                    .read_to_end(&mut out)
                    .map_err(|err| format!("failed to deflate ZIP entry '{name}': {err}"))?;
                out
            }
            other => {
                return Err(format!(
                    "unsupported ZIP compression method {other} for entry '{name}'"
                ));
            }
        };

        if decoded.len() != uncomp_size {
            return Err(format!(
                "ZIP entry '{name}' size mismatch: expected {uncomp_size}, got {}",
                decoded.len()
            ));
        }
        let mut crc = Crc::new();
        crc.update(&decoded);
        if crc.sum() != expected_crc {
            return Err(format!(
                "ZIP entry '{name}' CRC-32 mismatch: expected {expected_crc:#010x}, got {:#010x}",
                crc.sum()
            ));
        }

        let target = dest_dir.join(rel_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create dir '{}': {err}", parent.display()))?;
        }
        fs::write(&target, &decoded)
            .map_err(|err| format!("failed to extract '{}': {err}", target.display()))?;
    }
    Ok(())
}

/// Validates that an extracted portable payload contains every required runtime file.
pub fn validate_portable_payload(staging_dir: &Path) -> Result<(), String> {
    for rel in REQUIRED_PORTABLE_FILES {
        let candidate = staging_dir.join(rel);
        if !candidate.is_file() {
            return Err(format!(
                "portable update package is missing required file '{rel}'"
            ));
        }
    }
    Ok(())
}

/// Atomically swaps `PORTABLE_SWAP_ENTRIES` from `staging_dir` into `root_dir`,
/// rolling back every moved item if any step fails. `harbor.portable` and `config.toml`
/// are never modified or removed.
pub fn swap_portable_payload_with_hook<F>(
    root_dir: &Path,
    staging_dir: &Path,
    backup_dir: &Path,
    mut before_move_in: F,
) -> Result<(), String>
where
    F: FnMut(&str) -> Result<(), String>,
{
    validate_portable_payload(staging_dir)?;
    let _ = fs::remove_dir_all(backup_dir);
    fs::create_dir_all(backup_dir).map_err(|err| {
        format!(
            "failed to create backup dir '{}': {err}",
            backup_dir.display()
        )
    })?;

    let mut backed_up: Vec<&str> = Vec::new();
    let mut installed: Vec<&str> = Vec::new();

    let rollback = |backed_up: &[&str], installed: &[&str]| {
        for entry in installed.iter().rev() {
            let dst = root_dir.join(entry);
            let _ = remove_path_any(&dst);
        }
        for entry in backed_up.iter().rev() {
            let bak = backup_dir.join(entry);
            let dst = root_dir.join(entry);
            if bak.exists() {
                let _ = fs::rename(&bak, &dst);
            }
        }
    };

    for &entry in PORTABLE_SWAP_ENTRIES {
        let dst = root_dir.join(entry);
        let bak = backup_dir.join(entry);
        if dst.exists() {
            if let Err(err) = fs::rename(&dst, &bak) {
                rollback(&backed_up, &installed);
                return Err(format!("failed to back up '{entry}': {err}"));
            }
            backed_up.push(entry);
        }
    }

    for &entry in PORTABLE_SWAP_ENTRIES {
        if let Err(err) = before_move_in(entry) {
            rollback(&backed_up, &installed);
            return Err(err);
        }
        let src = staging_dir.join(entry);
        let dst = root_dir.join(entry);
        if let Err(err) = fs::rename(&src, &dst) {
            rollback(&backed_up, &installed);
            return Err(format!("failed to install '{entry}': {err}"));
        }
        installed.push(entry);
    }

    let _ = fs::remove_dir_all(backup_dir);
    Ok(())
}

fn remove_path_any(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else if path.exists() {
        fs::remove_file(path)
    } else {
        Ok(())
    }
}

/// Applies a verified Portable ZIP update beside `root_dir`, preserving `harbor.portable`,
/// `config.toml`, and local state/temp directories.
pub fn apply_portable_zip(zip_path: &Path, root_dir: &Path) -> Result<(), String> {
    let tag = format!("harbor-update-{}", std::process::id());
    let staging = root_dir.join(format!(".{tag}-stage"));
    let backup = root_dir.join(format!(".{tag}-backup"));
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&backup);

    let result = (|| {
        extract_zip_archive(zip_path, &staging)?;
        swap_portable_payload_with_hook(root_dir, &staging, &backup, |_| Ok(()))
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

#[cfg(windows)]
fn wait_for_pids(pids: &[u32], timeout_ms: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    for &pid in pids {
        if pid == 0 || pid == std::process::id() {
            continue;
        }
        // SAFETY: Wait for target PID to exit before touching binaries; ignore already-exited PIDs.
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            unsafe {
                let _ = WaitForSingleObject(handle, timeout_ms);
                let _ = CloseHandle(handle);
            }
        }
    }
}

#[cfg(not(windows))]
fn wait_for_pids(_pids: &[u32], _timeout_ms: u32) {}

fn relaunch_frontend(install_dir: &Path, relaunch_args: &[String]) {
    let exe = install_dir.join("harbor.exe");
    if !exe.is_file() {
        return;
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(relaunch_args);
    let _ = cmd.spawn();
}

/// Executes a detached update plan written by `harbor-server`.
pub fn run_apply_update_plan(plan_path: &Path) -> Result<(), String> {
    let plan = ApplyUpdatePlan::read_json(plan_path)?;
    wait_for_pids(&plan.wait_pids, 30_000);
    // Allow Windows loader/AV scanners to release file locks shortly after process exit.
    std::thread::sleep(std::time::Duration::from_millis(400));

    verify_file_sha256_and_size(
        &plan.package_path,
        &plan.expected_sha256,
        plan.expected_size,
    )?;

    let relaunch_dir = match &plan.target {
        ApplyTarget::Portable { root_dir } => {
            apply_portable_zip(&plan.package_path, root_dir)?;
            root_dir.clone()
        }
        ApplyTarget::Msi {
            scope,
            install_dir,
            product_code,
            is_downgrade,
        } => {
            let cmds = build_msi_commands(
                &plan.package_path,
                *scope,
                install_dir,
                product_code.as_deref(),
                *is_downgrade,
            )?;
            for args in cmds {
                run_msiexec(&args)?;
            }
            install_dir.clone()
        }
    };

    let _ = fs::remove_file(&plan.package_path);
    let _ = fs::remove_file(plan_path);
    relaunch_frontend(&relaunch_dir, &plan.relaunch_args);
    Ok(())
}

/// Spawns a detached `harbor-server.exe --apply-update <plan.json>` helper process.
#[cfg(windows)]
pub fn spawn_detached_applier(plan: &ApplyUpdatePlan, staging_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(staging_dir).map_err(|err| {
        format!(
            "failed to create staging dir '{}': {err}",
            staging_dir.display()
        )
    })?;
    let current_exe =
        std::env::current_exe().map_err(|err| format!("resolve harbor-server.exe: {err}"))?;
    let helper_exe = staging_dir.join("harbor-update-helper.exe");
    fs::copy(&current_exe, &helper_exe)
        .map_err(|err| format!("copy updater helper to '{}': {err}", helper_exe.display()))?;
    let plan_path = staging_dir.join("apply-plan.json");
    plan.write_json(&plan_path)?;

    let mut cmd = std::process::Command::new(&helper_exe);
    cmd.arg("--apply-update").arg(&plan_path);
    harbor_ipc::process::spawn_detached_with_breakaway_fallback(&mut cmd)
        .map_err(|err| format!("failed to spawn detached updater helper: {err}"))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn spawn_detached_applier(_plan: &ApplyUpdatePlan, _staging_dir: &Path) -> Result<(), String> {
    Err("detached update applier is only supported on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write as _;

    fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for &(name, data, deflate) in entries {
            let local_off = out.len() as u32;
            let mut crc = Crc::new();
            crc.update(data);
            let crc_val = crc.sum();
            let (method, compressed) = if deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data).unwrap();
                (8u16, enc.finish().unwrap())
            } else {
                (0u16, data.to_vec())
            };
            let name_bytes = name.as_bytes();
            // Local file header
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc_val.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&compressed);

            // Central directory header
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc_val.to_le_bytes());
            cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn msi_commands_preserve_scope_and_handle_guided_downgrade() {
        let msi = Path::new(r"C:\tmp\harbor-0.2.2-windows-x64.msi");
        let dir = Path::new(r"C:\Program Files\Harbor");

        let user_upgrade = build_msi_commands(msi, MsiScope::PerUser, dir, None, false).unwrap();
        assert_eq!(user_upgrade.len(), 1);
        assert!(user_upgrade[0].contains(&"ALLUSERS=2".to_owned()));
        assert!(user_upgrade[0].contains(&"MSIINSTALLPERUSER=1".to_owned()));
        assert!(user_upgrade[0].contains(&r"APPLICATIONFOLDER=C:\Program Files\Harbor".to_owned()));
        assert!(!user_upgrade[0].iter().any(|a| a.contains('"')));

        let machine_downgrade =
            build_msi_commands(msi, MsiScope::PerMachine, dir, Some("{ABCD-1234}"), true).unwrap();
        assert_eq!(machine_downgrade.len(), 2);
        assert_eq!(machine_downgrade[0], vec!["/x", "{ABCD-1234}", "/qb"]);
        assert!(machine_downgrade[1].contains(&"ALLUSERS=1".to_owned()));
        assert!(
            !machine_downgrade[1]
                .iter()
                .any(|a| a.contains("MSIINSTALLPERUSER"))
        );
        assert!(
            machine_downgrade[1].contains(&r"APPLICATIONFOLDER=C:\Program Files\Harbor".to_owned())
        );
        #[cfg(windows)]
        assert_eq!(
            quote_msi_arg(r"APPLICATIONFOLDER=C:\Program Files\Harbor"),
            "APPLICATIONFOLDER=\"C:\\Program Files\\Harbor\""
        );

        assert!(build_msi_commands(msi, MsiScope::PerUser, dir, None, true).is_err());
        assert!(
            build_msi_commands(
                msi,
                MsiScope::PerUser,
                Path::new(r#"C:\bad"dir"#),
                None,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn zip_extractor_handles_store_deflate_and_rejects_zip_slip_and_bad_crc() {
        let dir = tempfile::tempdir().unwrap();
        let zip_bytes = build_test_zip(&[
            ("harbor.exe", b"new-harbor-exe", false),
            ("conpty/conpty.dll", b"deflated-conpty-payload-123456", true),
        ]);
        let zip_path = dir.path().join("ok.zip");
        fs::write(&zip_path, &zip_bytes).unwrap();
        let out = dir.path().join("out");
        extract_zip_archive(&zip_path, &out).unwrap();
        assert_eq!(fs::read(out.join("harbor.exe")).unwrap(), b"new-harbor-exe");
        assert_eq!(
            fs::read(out.join("conpty/conpty.dll")).unwrap(),
            b"deflated-conpty-payload-123456"
        );

        let slip = build_test_zip(&[("../evil.exe", b"bad", false)]);
        let slip_path = dir.path().join("slip.zip");
        fs::write(&slip_path, &slip).unwrap();
        assert!(extract_zip_archive(&slip_path, &dir.path().join("slip-out")).is_err());

        // Corrupt a payload byte to trigger CRC-32 failure.
        let mut corrupt = build_test_zip(&[("harbor.exe", b"hello-world", false)]);
        let idx = corrupt
            .windows(11)
            .position(|w| w == b"hello-world")
            .unwrap();
        corrupt[idx] ^= 0xFF;
        let corrupt_path = dir.path().join("corrupt.zip");
        fs::write(&corrupt_path, &corrupt).unwrap();
        assert!(extract_zip_archive(&corrupt_path, &dir.path().join("bad-out")).is_err());
    }

    fn populate_portable_dir(dir: &Path, tag: &[u8]) {
        for rel in REQUIRED_PORTABLE_FILES {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, tag).unwrap();
        }
    }

    #[test]
    fn portable_swap_preserves_marker_config_and_rolls_back_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("portable");
        let stage = tmp.path().join("stage");
        let backup = tmp.path().join("backup");

        populate_portable_dir(&root, b"v1");
        fs::write(root.join("harbor.portable"), b"").unwrap();
        fs::write(root.join("config.toml"), b"[font]\nsize = 18\n").unwrap();
        fs::write(root.join("tab-groups.json"), b"{}").unwrap();

        // Simulated mid-swap failure restores every original v1 runtime file.
        populate_portable_dir(&stage, b"v2");
        let err = swap_portable_payload_with_hook(&root, &stage, &backup, |entry| {
            if entry == "conpty" {
                Err("simulated swap failure".to_owned())
            } else {
                Ok(())
            }
        });
        assert!(err.is_err());
        for rel in REQUIRED_PORTABLE_FILES {
            assert_eq!(
                fs::read(root.join(rel)).unwrap(),
                b"v1",
                "rollback failed for {rel}"
            );
        }
        assert!(root.join("harbor.portable").is_file());
        assert_eq!(
            fs::read_to_string(root.join("config.toml")).unwrap(),
            "[font]\nsize = 18\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("tab-groups.json")).unwrap(),
            "{}"
        );

        // Successful swap replaces runtime files atomically while preserving user files.
        let _ = fs::remove_dir_all(&stage);
        populate_portable_dir(&stage, b"v2");
        swap_portable_payload_with_hook(&root, &stage, &backup, |_| Ok(())).unwrap();
        for rel in REQUIRED_PORTABLE_FILES {
            assert_eq!(
                fs::read(root.join(rel)).unwrap(),
                b"v2",
                "swap failed for {rel}"
            );
        }
        assert!(root.join("harbor.portable").is_file());
        assert_eq!(
            fs::read_to_string(root.join("config.toml")).unwrap(),
            "[font]\nsize = 18\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("tab-groups.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn apply_plan_json_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.json");
        let plan = ApplyUpdatePlan {
            package_path: PathBuf::from(r"C:\tmp\harbor.msi"),
            expected_sha256: "a".repeat(64),
            expected_size: 4096,
            wait_pids: vec![101, 202],
            relaunch_args: vec!["--instance".into(), "dev".into()],
            target: ApplyTarget::Msi {
                scope: MsiScope::PerUser,
                install_dir: PathBuf::from(r"C:\Apps\Harbor"),
                product_code: Some("{1234}".into()),
                is_downgrade: true,
            },
        };
        plan.write_json(&path).unwrap();
        assert_eq!(ApplyUpdatePlan::read_json(&path).unwrap(), plan);
    }
}
