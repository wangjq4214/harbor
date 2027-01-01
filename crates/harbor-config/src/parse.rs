//! TOML settings parsing, startup recovery, and strict live-reload validation.

use std::{
    fs,
    path::{Path, PathBuf},
};

use toml::Value;

use crate::{
    Diagnostic, DiagnosticLevel, ProjectEnvironment, Settings, SettingsLoad,
    paths::{config_path, default_config_path, resolve_directory, resolve_directory_with_tilde},
    profiles, shells,
};

mod colors;
mod helpers;
mod keybindings;
mod sections;
mod shell;

use colors::parse_colors;
pub(crate) use helpers::{
    error, non_empty_string, parse_environment_table, parse_string_array_no_nul,
    strip_recovery_suffix,
};
use helpers::{parse_error_location, warn_unknown};
use keybindings::parse_keybindings;
use sections::{
    parse_appearance, parse_clipboard, parse_cursor, parse_editor, parse_font, parse_gpu,
    parse_history, parse_resume, parse_update, parse_workspace,
};
use shell::parse_shell;
pub(crate) use shell::{ShellLaunchPolicy, parse_exit_behavior, resolve_shell_launch};

/// Loads startup settings from the portable directory when marked, otherwise
/// from Harbor's default per-user path.
pub fn load() -> SettingsLoad {
    load_with_path().1
}

/// Resolves the configuration source once and returns it with startup settings.
/// Consumers must retain this path for watching, reloads and diagnostics.
pub fn load_with_path() -> (Option<PathBuf>, SettingsLoad) {
    let executable = std::env::current_exe().ok();
    let path = config_path(executable.as_deref(), default_config_path);
    let loaded = match path.as_ref() {
        Some(path) => load_from_path(path),
        None => SettingsLoad::defaults("could not resolve the user home directory"),
    };
    (path, loaded)
}

/// Loads startup settings from an injectable path.
pub fn load_from_path(path: impl AsRef<Path>) -> SettingsLoad {
    let path = path.as_ref();
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SettingsLoad {
                settings: Settings::default(),
                diagnostics: Vec::new(),
            };
        }
        Err(error) => {
            return SettingsLoad::defaults(format!(
                "could not read settings {}: {error}",
                path.display()
            ));
        }
    };
    match toml::from_str::<Value>(&source) {
        Ok(document) => parse_document_at(document, path),
        Err(error) => SettingsLoad::defaults(format!(
            "could not parse settings {}: {}",
            path.display(),
            parse_error_location(&error, &source)
        )),
    }
}

/// A rejected live candidate. No fallback settings are exposed to the caller.
#[derive(Clone, Debug, PartialEq)]
pub struct CandidateError {
    pub path: PathBuf,
    /// Preserves absence separately from parse/validation/read failures.
    pub io_kind: Option<std::io::ErrorKind>,
    pub diagnostics: Vec<Diagnostic>,
}

impl std::fmt::Display for CandidateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: ", self.path.display())?;
        for (index, diagnostic) in self.diagnostics.iter().enumerate() {
            if index != 0 {
                write!(f, "; ")?;
            }
            write!(f, "{}", diagnostic.message)?;
        }
        Ok(())
    }
}

impl std::error::Error for CandidateError {}

/// Read a complete document for manual reload. Startup recovery remains separate.
/// Command/key semantics must additionally be validated by the application.
pub fn load_candidate_from_path(path: impl AsRef<Path>) -> Result<SettingsLoad, CandidateError> {
    let path = path.as_ref();
    let source = fs::read_to_string(path).map_err(|err| CandidateError {
        path: path.to_owned(),
        io_kind: Some(err.kind()),
        diagnostics: vec![error(format!("could not read settings: {err}"))],
    })?;
    candidate_from_source(path, &source)
}

/// Validate a staged document without publishing or touching its selected path.
pub fn candidate_from_source(path: &Path, source: &str) -> Result<SettingsLoad, CandidateError> {
    let reject = |message: String| CandidateError {
        path: path.to_owned(),
        io_kind: None,
        diagnostics: vec![error(message)],
    };
    let document = toml::from_str::<Value>(source).map_err(|err| {
        reject(format!(
            "could not parse settings: {}",
            parse_error_location(&err, source)
        ))
    })?;
    let parsed = parse_document_at(document, path);
    if parsed
        .diagnostics
        .iter()
        .any(|d| d.level == DiagnosticLevel::Error)
    {
        let diagnostics = parsed
            .diagnostics
            .into_iter()
            .map(|mut d| {
                // These shared validators describe startup fallback. Live rejection
                // must not suggest that fallback settings were installed.
                if d.level == DiagnosticLevel::Error {
                    d.message = strip_recovery_suffix(&d.message).to_owned();
                }
                d
            })
            .collect();
        Err(CandidateError {
            path: path.to_owned(),
            io_kind: None,
            diagnostics,
        })
    } else {
        Ok(parsed)
    }
}

