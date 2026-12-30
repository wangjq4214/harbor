use toml::Value;

use crate::{
    AccessibilityOverride, AppearanceMode, AppearanceSettings, ClipboardSettings, CursorSettings,
    CursorShape, DEFAULT_UI_FONT_SIZE, Diagnostic, DiagnosticLevel, EditorSettings, FONT_SIZE,
    FONT_SIZE_MAX, FONT_SIZE_MIN, FontSettings, GpuPreference, GpuSettings, HistoryLimits,
    Osc52WritePolicy, ResumePolicy, ResumeSettings, TrustedProgramRule, UI_FONT_SIZE_MAX,
    UI_FONT_SIZE_MIN, UiFontSettings, UnfocusedCursorStyle, UpdateChannel, UpdateSettings,
    WorkspaceSettings, resume::is_path_like_program,
};

use super::helpers::{error, non_empty_string, parse_string_array_no_nul, warn_unknown};

pub(super) fn parse_cursor(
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

pub(super) fn parse_gpu(
    value: Option<&Value>,
    settings: &mut GpuSettings,
    diagnostics: &mut Vec<Diagnostic>,
) {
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

pub(super) fn parse_update(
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

pub(super) fn parse_workspace(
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

pub(super) fn parse_history(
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

pub(super) fn parse_clipboard(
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

pub(super) fn parse_editor(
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

pub(super) fn parse_resume(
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

pub(super) fn parse_appearance(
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

pub(super) fn parse_font(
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
