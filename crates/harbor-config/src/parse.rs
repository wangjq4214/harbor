//! TOML settings parsing, startup recovery, and strict live-reload validation.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use toml::{Table, Value};

use crate::{
    AccessibilityOverride, AppearanceMode, AppearanceSettings, ClipboardSettings, CursorSettings,
    CursorShape, DEFAULT_UI_FONT_SIZE, Diagnostic, DiagnosticLevel, EditorSettings, FONT_SIZE,
    FONT_SIZE_MAX, FONT_SIZE_MIN, FontSettings, GpuPreference, GpuSettings, HistoryLimits,
    Osc52WritePolicy, Palette, ProjectEnvironment, RawKeybinding, RawKeybindings, ResumePolicy,
    ResumeSettings, Rgba, Settings, SettingsLoad, ShellDefinition, ShellId, ShellSettings,
    TrustedProgramRule, UI_FONT_SIZE_MAX, UI_FONT_SIZE_MIN, UiFontSettings, UnfocusedCursorStyle,
    UpdateChannel, UpdateSettings, WorkspaceSettings,
    paths::{config_path, default_config_path, resolve_directory, resolve_directory_with_tilde},
    profiles,
    resume::is_path_like_program,
    shells,
};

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

pub(crate) fn strip_recovery_suffix(message: &str) -> &str {
    for suffix in [
        "; using",
        "; profile unavailable",
        "; profiles unavailable",
        "; shell unavailable",
        "; shells unavailable",
        "; ignoring",
    ] {
        if let Some(pos) = message.find(suffix) {
            return &message[..pos];
        }
    }
    message
}

// Never format the TOML error: it contains source snippets and sometimes values.
fn parse_error_location(error: &toml::de::Error, source: &str) -> String {
    match error.span() {
        Some(span) => {
            let prefix = &source.as_bytes()[..span.start.min(source.len())];
            let line = prefix.iter().filter(|&&byte| byte == b'\n').count() + 1;
            let column = prefix
                .iter()
                .rposition(|&byte| byte == b'\n')
                .map_or(prefix.len() + 1, |last| prefix.len() - last);
            format!("invalid TOML at line {line}, column {column} (source omitted)")
        }
        None => "invalid TOML (source omitted)".to_owned(),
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

#[cfg(windows)]
fn environment_names_equal(a: &str, b: &str) -> bool {
    crate::eq_ignore_case_ordinal(a, b)
}

#[cfg(not(windows))]
fn environment_names_equal(a: &str, b: &str) -> bool {
    a == b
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

fn parse_cursor(
    value: Option<&Value>,
    settings: &mut CursorSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("cursor must be a table; using cursor defaults"));
        return;
    };
    warn_unknown(
        table,
        &["shape", "blink", "unfocused"],
        "cursor",
        diagnostics,
    );
    if let Some(value) = table.get("shape") {
        match value.as_str() {
            Some("block") => settings.shape = CursorShape::Block,
            Some("underline") => settings.shape = CursorShape::Underline,
            Some("bar") => settings.shape = CursorShape::Bar,
            _ => diagnostics.push(error(
                "cursor.shape must be block, underline, or bar; using block",
            )),
        }
    }
    if let Some(value) = table.get("blink") {
        match value.as_bool() {
            Some(blink) => settings.blink = blink,
            None => diagnostics.push(error("cursor.blink must be a boolean; using true")),
        }
    }
    if let Some(value) = table.get("unfocused") {
        match value.as_str() {
            Some("hidden") => settings.unfocused = UnfocusedCursorStyle::Hidden,
            Some("hollow") => settings.unfocused = UnfocusedCursorStyle::Hollow,
            _ => diagnostics.push(error(
                "cursor.unfocused must be hidden or hollow; using hidden",
            )),
        }
    }
}

fn parse_gpu(value: Option<&Value>, settings: &mut GpuSettings, diagnostics: &mut Vec<Diagnostic>) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("gpu must be a table; using gpu defaults"));
        return;
    };
    warn_unknown(table, &["preference"], "gpu", diagnostics);
    if let Some(value) = table.get("preference") {
        match value.as_str() {
            Some("auto") => settings.preference = GpuPreference::Auto,
            Some("low-power") => settings.preference = GpuPreference::LowPower,
            Some("high-performance") => settings.preference = GpuPreference::HighPerformance,
            _ => diagnostics.push(error(
                "gpu.preference must be auto, low-power, or high-performance; using auto",
            )),
        }
    }
}

