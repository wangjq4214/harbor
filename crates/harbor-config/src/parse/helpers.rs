use std::{collections::BTreeMap, path::PathBuf};

use toml::{Table, Value};

use crate::{Diagnostic, DiagnosticLevel};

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
pub(super) fn parse_error_location(error: &toml::de::Error, source: &str) -> String {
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

#[cfg(windows)]
fn environment_names_equal(a: &str, b: &str) -> bool {
    crate::eq_ignore_case_ordinal(a, b)
}

#[cfg(not(windows))]
fn environment_names_equal(a: &str, b: &str) -> bool {
    a == b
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

pub(crate) fn non_empty_string(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(super) fn warn_unknown(
    table: &Table,
    known: &[&str],
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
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
