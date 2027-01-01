use std::collections::BTreeMap;

use toml::{Table, Value};

use crate::{Diagnostic, ExitBehavior, ShellDefinition, ShellId, ShellSettings};

use super::helpers::{
    error, merge_environment, parse_directory_field, parse_environment_field, parse_program_field,
    parse_string_array_no_nul, shell_diagnostic, warn_unknown,
};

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

pub(crate) fn parse_exit_behavior(value: &Value) -> Option<ExitBehavior> {
    match value.as_str()? {
        "close" => Some(ExitBehavior::Close),
        "hold" => Some(ExitBehavior::Hold),
        "hold_on_error" => Some(ExitBehavior::HoldOnError),
        _ => None,
    }
}

pub(super) fn parse_shell(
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
            "integration",
            "exit_behavior",
        ],
        "shell",
        diagnostics,
    );
    if let Some(value) = table.get("integration") {
        match value.as_bool() {
            Some(enabled) => settings.integration = enabled,
            None => diagnostics.push(error(
                "shell.integration must be a boolean; using default true",
            )),
        }
    }
    if let Some(value) = table.get("exit_behavior") {
        match parse_exit_behavior(value) {
            Some(behavior) => settings.exit_behavior = behavior,
            None => diagnostics.push(error(
                "shell.exit_behavior must be \"close\", \"hold\", or \"hold_on_error\"; using default \"close\"",
            )),
        }
    }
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