fn parse_update(
    value: Option<&Value>,
    settings: &mut UpdateSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("update must be a table; using update defaults"));
        return;
    };
    warn_unknown(
        table,
        &["channel", "check", "check_interval_hours"],
        "update",
        diagnostics,
    );
    if let Some(value) = table.get("channel") {
        match value.as_str() {
            Some("auto") => settings.channel = UpdateChannel::Auto,
            Some("stable") => settings.channel = UpdateChannel::Stable,
            Some("nightly") => settings.channel = UpdateChannel::Nightly,
            _ => diagnostics.push(error(
                "update.channel must be auto, stable, or nightly; using auto",
            )),
        }
    }
    if let Some(value) = table.get("check") {
        match value.as_bool() {
            Some(check) => settings.check = check,
            None => diagnostics.push(error("update.check must be a boolean; using true")),
        }
    }
    if let Some(value) = table.get("check_interval_hours") {
        match value.as_integer().and_then(|v| u32::try_from(v).ok()) {
            Some(hours)
                if (UpdateSettings::MIN_CHECK_INTERVAL_HOURS
                    ..=UpdateSettings::MAX_CHECK_INTERVAL_HOURS)
                    .contains(&hours) =>
            {
                settings.check_interval_hours = hours;
            }
            _ => diagnostics.push(error(format!(
                "update.check_interval_hours must be an integer in {}..={}; using {}",
                UpdateSettings::MIN_CHECK_INTERVAL_HOURS,
                UpdateSettings::MAX_CHECK_INTERVAL_HOURS,
                UpdateSettings::DEFAULT_CHECK_INTERVAL_HOURS
            ))),
        }
    }
}

fn parse_workspace(
    value: Option<&Value>,
    settings: &mut WorkspaceSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("workspace must be a table; using defaults"));
        return;
    };
    warn_unknown(table, &["restore_session"], "workspace", diagnostics);
    if let Some(value) = table.get("restore_session") {
        match value.as_bool() {
            Some(restore_session) => settings.restore_session = restore_session,
            None => diagnostics.push(error(
                "workspace.restore_session must be a boolean; using default (false)",
            )),
        }
    }
}

fn parse_history(
    value: Option<&Value>,
    settings: &mut HistoryLimits,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("history must be a table; using history defaults"));
        return;
    };
    warn_unknown(table, &["max_rows", "max_bytes"], "history", diagnostics);
    for (key, target, maximum) in [
        ("max_rows", &mut settings.max_rows, HistoryLimits::MAX_ROWS),
        (
            "max_bytes",
            &mut settings.max_bytes,
            HistoryLimits::MAX_BYTES,
        ),
    ] {
        if let Some(value) = table.get(key) {
            match value
                .as_integer()
                .and_then(|v| usize::try_from(v).ok())
                .filter(|v| *v <= maximum)
            {
                Some(value) => *target = value,
                None => diagnostics.push(error(format!(
                    "history.{key} must be an integer from 0 to {maximum}; using default"
                ))),
            }
        }
    }
}

fn parse_clipboard(
    value: Option<&Value>,
    settings: &mut ClipboardSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("clipboard must be a table; using clipboard defaults"));
        return;
    };
    warn_unknown(
        table,
        &["osc52_write", "paste_image_path"],
        "clipboard",
        diagnostics,
    );
    if let Some(value) = table.get("osc52_write") {
        match value.as_str() {
            Some("allow") => settings.osc52_write = Osc52WritePolicy::Allow,
            Some("deny") => settings.osc52_write = Osc52WritePolicy::Deny,
            Some("confirm") => settings.osc52_write = Osc52WritePolicy::Confirm,
            _ => diagnostics.push(error(
                "clipboard.osc52_write must be allow, deny, or confirm; using allow",
            )),
        }
    }
    if let Some(value) = table.get("paste_image_path") {
        match value.as_bool() {
            Some(enabled) => settings.paste_image_path = enabled,
            None => diagnostics.push(error(
                "clipboard.paste_image_path must be a boolean; using true",
            )),
        }
    }
}

