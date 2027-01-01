use std::{borrow::Borrow, collections::BTreeMap};

use toml::Value;

use crate::{
    Diagnostic, DiagnosticLevel, ExitBehavior, ShellDefinition, ShellId, ShellSettings, error,
    parse::{ShellLaunchPolicy, parse_exit_behavior, resolve_shell_launch},
};

/// Persistent identity: the TOML table key, independent of its editable display name.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Hash)]
pub struct ProfileId(String);

impl ProfileId {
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

impl Borrow<str> for ProfileId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

/// Recipe independent of other profiles and `[shell]`; may define `program`
/// directly or explicitly reference a reusable `[shells.<id>]` entry via `shell`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionProfile {
    pub name: String,
    pub launch: ShellSettings,
    pub project: Option<crate::ProjectRecipe>,
    /// Optional per-profile override for automatic shell integration injection.
    /// `None` inherits `[shell].integration`.
    pub integration: Option<bool>,
    /// Optional per-profile override for pane exit retention policy.
    /// `None` inherits `[shell].exit_behavior`.
    pub exit_behavior: Option<ExitBehavior>,
}

pub(super) fn parse(
    value: Option<&Value>,
    shells: &BTreeMap<ShellId, ShellDefinition>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<ProfileId, SessionProfile> {
    let mut profiles = BTreeMap::new();
    let Some(value) = value else { return profiles };
    let Some(table) = value.as_table() else {
        diagnostics.push(error("profiles must be a table; profiles unavailable"));
        return profiles;
    };
    for (key, value) in table {
        let Some(id) = ProfileId::new(key.clone()) else {
            diagnostics.push(error("profile identity must contain only ASCII letters, digits, '-' or '_' and must not be empty"));
            continue;
        };
        let Some(table) = value.as_table() else {
            diagnostics.push(error("profile must be a table; profile unavailable"));
            continue;
        };
        let start = diagnostics.len();
        let name = table.get("name").and_then(Value::as_str).map(str::trim);
        if name.is_none_or(|name| name.is_empty() || name.chars().any(char::is_control)) {
            diagnostics.push(error(
                "profiles.name must be a non-empty display name without control characters",
            ));
        }
        if name.is_some_and(|name| profiles.values().any(|p: &SessionProfile| p.name == name)) {
            diagnostics.push(error("profiles.name must be unique (case-sensitive)"));
        }
        let project = table.get("project").and_then(|value| {
            let recipe = crate::ProjectRecipe::parse(value);
            if recipe.is_none() {
                diagnostics.push(error("profiles.project is invalid (values omitted)"));
            }
            recipe
        });
        if table.keys().any(|key| {
            !matches!(
                key.as_str(),
                "name"
                    | "project"
                    | "shell"
                    | "program"
                    | "args"
                    | "extra_args"
                    | "directory"
                    | "environment"
                    | "integration"
                    | "exit_behavior"
            )
        }) {
            diagnostics.push(error(
                "profile contains unsupported fields; inheritance is not supported",
            ));
        }
        let integration = match table.get("integration") {
            None => None,
            Some(value) => match value.as_bool() {
                Some(enabled) => Some(enabled),
                None => {
                    diagnostics.push(error(
                        "profiles.integration must be a boolean; profile unavailable",
                    ));
                    None
                }
            },
        };
        let exit_behavior = match table.get("exit_behavior") {
            None => None,
            Some(value) => match parse_exit_behavior(value) {
                Some(behavior) => Some(behavior),
                None => {
                    diagnostics.push(error(
                        "profiles.exit_behavior must be \"close\", \"hold\", or \"hold_on_error\"; profile unavailable",
                    ));
                    None
                }
            },
        };
        let has_shell = table.contains_key("shell");
        let has_extra_args = table.contains_key("extra_args");

        let mut launch = ShellSettings::default();
        if project.is_some() && (has_shell || has_extra_args) {
            diagnostics.push(error(
                "project profiles cannot use `shell` or `extra_args`; profile unavailable",
            ));
        }

        resolve_shell_launch(
            table,
            shells,
            ShellLaunchPolicy {
                section: "profiles",
                include_fallback: false,
                require_program_or_shell: true,
                unavailable_suffix: "profile unavailable",
                args_fallback: None,
            },
            &mut launch,
            diagnostics,
        );

        if let Some(project) = &project
            && !(has_shell || has_extra_args)
            && (launch.program.as_deref() != Some(project.environment.program())
                || !launch.args.is_empty()
                || launch.directory.is_some())
        {
            diagnostics.push(error("project profiles require the environment launcher, empty args and no native directory"));
        }
        if diagnostics[start..]
            .iter()
            .all(|d| d.level != DiagnosticLevel::Error)
        {
            profiles.insert(
                id,
                SessionProfile {
                    name: name.unwrap().to_owned(),
                    launch,
                    project,
                    integration,
                    exit_behavior,
                },
            );
        }
    }
    profiles
}
