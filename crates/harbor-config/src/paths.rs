//! Portable-mode detection, configuration path resolution, and directory validation.

use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const PORTABLE_MARKER: &str = "harbor.portable";
pub(crate) const PORTABLE_CONFIG: &str = "config.toml";
/// Dedicated local state filename for persisted vertical tab groups.
pub const TAB_GROUPS_FILENAME: &str = "tab-groups.json";
/// Dedicated local state filename for persisted client window geometry and state.
pub const WINDOW_STATE_FILENAME: &str = "window-state.json";
/// Dedicated local state filename for persisted server workspace layout and session metadata.
pub const WORKSPACE_STATE_FILENAME: &str = "workspace-state.json";
/// Dedicated local state filename for persisted OSC 7577 program resume records.
pub const RESUME_RECORDS_FILENAME: &str = "resume-records.json";
/// Dedicated temporary directory name for PNG files injected from clipboard images.
pub const CLIPBOARD_IMAGES_DIRNAME: &str = "clipboard-images";
/// Dedicated temporary directory name for plain-text snapshots opened in external editors.
pub const EDITOR_SNAPSHOTS_DIRNAME: &str = "editor-snapshots";
/// Dedicated temporary directory name for downloaded and verified update packages.
pub const UPDATES_DIRNAME: &str = "updates";
/// Dedicated runtime directory name for materialized automatic shell integration scripts.
pub const SHELL_INTEGRATION_DIRNAME: &str = "shell-integration";

/// Resolves Harbor's configuration path without creating directories or files.
pub fn default_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".harbor").join("config.toml"))
}

/// Resolves the default session launch directory: the user's home directory
/// when available and accessible, otherwise the inherited process directory.
pub fn default_launch_directory() -> std::io::Result<PathBuf> {
    default_launch_directory_with(dirs::home_dir())
}

pub(crate) fn default_launch_directory_with(home: Option<PathBuf>) -> std::io::Result<PathBuf> {
    if let Some(home) = home.filter(|path| path.is_absolute() && path.is_dir()) {
        return Ok(home);
    }
    std::env::current_dir()
}

/// Returns the executable's parent directory when `harbor.portable` sits beside it.
pub fn portable_dir_for(executable: Option<&Path>) -> Option<&Path> {
    executable
        .and_then(Path::parent)
        .filter(|directory| directory.join(PORTABLE_MARKER).is_file())
}

/// Resolves Harbor's tab-group state path (`<exe_dir>/tab-groups.json` in
/// Portable Mode, otherwise `~/.harbor/tab-groups.json`) without creating files.
pub fn default_tab_groups_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let home = dirs::home_dir();
    tab_groups_path_with(executable.as_deref(), home.as_deref())
}

/// Resolves Harbor's tab-group state path from explicit executable and home paths.
pub fn tab_groups_path_with(executable: Option<&Path>, home_dir: Option<&Path>) -> Option<PathBuf> {
    state_file_path_with(executable, home_dir, None, TAB_GROUPS_FILENAME)
}

/// Resolves `tab-groups.json` inside `config_dir`, isolating dev/named instances
/// under `<config_dir>/instances/<instance_key>/tab-groups.json`.
pub fn tab_groups_path_in_dir(config_dir: &Path, instance_key: Option<&str>) -> PathBuf {
    state_file_path_in_dir(config_dir, instance_key, TAB_GROUPS_FILENAME)
}

/// Resolves Harbor's window-state path (`<exe_dir>/window-state.json` in Portable Mode,
/// `<base>/instances/<instance_key>/window-state.json` for dev/named instances,
/// or `~/.harbor/window-state.json` in Installed mode) without creating files.
pub fn default_window_state_path(instance_key: Option<&str>) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let home = dirs::home_dir();
    window_state_path_with(executable.as_deref(), home.as_deref(), instance_key)
}

/// Resolves Harbor's window-state path from explicit executable, home, and optional instance key.
pub fn window_state_path_with(
    executable: Option<&Path>,
    home_dir: Option<&Path>,
    instance_key: Option<&str>,
) -> Option<PathBuf> {
    state_file_path_with(executable, home_dir, instance_key, WINDOW_STATE_FILENAME)
}

/// Resolves `window-state.json` inside `config_dir`, isolating dev/named instances
/// under `<config_dir>/instances/<instance_key>/window-state.json`.
pub fn window_state_path_in_dir(config_dir: &Path, instance_key: Option<&str>) -> PathBuf {
    state_file_path_in_dir(config_dir, instance_key, WINDOW_STATE_FILENAME)
}