fn parse_editor(
    value: Option<&Value>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<EditorSettings> {
    let value = value?;
    let Some(table) = value.as_table() else {
        diagnostics.push(error("editor must be a table; using default editor"));
        return None;
    };
    let start = diagnostics.len();
    warn_unknown(table, &["program", "args"], "editor", diagnostics);
    let program = match table.get("program") {
        None => {
            diagnostics.push(error("editor.program is required; using default editor"));
            None
        }
        Some(value) => match non_empty_string(value)
            .filter(|p| !p.contains('\0') && !p.contains('\r') && !p.contains('\n'))
        {
            Some(program) => Some(program.to_owned()),
            None => {
                diagnostics.push(error(
                    "editor.program must be a non-empty string without NUL or line breaks; using default editor",
                ));
                None
            }
        },
    };
    let args = match table.get("args") {
        None => Vec::new(),
        Some(value) => match parse_string_array_no_nul(value) {
            Some(args) => args,
            None => {
                diagnostics.push(error(
                    "editor.args must be an array of strings without NUL; using default editor",
                ));
                Vec::new()
            }
        },
    };
    if diagnostics[start..]
        .iter()
        .all(|d| d.level != DiagnosticLevel::Error)
    {
        Some(EditorSettings {
            program: program.expect("validated editor.program"),
            args,
        })
    } else {
        None
    }
}

fn parse_resume(
    value: Option<&Value>,
    settings: &mut ResumeSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("resume must be a table; using default resume policy"));
        return;
    };
    warn_unknown(
        table,
        &["policy", "allow_elevated", "trusted_programs"],
        "resume",
        diagnostics,
    );
    if let Some(value) = table.get("policy") {
        match value.as_str() {
            Some("confirm") => settings.policy = ResumePolicy::Confirm,
            Some("allowlist") => settings.policy = ResumePolicy::Allowlist,
            Some("deny") => settings.policy = ResumePolicy::Deny,
            _ => diagnostics.push(error(
                "resume.policy must be \"confirm\", \"allowlist\", or \"deny\"; using \"confirm\"",
            )),
        }
    }
    if let Some(value) = table.get("allow_elevated") {
        match value.as_bool() {
            Some(enabled) => settings.allow_elevated = enabled,
            None => diagnostics.push(error(
                "resume.allow_elevated must be a boolean; using false",
            )),
        }
    }
    if let Some(value) = table.get("trusted_programs") {
        match parse_trusted_programs(value) {
            Ok(rules) => settings.trusted_programs = rules,
            Err(message) => {
                diagnostics.push(error(format!("{message}; using empty trusted_programs")))
            }
        }
    }
}

fn parse_trusted_programs(value: &Value) -> Result<Vec<TrustedProgramRule>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "resume.trusted_programs must be an array".to_owned())?;
    let mut rules = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let rule = parse_trusted_program_entry(item)
            .map_err(|reason| format!("resume.trusted_programs[{index}] {reason}"))?;
        rules.push(rule);
    }
    Ok(rules)
}

fn parse_trusted_program_entry(value: &Value) -> Result<TrustedProgramRule, String> {
    if let Some(program) = value.as_str() {
        let program = validate_trusted_program_name(program)?;
        return Ok(TrustedProgramRule {
            program,
            allowed_args: None,
        });
    }
    let table = value
        .as_table()
        .ok_or_else(|| "must be a program name string or rule table".to_owned())?;
    if let Some(unknown) = table
        .keys()
        .find(|key| !matches!(key.as_str(), "program" | "allowed_args"))
    {
        return Err(format!("contains unknown key `{unknown}`"));
    }
    let program = table
        .get("program")
        .and_then(Value::as_str)
        .ok_or_else(|| "requires a string `program` field".to_owned())?;
    let program = validate_trusted_program_name(program)?;
    let allowed_args = match table.get("allowed_args") {
        None => None,
        Some(value) => {
            let items = value
                .as_array()
                .ok_or_else(|| "field `allowed_args` must be an array of strings".to_owned())?;
            let mut allowed = Vec::with_capacity(items.len());
            for item in items {
                let arg = item
                    .as_str()
                    .ok_or_else(|| "field `allowed_args` must contain only strings".to_owned())?;
                if arg.chars().any(char::is_control) {
                    return Err(
                        "field `allowed_args` must not contain control characters or NUL"
                            .to_owned(),
                    );
                }
                allowed.push(arg.to_owned());
            }
            Some(allowed)
        }
    };
    Ok(TrustedProgramRule {
        program,
        allowed_args,
    })
}

