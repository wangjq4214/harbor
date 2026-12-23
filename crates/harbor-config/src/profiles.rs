use std::{borrow::Borrow, collections::BTreeMap};

use toml::Value;

use crate::{
    Diagnostic, DiagnosticLevel, ShellDefinition, ShellId, ShellSettings, error,
    parse::{
        merge_environment, parse_directory_field, parse_environment_field, parse_program_field,
        parse_string_array_no_nul, shell_diagnostic,
    },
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
            )
        }) {
            diagnostics.push(error(
                "profile contains unsupported fields; inheritance is not supported",
            ));
        }
        let has_shell = table.contains_key("shell");
        let has_program = table.contains_key("program");
        let has_args = table.contains_key("args");
        let has_extra_args = table.contains_key("extra_args");

        let mut launch = ShellSettings::default();
        let launch_env = parse_environment_field(table, "profiles", false, diagnostics);
        parse_directory_field(table, "profiles", false, &mut launch.directory, diagnostics);

        if project.is_some() && (has_shell || has_extra_args) {
            diagnostics.push(error(
                "project profiles cannot use `shell` or `extra_args`; profile unavailable",
            ));
        }

        if has_shell && has_program {
            diagnostics.push(error(
                "profiles cannot specify both `shell` and `program`; profile unavailable",
            ));
            if has_args && has_extra_args {
                diagnostics.push(error(
                    "profiles cannot specify both `args` and `extra_args`; profile unavailable",
                ));
            }
        } else if !has_shell && !has_program {
            diagnostics.push(error(
                "profiles require either `program` or `shell`; profile unavailable",
            ));
        } else if has_shell {
            if has_args && has_extra_args {
                diagnostics.push(error(
                    "profiles cannot specify both `args` and `extra_args`; profile unavailable",
                ));
            }
            match table
                .get("shell")
                .and_then(Value::as_str)
                .and_then(ShellId::new)
            {
                None => diagnostics.push(error(
                    "profiles.shell must be a valid shell identity (ASCII letters, digits, '-' or '_'); profile unavailable",
                )),
                Some(shell_id) => match shells.get(shell_id.as_str()) {
                    None => diagnostics.push(error(format!(
                        "profiles.shell references unknown or unavailable shell '{}'; profile unavailable",
                        shell_id.as_str()
                    ))),
                    Some(shell_def) => {
                        launch.program = Some(shell_def.program.clone());
                        launch.environment = merge_environment(&shell_def.environment, &launch_env);
                        if !(has_args && has_extra_args) {
                            if let Some(value) = table.get("args") {
                                match parse_string_array_no_nul(value) {
                                    Some(args) => launch.args = args,
                                    None => diagnostics.push(shell_diagnostic(
                                        "profiles",
                                        "args",
                                        "must be an array of strings without NUL",
                                        None,
                                    )),
                                }
                            } else if let Some(value) = table.get("extra_args") {
                                match parse_string_array_no_nul(value) {
                                    Some(extra) => {
                                        let mut args = shell_def.args.clone();
                                        args.extend(extra);
                                        launch.args = args;
                                    }
                                    None => diagnostics.push(shell_diagnostic(
                                        "profiles",
                                        "extra_args",
                                        "must be an array of strings without NUL",
                                        None,
                                    )),
                                }
                            } else {
                                launch.args = shell_def.args.clone();
                            }
                        }
                    }
                },
            }
        } else {
            parse_program_field(table, "profiles", false, &mut launch.program, diagnostics);
            if let Some(value) = table.get("args") {
                match parse_string_array_no_nul(value) {
                    Some(args) => launch.args = args,
                    None => diagnostics.push(shell_diagnostic(
                        "profiles",
                        "args",
                        "must be an array of strings without NUL",
                        None,
                    )),
                }
            }
            launch.environment = launch_env;
            if has_extra_args {
                diagnostics.push(error(
                    "profiles.extra_args requires `profiles.shell`; profile unavailable",
                ));
            }
        }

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
                },
            );
        }
    }
    profiles
}
