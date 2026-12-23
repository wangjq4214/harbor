//! Reusable shell definitions (`[shells.<id>]`) referenced by launch configurations.

use std::{borrow::Borrow, collections::BTreeMap};

use toml::Value;

use crate::{
    Diagnostic, DiagnosticLevel, error,
    parse::{non_empty_string, parse_environment_table, parse_string_array_no_nul},
};

/// Persistent identity: the TOML table key under `[shells.<id>]`.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Hash)]
pub struct ShellId(String);

impl ShellId {
    pub fn new(id: impl Into<String>) -> Option<Self> {
        let id = id.into();
        (!id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then_some(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for ShellId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

/// Reusable shell-level executable definition referenced via `shell = "<id>"`.
#[derive(Clone, Eq, PartialEq)]
pub struct ShellDefinition {
    pub program: String,
    pub args: Vec<String>,
    /// Literal base child-only overrides. Values are intentionally excluded from Debug.
    pub environment: BTreeMap<String, String>,
}

impl std::fmt::Debug for ShellDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellDefinition")
            .field("program", &self.program)
            .field("argument_count", &self.args.len())
            .field("environment", &"<redacted>")
            .finish()
    }
}

pub(super) fn parse(
    value: Option<&Value>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<ShellId, ShellDefinition> {
    let mut shells = BTreeMap::new();
    let Some(value) = value else { return shells };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("shells must be a table; shells unavailable"));
        return shells;
    };
    for (key, value) in table {
        let Some(id) = ShellId::new(key.clone()) else {
            diagnostics.push(error(
                "shell identity must contain only ASCII letters, digits, '-' or '_' and must not be empty",
            ));
            continue;
        };
        let Some(table) = value.as_table() else {
            diagnostics.push(error(format!(
                "shells.{key} must be a table; shell unavailable"
            )));
            continue;
        };
        let start = diagnostics.len();
        for field in table.keys() {
            match field.as_str() {
                "program" | "args" | "environment" => {}
                "directory" => diagnostics.push(error(format!(
                    "shells.{key}.directory is not supported on reusable shell definitions; shell unavailable"
                ))),
                "shell" => diagnostics.push(error(format!(
                    "shells.{key}.shell is not supported; shell-to-shell chaining is not supported; shell unavailable"
                ))),
                other => diagnostics.push(error(format!(
                    "shells.{key}.{other} is not a supported shell field; shell unavailable"
                ))),
            }
        }
        let program = match table.get("program") {
            None => {
                diagnostics.push(error(format!(
                    "shells.{key}.program is required; shell unavailable"
                )));
                None
            }
            Some(value) => match non_empty_string(value).filter(|p| !p.contains('\0')) {
                Some(program) => Some(program.to_owned()),
                None => {
                    diagnostics.push(error(format!(
                        "shells.{key}.program must be a non-empty string without NUL; shell unavailable"
                    )));
                    None
                }
            },
        };
        let args = match table.get("args") {
            None => Vec::new(),
            Some(value) => match parse_string_array_no_nul(value) {
                Some(args) => args,
                None => {
                    diagnostics.push(error(format!(
                        "shells.{key}.args must be an array of strings without NUL; shell unavailable"
                    )));
                    Vec::new()
                }
            },
        };
        let environment = match table.get("environment") {
            None => BTreeMap::new(),
            Some(value) => match parse_environment_table(value) {
                Ok(environment) => environment,
                Err(reason) => {
                    diagnostics.push(error(format!(
                        "shells.{key}.environment: {reason}; shell unavailable"
                    )));
                    BTreeMap::new()
                }
            },
        };
        if diagnostics[start..]
            .iter()
            .all(|d| d.level != DiagnosticLevel::Error)
        {
            shells.insert(
                id,
                ShellDefinition {
                    program: program.unwrap(),
                    args,
                    environment,
                },
            );
        }
    }
    shells
}