fn validate_trusted_program_name(raw: &str) -> Result<String, &'static str> {
    if raw.chars().any(char::is_control) {
        return Err("program must not contain control characters or NUL");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("program must be a non-empty string");
    }
    if !is_path_like_program(trimmed) && trimmed.starts_with('-') {
        return Err("bare program name must not start with '-'");
    }
    Ok(trimmed.to_owned())
}

fn parse_appearance(
    value: Option<&Value>,
    settings: &mut AppearanceSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error(
            "appearance must be a table; using appearance defaults",
        ));
        return;
    };
    warn_unknown(
        table,
        &["mode", "reduced_transparency", "reduced_motion"],
        "appearance",
        diagnostics,
    );

    if let Some(value) = table.get("mode") {
        match value.as_str() {
            Some("system") => settings.mode = AppearanceMode::System,
            Some("dark") => settings.mode = AppearanceMode::Dark,
            Some("light") => settings.mode = AppearanceMode::Light,
            Some("high-contrast") => settings.mode = AppearanceMode::HighContrast,
            _ => diagnostics.push(error(
                "appearance.mode must be system, dark, light, or high-contrast; using system",
            )),
        }
    }

    for (key, target) in [
        ("reduced_transparency", &mut settings.reduced_transparency),
        ("reduced_motion", &mut settings.reduced_motion),
    ] {
        if let Some(value) = table.get(key) {
            match parse_accessibility_override(value) {
                Some(parsed) => *target = parsed,
                None => diagnostics.push(error(format!(
                    "appearance.{key} must be \"system\", true, or false; using system"
                ))),
            }
        }
    }
}

fn parse_accessibility_override(value: &Value) -> Option<AccessibilityOverride> {
    if let Some(enabled) = value.as_bool() {
        return Some(if enabled {
            AccessibilityOverride::Enabled
        } else {
            AccessibilityOverride::Disabled
        });
    }
    match value.as_str() {
        Some("system") => Some(AccessibilityOverride::System),
        _ => None,
    }
}

fn parse_font(
    value: Option<&Value>,
    settings: &mut FontSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("font must be a table; using font defaults"));
        return;
    };
    warn_unknown(
        table,
        &["family", "size", "fallback", "ui"],
        "font",
        diagnostics,
    );

    if let Some(value) = table.get("family") {
        match non_empty_string(value).filter(|family| !family.contains('\0')) {
            Some(family) => settings.family = Some(family.to_owned()),
            None => diagnostics.push(error(
                "font.family must be a non-empty string without NUL; using system selection",
            )),
        }
    }
    if let Some(value) = table.get("size") {
        let size = value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64));
        let range = f64::from(FONT_SIZE_MIN)..=f64::from(FONT_SIZE_MAX);
        match size.filter(|size| size.is_finite() && range.contains(size)) {
            Some(size) => settings.size = size as f32,
            None => diagnostics.push(error(format!(
                "font.size must be a finite number from {} to {}; using {}",
                FONT_SIZE_MIN as u32, FONT_SIZE_MAX as u32, FONT_SIZE as u32
            ))),
        }
    }
    if let Some(value) = table.get("fallback") {
        match parse_font_fallback(value, "font.fallback") {
            Ok(fallback) => settings.fallback = fallback,
            Err(message) => diagnostics.push(error(format!("{message}; using empty fallback"))),
        }
    }
    parse_ui_font(table.get("ui"), &mut settings.ui, diagnostics);
}