/// Resolves `workspace-state.json` inside `config_dir`, isolating dev/named instances
/// under `<config_dir>/instances/<instance_key>/workspace-state.json`.
pub fn workspace_state_path_in_dir(config_dir: &Path, instance_key: Option<&str>) -> PathBuf {
    state_file_path_in_dir(config_dir, instance_key, WORKSPACE_STATE_FILENAME)
}

/// Resolves Harbor's shell-integration script directory (`<exe_dir>/shell-integration` in
/// Portable Mode, `<base>/instances/<instance_key>/shell-integration` for dev/named instances,
/// or `~/.harbor/shell-integration` in Installed mode) without creating directories or files.
pub fn default_shell_integration_dir(instance_key: Option<&str>) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let home = dirs::home_dir();
    state_file_path_with(
        executable.as_deref(),
        home.as_deref(),
        instance_key,
        SHELL_INTEGRATION_DIRNAME,
    )
}

/// Resolves `shell-integration` inside `config_dir`, isolating dev/named instances
/// under `<config_dir>/instances/<instance_key>/shell-integration`.
pub fn shell_integration_dir_in_dir(config_dir: &Path, instance_key: Option<&str>) -> PathBuf {
    state_file_path_in_dir(config_dir, instance_key, SHELL_INTEGRATION_DIRNAME)
}

/// Resolves Harbor's program resume records path (`<exe_dir>/resume-records.json` in
/// Portable Mode, otherwise `~/.harbor/resume-records.json`) without creating files.
pub fn default_resume_records_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let home = dirs::home_dir();
    resume_records_path_with(executable.as_deref(), home.as_deref())
}

/// Resolves Harbor's program resume records path from explicit executable and home paths.
pub fn resume_records_path_with(
    executable: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    state_file_path_with(executable, home_dir, None, RESUME_RECORDS_FILENAME)
}

/// Resolves `resume-records.json` inside `config_dir`, isolating non-portable dev/named instances
/// under `<config_dir>/instances/<instance_key>/resume-records.json`.
pub fn resume_records_path_in_dir(config_dir: &Path, instance_key: Option<&str>) -> PathBuf {
    state_file_path_in_dir(config_dir, instance_key, RESUME_RECORDS_FILENAME)
}

/// Resolves Harbor's bounded clipboard-images temporary directory:
/// `<portable_dir>/tmp/clipboard-images` in Portable Mode, otherwise
/// `<temp_dir>/harbor/clipboard-images`, isolated under `instances/<instance_key>/`
/// for dev/named instances.
pub fn default_clipboard_images_dir(instance_key: Option<&str>) -> PathBuf {
    let executable = std::env::current_exe().ok();
    let temp_dir = std::env::temp_dir();
    clipboard_images_dir_with(executable.as_deref(), &temp_dir, instance_key)
}

/// Resolves Harbor's clipboard-images directory from explicit executable, temp dir,
/// and optional instance key.
pub fn clipboard_images_dir_with(
    executable: Option<&Path>,
    temp_dir: &Path,
    instance_key: Option<&str>,
) -> PathBuf {
    temp_subdir_with(executable, temp_dir, instance_key, CLIPBOARD_IMAGES_DIRNAME)
}

/// Resolves Harbor's bounded external-editor snapshot temporary directory:
/// `<portable_dir>/tmp/editor-snapshots` in Portable Mode, otherwise
/// `<temp_dir>/harbor/editor-snapshots`, isolated under `instances/<instance_key>/`
/// for dev/named instances.
pub fn default_editor_snapshots_dir(instance_key: Option<&str>) -> PathBuf {
    let executable = std::env::current_exe().ok();
    let temp_dir = std::env::temp_dir();
    editor_snapshots_dir_with(executable.as_deref(), &temp_dir, instance_key)
}

/// Resolves Harbor's external-editor snapshot directory from explicit executable, temp dir,
/// and optional instance key.
pub fn editor_snapshots_dir_with(
    executable: Option<&Path>,
    temp_dir: &Path,
    instance_key: Option<&str>,
) -> PathBuf {
    temp_subdir_with(executable, temp_dir, instance_key, EDITOR_SNAPSHOTS_DIRNAME)
}

/// Resolves Harbor's isolated update-staging temporary directory:
/// `<portable_dir>/tmp/updates` in Portable Mode, otherwise
/// `<temp_dir>/harbor/updates`, isolated under `instances/<instance_key>/`
/// for dev/named instances.
pub fn default_updates_dir(instance_key: Option<&str>) -> PathBuf {
    let executable = std::env::current_exe().ok();
    let temp_dir = std::env::temp_dir();
    updates_dir_with(executable.as_deref(), &temp_dir, instance_key)
}