fn parse_document_at(document: Value, path: &Path) -> SettingsLoad {
    parse_document_at_with_home(document, path, dirs::home_dir().as_deref())
}

pub(crate) fn parse_document_at_with_home(
    document: Value,
    path: &Path,
    home: Option<&Path>,
) -> SettingsLoad {
    let mut loaded = parse_document(document);
    if let Some(directory) = loaded.settings.shell.directory.take() {
        match resolve_directory_with_tilde(directory, path, home) {
            Ok(directory) => loaded.settings.shell.directory = Some(directory),
            Err(reason) => loaded.diagnostics.push(error(format!(
                "shell.directory: {reason}; using default directory"
            ))),
        }
    }
    loaded.settings.profiles.retain(|_, profile| {
        if let Some(project) = &mut profile.project
            && matches!(project.environment, ProjectEnvironment::LocalPwsh)
            && resolve_directory(PathBuf::from(&project.directory), path).is_err()
        {
            loaded.diagnostics.push(error(
                "profiles.project.directory is unavailable; profile unavailable",
            ));
            return false;
        }
        let Some(directory) = profile.launch.directory.take() else {
            return true;
        };
        match resolve_directory_with_tilde(directory, path, home) {
            Ok(directory) => {
                profile.launch.directory = Some(directory);
                true
            }
            Err(reason) => {
                loaded.diagnostics.push(error(format!(
                    "profiles.directory: {reason}; profile unavailable"
                )));
                false
            }
        }
    });
    loaded
}

pub(crate) fn parse_document(document: Value) -> SettingsLoad {
    let mut diagnostics = Vec::new();
    let Some(root) = document.as_table() else {
        return SettingsLoad::defaults("settings document must be a TOML table");
    };
    warn_unknown(
        root,
        &[
            "font",
            "cursor",
            "gpu",
            "shells",
            "shell",
            "profiles",
            "colors",
            "appearance",
            "keybindings",
            "clipboard",
            "editor",
            "resume",
            "history",
            "workspace",
            "update",
        ],
        "",
        &mut diagnostics,
    );

    let mut settings = Settings::default();
    parse_font(root.get("font"), &mut settings.font, &mut diagnostics);
    parse_cursor(root.get("cursor"), &mut settings.cursor, &mut diagnostics);
    parse_gpu(root.get("gpu"), &mut settings.gpu, &mut diagnostics);
    parse_history(root.get("history"), &mut settings.history, &mut diagnostics);
    settings.shells = shells::parse(root.get("shells"), &mut diagnostics);
    parse_shell(
        root.get("shell"),
        &settings.shells,
        &mut settings.shell,
        &mut diagnostics,
    );
    settings.profiles = profiles::parse(root.get("profiles"), &settings.shells, &mut diagnostics);
    parse_clipboard(
        root.get("clipboard"),
        &mut settings.clipboard,
        &mut diagnostics,
    );
    settings.editor = parse_editor(root.get("editor"), &mut diagnostics);
    parse_workspace(
        root.get("workspace"),
        &mut settings.workspace,
        &mut diagnostics,
    );
    parse_update(root.get("update"), &mut settings.update, &mut diagnostics);
    parse_resume(root.get("resume"), &mut settings.resume, &mut diagnostics);
    parse_appearance(
        root.get("appearance"),
        &mut settings.appearance,
        &mut diagnostics,
    );
    parse_keybindings(
        root.get("keybindings"),
        &mut settings.keybindings,
        &mut diagnostics,
    );
    if let Some(colors) = root.get("colors") {
        match parse_colors(colors, &mut diagnostics) {
            Some(palette) => settings.colors = palette,
            None => diagnostics.push(error("colors: invalid palette; using all defaults")),
        }
    }

    SettingsLoad {
        settings,
        diagnostics,
    }
}