fn parse_ui_font(
    value: Option<&Value>,
    settings: &mut UiFontSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("font.ui must be a table; using UI font defaults"));
        return;
    };
    warn_unknown(
        table,
        &["family", "size", "fallback"],
        "font.ui",
        diagnostics,
    );

    if let Some(value) = table.get("family") {
        match non_empty_string(value).filter(|family| !family.contains('\0')) {
            Some(family) => settings.family = Some(family.to_owned()),
            None => diagnostics.push(error(
                "font.ui.family must be a non-empty string without NUL; using system UI selection",
            )),
        }
    }
    if let Some(value) = table.get("size") {
        let size = value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64));
        let range = f64::from(UI_FONT_SIZE_MIN)..=f64::from(UI_FONT_SIZE_MAX);
        match size.filter(|size| size.is_finite() && range.contains(size)) {
            Some(size) => settings.size = size as f32,
            None => diagnostics.push(error(format!(
                "font.ui.size must be a finite number from {} to {}; using {}",
                UI_FONT_SIZE_MIN as u32, UI_FONT_SIZE_MAX as u32, DEFAULT_UI_FONT_SIZE as u32
            ))),
        }
    }
    if let Some(value) = table.get("fallback") {
        match parse_font_fallback(value, "font.ui.fallback") {
            Ok(fallback) => settings.fallback = fallback,
            Err(message) => diagnostics.push(error(format!("{message}; using empty fallback"))),
        }
    }
}

fn parse_font_fallback(value: &Value, path: &str) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("{path} must be an array of non-empty strings"))?;
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    let mut result = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let family = non_empty_string(item)
            .filter(|family| !family.contains('\0'))
            .ok_or_else(|| format!("{path}[{index}] must be a non-empty string without NUL"))?;
        if seen.insert(family.to_lowercase()) {
            result.push(family.to_owned());
        }
    }
    Ok(result)
}

pub(crate) struct ShellLaunchPolicy {
    pub(crate) section: &'static str,
    pub(crate) include_fallback: bool,
    pub(crate) require_program_or_shell: bool,
    pub(crate) unavailable_suffix: &'static str,
    pub(crate) args_fallback: Option<&'static str>,
}

pub(crate) fn resolve_shell_launch(
    table: &Table,
    shells: &BTreeMap<ShellId, ShellDefinition>,
    policy: ShellLaunchPolicy,
    settings: &mut ShellSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let section = policy.section;
    let launch_env = parse_environment_field(table, section, policy.include_fallback, diagnostics);
    parse_directory_field(
        table,
        section,
        policy.include_fallback,
        &mut settings.directory,
        diagnostics,
    );

    let has_shell = table.contains_key("shell");
    let has_program = table.contains_key("program");
    let has_args = table.contains_key("args");
    let has_extra_args = table.contains_key("extra_args");

    if has_shell && has_program {
        diagnostics.push(error(format!(
            "{section} cannot specify both `shell` and `program`; {}",
            policy.unavailable_suffix
        )));
        if has_args && has_extra_args {
            diagnostics.push(error(format!(
                "{section} cannot specify both `args` and `extra_args`; {}",
                policy.args_fallback.unwrap_or(policy.unavailable_suffix)
            )));
        }
        settings.program = None;
        settings.args = Vec::new();
        settings.environment = launch_env;
        return;
    }

    if policy.require_program_or_shell && !has_shell && !has_program {
        diagnostics.push(error(format!(
            "{section} require either `program` or `shell`; {}",
            policy.unavailable_suffix
        )));
        settings.environment = launch_env;
        return;
    }

    if has_shell {
        if has_args && has_extra_args {
            diagnostics.push(error(format!(
                "{section} cannot specify both `args` and `extra_args`; {}",
                policy.args_fallback.unwrap_or(policy.unavailable_suffix)
            )));
        }
        let shell_id = table
            .get("shell")
            .and_then(Value::as_str)
            .and_then(ShellId::new);
        let Some(shell_id) = shell_id else {
            diagnostics.push(error(format!(
                "{section}.shell must be a valid shell identity (ASCII letters, digits, '-' or '_'); {}",
                policy.unavailable_suffix
            )));
            settings.program = None;
            settings.args = Vec::new();
            settings.environment = launch_env;
            return;
        };
        let Some(shell_def) = shells.get(shell_id.as_str()) else {
            diagnostics.push(error(format!(
                "{section}.shell references unknown or unavailable shell '{}'; {}",
                shell_id.as_str(),
                policy.unavailable_suffix
            )));
            settings.program = None;
            settings.args = Vec::new();
            settings.environment = launch_env;
            return;
        };
        settings.program = Some(shell_def.program.clone());
        settings.environment = merge_environment(&shell_def.environment, &launch_env);
        if has_args && has_extra_args {
            settings.args = Vec::new();
        } else if let Some(value) = table.get("args") {
            match parse_string_array_no_nul(value) {
                Some(args) => settings.args = args,
                None => {
                    diagnostics.push(shell_diagnostic(
                        section,
                        "args",
                        "must be an array of strings without NUL",
                        policy.args_fallback,
                    ));
                    settings.args = Vec::new();
                }
            }
        } else if let Some(value) = table.get("extra_args") {
            match parse_string_array_no_nul(value) {
                Some(extra) => {
                    let mut args = shell_def.args.clone();
                    args.extend(extra);
                    settings.args = args;
                }
                None => {
                    diagnostics.push(shell_diagnostic(
                        section,
                        "extra_args",
                        "must be an array of strings without NUL",
                        policy.args_fallback,
                    ));
                    settings.args = Vec::new();
                }
            }
        } else {
            settings.args = shell_def.args.clone();
        }
        return;
    }

    parse_program_field(
        table,
        section,
        policy.include_fallback,
        &mut settings.program,
        diagnostics,
    );
    if let Some(value) = table.get("args") {
        match parse_string_array_no_nul(value) {
            Some(args) => settings.args = args,
            None => diagnostics.push(shell_diagnostic(
                section,
                "args",
                "must be an array of strings without NUL",
                policy.args_fallback,
            )),
        }
    }
    settings.environment = launch_env;
    if has_extra_args {
        let extra_note = if policy.include_fallback {
            "ignoring extra_args"
        } else {
            policy.unavailable_suffix
        };
        diagnostics.push(error(format!(
            "{section}.extra_args requires `{section}.shell`; {extra_note}"
        )));
    }
}