/// Resolves Harbor's update-staging directory from explicit executable, temp dir,
/// and optional instance key.
pub fn updates_dir_with(
    executable: Option<&Path>,
    temp_dir: &Path,
    instance_key: Option<&str>,
) -> PathBuf {
    temp_subdir_with(executable, temp_dir, instance_key, UPDATES_DIRNAME)
}

fn temp_subdir_with(
    executable: Option<&Path>,
    temp_dir: &Path,
    instance_key: Option<&str>,
    dirname: &str,
) -> PathBuf {
    let base = if let Some(directory) = portable_dir_for(executable) {
        directory.join("tmp")
    } else {
        temp_dir.join("harbor")
    };
    state_file_path_in_dir(&base, instance_key, dirname)
}

/// Returns whether Harbor is running in portable configuration mode
/// (`harbor.portable` marker beside the executable).
pub fn is_portable_mode() -> bool {
    let executable = std::env::current_exe().ok();
    portable_dir_for(executable.as_deref()).is_some()
}

fn state_file_path_with(
    executable: Option<&Path>,
    home_dir: Option<&Path>,
    instance_key: Option<&str>,
    filename: &str,
) -> Option<PathBuf> {
    if let Some(directory) = portable_dir_for(executable) {
        return Some(state_file_path_in_dir(directory, instance_key, filename));
    }
    home_dir.map(|home| state_file_path_in_dir(&home.join(".harbor"), instance_key, filename))
}

fn state_file_path_in_dir(
    config_dir: &Path,
    instance_key: Option<&str>,
    filename: &str,
) -> PathBuf {
    if let Some(key) = instance_key.map(str::trim).filter(|k| !k.is_empty()) {
        return config_dir.join("instances").join(key).join(filename);
    }
    config_dir.join(filename)
}

pub(crate) fn config_path(
    executable: Option<&Path>,
    home_path: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(directory) = portable_dir_for(executable) {
        return Some(directory.join(PORTABLE_CONFIG));
    }
    home_path()
}

/// Expands a leading `~`, `~/...`, or `~\...` path segment against the user's home directory.
pub fn expand_tilde_path(raw: &str) -> Result<PathBuf, &'static str> {
    expand_tilde_path_with(raw, dirs::home_dir().as_deref())
}

/// Expands a leading `~`, `~/...`, or `~\...` path segment against an explicit home directory.
pub fn expand_tilde_path_with(raw: &str, home: Option<&Path>) -> Result<PathBuf, &'static str> {
    expand_tilde(PathBuf::from(raw), home)
}

/// Validates and expands a user-supplied absolute or `~`-prefixed directory string.
pub fn validate_directory_string(
    raw: &str,
    expand: impl FnOnce(&str) -> Result<PathBuf, &'static str>,
) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("directory is empty");
    }
    if trimmed.contains('\0') {
        return Err("directory contains NUL");
    }
    let expanded = expand(trimmed)?;
    if !expanded.is_absolute() {
        return Err("must be an absolute path or start with '~'");
    }
    if !expanded.is_dir() {
        return Err("does not exist or is not a directory");
    }
    Ok(expanded)
}

fn expand_tilde(directory: PathBuf, home: Option<&Path>) -> Result<PathBuf, &'static str> {
    let Some(raw) = directory.to_str() else {
        return Ok(directory);
    };
    if raw == "~" {
        return home
            .map(Path::to_path_buf)
            .ok_or("could not resolve the user home directory");
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let home = home.ok_or("could not resolve the user home directory")?;
        let rest = rest.trim_start_matches(['/', '\\']);
        return Ok(if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        });
    }
    Ok(directory)
}

pub(crate) fn resolve_directory_with_tilde(
    directory: PathBuf,
    path: &Path,
    home: Option<&Path>,
) -> Result<PathBuf, &'static str> {
    let expanded = expand_tilde(directory, home)?;
    resolve_directory(expanded, path)
}

pub(crate) fn resolve_directory(directory: PathBuf, path: &Path) -> Result<PathBuf, &'static str> {
    let base = std::path::absolute(path).map_err(|_| "could not resolve configuration path")?;
    let directory = if directory.is_absolute() {
        directory
    } else {
        base.parent()
            .ok_or("configuration path has no parent")?
            .join(directory)
    };
    if !directory.is_absolute() {
        return Err("must resolve to an absolute path");
    }
    let metadata = fs::metadata(&directory)
        .map_err(|_| "could not inspect directory (missing, invalid or inaccessible)")?;
    if !metadata.is_dir() {
        return Err("is not a directory");
    }
    Ok(directory)
}