fn parse_shell(
    value: Option<&Value>,
    shells: &BTreeMap<ShellId, ShellDefinition>,
    settings: &mut ShellSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("shell must be a table; using shell defaults"));
        return;
    };
    warn_unknown(
        table,
        &[
            "shell",
            "program",
            "args",
            "extra_args",
            "environment",
            "directory",
        ],
        "shell",
        diagnostics,
    );
    resolve_shell_launch(
        table,
        shells,
        ShellLaunchPolicy {
            section: "shell",
            include_fallback: true,
            require_program_or_shell: false,
            unavailable_suffix: "using platform fallback",
            args_fallback: Some("using no arguments"),
        },
        settings,
        diagnostics,
    );
}

pub(crate) fn shell_diagnostic(
    section: &str,
    field: &str,
    reason: &str,
    fallback: Option<&str>,
) -> Diagnostic {
    match fallback {
        Some(note) => error(format!("{section}.{field} {reason}; {note}")),
        None => error(format!("{section}.{field} {reason}")),
    }
}

pub(crate) fn parse_string_array_no_nul(value: &Value) -> Option<Vec<String>> {
    value.as_array().and_then(|args| {
        args.iter()
            .map(|arg| arg.as_str().filter(|arg| !arg.contains('\0')))
            .map(|arg| arg.map(str::to_owned))
            .collect::<Option<Vec<_>>>()
    })
}

pub(crate) fn parse_environment_table(
    value: &Value,
) -> Result<BTreeMap<String, String>, &'static str> {
    let table = value.as_table().ok_or("must be a string-to-string table")?;
    let mut environment = BTreeMap::<String, String>::new();
    for (name, value) in table {
        let value = value.as_str().ok_or("values must be literal strings")?;
        if name.is_empty() || name.contains(['=', '\0']) {
            return Err("names must be non-empty and contain neither '=' nor NUL");
        }
        if value.contains('\0') {
            return Err("values must not contain NUL");
        }
        if environment
            .keys()
            .any(|key| environment_names_equal(key, name))
        {
            return Err("contains conflicting case-insensitive names");
        }
        if environment_names_equal(name, "TERM") && value != "xterm-256color" {
            return Err("TERM must remain xterm-256color");
        }
        environment.insert(name.clone(), value.to_owned());
    }
    Ok(environment)
}

pub(crate) fn merge_environment(
    base: &BTreeMap<String, String>,
    overrides: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut merged = base.clone();
    for (key, value) in overrides {
        #[cfg(windows)]
        merged.retain(|existing, _| !environment_names_equal(existing, key));
        merged.insert(key.clone(), value.clone());
    }
    merged
}

pub(crate) fn parse_program_field(
    table: &Table,
    section: &str,
    include_fallback: bool,
    target: &mut Option<String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some(value) = table.get("program") {
        match non_empty_string(value).filter(|program| !program.contains('\0')) {
            Some(program) => *target = Some(program.to_owned()),
            None => diagnostics.push(shell_diagnostic(
                section,
                "program",
                "must be a non-empty string without NUL",
                include_fallback.then_some("using platform fallback"),
            )),
        }
    }
}

pub(crate) fn parse_environment_field(
    table: &Table,
    section: &str,
    include_fallback: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<String, String> {
    let Some(value) = table.get("environment") else {
        return BTreeMap::new();
    };
    match parse_environment_table(value) {
        Ok(environment) => environment,
        Err(reason) => {
            diagnostics.push(error(if include_fallback {
                format!("{section}.environment: {reason}; using inherited environment")
            } else {
                format!("{section}.environment: {reason}")
            }));
            BTreeMap::new()
        }
    }
}

pub(crate) fn parse_directory_field(
    table: &Table,
    section: &str,
    include_fallback: bool,
    target: &mut Option<PathBuf>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some(value) = table.get("directory") {
        match value
            .as_str()
            .filter(|path| !path.is_empty() && !path.contains('\0'))
        {
            Some(directory) => *target = Some(PathBuf::from(directory)),
            None => diagnostics.push(shell_diagnostic(
                section,
                "directory",
                "must be a non-empty path string without NUL",
                include_fallback.then_some("using default directory"),
            )),
        }
    }
}

fn parse_keybindings(
    value: Option<&Value>,
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(namespaces) = value.as_table() else {
        invalidate_keybindings(
            settings,
            diagnostics,
            "keybindings must be a table of namespace tables",
        );
        return;
    };

    for (namespace, value) in namespaces {
        let path = format!("keybindings.{namespace}");
        let Some(commands) = value.as_table() else {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path} must be a table of command tables"),
            );
            continue;
        };

        for (command, value) in commands {
            let path = format!("{path}.{command}");
            let Some(command_table) = value.as_table() else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path} must be a table containing `bindings`"),
                );
                continue;
            };
            for field in command_table
                .keys()
                .filter(|field| field.as_str() != "bindings")
            {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.{field} is not a supported keybinding field"),
                );
            }

            let Some(value) = command_table.get("bindings") else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.bindings is required"),
                );
                continue;
            };
            let Some(records) = value.as_array() else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.bindings must be an array of binding records"),
                );
                continue;
            };

            let mut bindings = Vec::with_capacity(records.len());
            for (index, record) in records.iter().enumerate() {
                if let Some(binding) =
                    parse_raw_keybinding(record, &path, index, settings, diagnostics)
                {
                    bindings.push(binding);
                }
            }
            settings
                .entries
                .insert(format!("{namespace}.{command}"), bindings);
        }
    }
}

fn parse_raw_keybinding(
    value: &Value,
    command_path: &str,
    index: usize,
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<RawKeybinding> {
    let path = format!("{command_path}.bindings[{index}]");
    let Some(record) = value.as_table() else {
        invalidate_keybindings(
            settings,
            diagnostics,
            format!("{path} must be a table with `modifiers` and `key`"),
        );
        return None;
    };
    let mut structurally_valid = true;
    for field in record
        .keys()
        .filter(|field| !matches!(field.as_str(), "modifiers" | "key"))
    {
        invalidate_keybindings(
            settings,
            diagnostics,
            format!("{path}.{field} is not a supported binding field"),
        );
        structurally_valid = false;
    }

    let modifiers = match record.get("modifiers").and_then(Value::as_array) {
        Some(values) => match values
            .iter()
            .map(Value::as_str)
            .map(|value| value.map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        {
            Some(modifiers) => modifiers,
            None => {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.modifiers must be an array of strings"),
                );
                structurally_valid = false;
                Vec::new()
            }
        },
        None => {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path}.modifiers must be an array of strings"),
            );
            structurally_valid = false;
            Vec::new()
        }
    };
    let key = match record.get("key").and_then(Value::as_str) {
        Some(key) => key.to_owned(),
        None => {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path}.key must be a string"),
            );
            structurally_valid = false;
            String::new()
        }
    };

    structurally_valid.then_some(RawKeybinding { modifiers, key })
}

fn invalidate_keybindings(
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
    message: impl Into<String>,
) {
    settings.valid = false;
    diagnostics.push(error(format!(
        "{}; using keybinding defaults",
        message.into()
    )));
}

fn parse_colors(value: &Value, diagnostics: &mut Vec<Diagnostic>) -> Option<Palette> {
    let table = value.as_table()?;
    warn_unknown(
        table,
        &[
            "foreground",
            "background",
            "background_opacity",
            "cursor",
            "selection",
            "selection_foreground",
            "normal",
            "bright",
        ],
        "colors",
        diagnostics,
    );
    let mut palette = Palette::default();

    parse_color_field(table, "foreground", &mut palette.foreground, diagnostics)?;
    parse_color_field(table, "background", &mut palette.background, diagnostics)?;
    // Fold the optional override into the palette so startup, OSC resets and
    // configuration reload all share one effective background alpha.
    if let Some(value) = table.get("background_opacity") {
        let opacity = value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64));
        let Some(opacity) =
            opacity.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        else {
            diagnostics.push(error(
                "colors.background_opacity must be a finite number from 0 to 1",
            ));
            return None;
        };
        let [red, green, blue, _] = palette.background.components();
        palette.background = Rgba::new(red, green, blue, opacity as f32);
    }
    parse_color_field(table, "cursor", &mut palette.cursor, diagnostics)?;
    parse_color_field(table, "selection", &mut palette.selection, diagnostics)?;
    if let Some(color) = parse_color_entry(table, "selection_foreground", diagnostics)? {
        palette.selection_foreground = Some(color);
    }
    parse_color_group(
        table.get("normal"),
        "colors.normal",
        &mut palette.normal,
        diagnostics,
    )?;
    parse_color_group(
        table.get("bright"),
        "colors.bright",
        &mut palette.bright,
        diagnostics,
    )?;
    Some(palette)
}

fn parse_color_entry(
    table: &Table,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Option<Rgba>> {
    let Some(value) = table.get(key) else {
        return Some(None);
    };
    match parse_color(value) {
        Ok(color) => Some(Some(color)),
        Err(reason) => {
            diagnostics.push(error(format!("colors.{key} {reason}")));
            None
        }
    }
}

fn parse_color_field(
    table: &Table,
    key: &str,
    target: &mut Rgba,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<()> {
    if let Some(color) = parse_color_entry(table, key, diagnostics)? {
        *target = color;
    }
    Some(())
}

fn parse_color_group(
    value: Option<&Value>,
    path: &str,
    target: &mut [Rgba; 8],
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<()> {
    let Some(value) = value else { return Some(()) };
    let Some(table) = value.as_table() else {
        diagnostics.push(error(format!("{path} must be a table")));
        return None;
    };
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    warn_unknown(table, &NAMES, path, diagnostics);
    for (index, name) in NAMES.iter().enumerate() {
        let Some(value) = table.get(*name) else {
            continue;
        };
        match parse_color(value) {
            Ok(color) => target[index] = color,
            Err(reason) => {
                diagnostics.push(error(format!("{path}.{name} {reason}")));
                return None;
            }
        }
    }
    Some(())
}

fn parse_color(value: &Value) -> Result<Rgba, &'static str> {
    value.as_str().ok_or("must be a string")?.parse::<Rgba>()
}

pub(crate) fn non_empty_string(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn warn_unknown(table: &Table, known: &[&str], path: &str, diagnostics: &mut Vec<Diagnostic>) {
    for key in table.keys().filter(|key| !known.contains(&key.as_str())) {
        let name = if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        };
        diagnostics.push(Diagnostic {
            level: DiagnosticLevel::Warning,
            message: format!("unknown setting `{name}` ignored"),
        });
    }
}

pub(crate) fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        level: DiagnosticLevel::Error,
        message: message.into(),
    }
}
