use std::{
    ffi::{OsStr, OsString},
    mem::size_of,
    os::windows::ffi::OsStrExt,
};

use ::windows::{
    Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, TerminateProcess,
        },
    },
    core::{PCWSTR, PWSTR},
};
use anyhow::{Context as _, ensure};

use super::handle::AttributeList;
use crate::ShellCommand;

pub(super) fn create_shell_process(
    attribute_list: &AttributeList,
    command: &ShellCommand,
) -> anyhow::Result<(
    PROCESS_INFORMATION,
    String,
    crate::LaunchProvenance,
    Option<crate::Osc7577Token>,
)> {
    let mut startup_info = STARTUPINFOEXW::default();
    startup_info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup_info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup_info.lpAttributeList = attribute_list.as_ptr();

    let osc7577_token = if command.inject_osc7577_token {
        Some(crate::Osc7577Token::generate()?)
    } else {
        None
    };
    let inherited_env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let initial_directory = command
        .directory
        .clone()
        .map_or_else(std::env::current_dir, Ok)?;
    let directory = initial_directory
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    {
        let path = &initial_directory;
        ensure!(
            path.is_absolute(),
            "shell.directory must be absolute at child creation"
        );
        ensure!(
            !path.as_os_str().encode_wide().any(|c| c == 0),
            "shell.directory contains NUL"
        );
        ensure!(
            path.is_dir(),
            "shell.directory is unavailable or not a directory at child creation"
        );
    }
    let ((process, program, args), name) =
        create_shell_process_with(command, std::env::var_os("COMSPEC"), |program, args| {
            ensure!(
                !program.encode_wide().any(|c| c == 0),
                "launch program contains NUL"
            );
            ensure!(
                !args.iter().any(|arg| arg.contains('\0')),
                "launch arguments contain NUL"
            );
            let (spawn_args, environment_block) = if let Some(integration_dir) =
                command.shell_integration_dir.as_deref()
                && let Some(augmented) = super::shell_integration::augment_launch(
                    program,
                    args,
                    &command.environment,
                    &inherited_env,
                    integration_dir,
                ) {
                let merged_env =
                    merge_environment_overrides(&command.environment, &augmented.extra_env);
                let block = build_environment_block_from(
                    inherited_env.iter().cloned(),
                    &merged_env,
                    osc7577_token.as_ref(),
                    command.pane_id,
                )?;
                (augmented.args, block)
            } else {
                let block = build_environment_block_from(
                    inherited_env.iter().cloned(),
                    &command.environment,
                    osc7577_token.as_ref(),
                    command.pane_id,
                )?;
                (args.to_vec(), block)
            };
            let mut command_line = shell_command_line(program, &spawn_args);
            let process = try_create_shell_process(
                &startup_info,
                &mut command_line,
                &environment_block,
                Some(&directory),
            )
            .map_err(anyhow::Error::from)?;
            // Record the un-augmented program/args so LaunchProvenance stays clean.
            Ok((process, program.to_os_string(), args.to_vec()))
        })?;
    Ok((
        process,
        name,
        crate::LaunchProvenance {
            program,
            args,
            initial_directory,
            configured_environment: command.environment.clone(),
        },
        osc7577_token,
    ))
}

/// Try actual process creation rather than inferring availability from PATH.
/// The returned title comes from the executable that successfully started.
pub(super) fn create_shell_process_with<T>(
    command: &ShellCommand,
    comspec: Option<OsString>,
    mut create: impl FnMut(&OsStr, &[String]) -> anyhow::Result<T>,
) -> anyhow::Result<(T, String)> {
    let configured_program = command
        .program
        .as_deref()
        .filter(|program| !program.trim().is_empty());
    if command.executable_policy == crate::ExecutablePolicy::Strict {
        let program = configured_program
            .ok_or_else(|| anyhow::anyhow!("named profile requires an executable"))?;
        let process = create(OsStr::new(program), &command.args)
            .context("named profile executable failed (no fallback)")?;
        return Ok((process, shell_display_name(OsStr::new(program))));
    }
    let mut failures = Vec::new();
    if let Some(program) = configured_program {
        match create(OsStr::new(program), &command.args) {
            Ok(process) => return Ok((process, shell_display_name(OsStr::new(program)))),
            Err(error) => {
                tracing::warn!(program, %error, "configured shell failed; trying Windows defaults");
                failures.push(format!("{program}: {error:#}"));
            }
        }
    }

    // Configured arguments must not leak into a different fallback shell.
    // An args-only configuration still applies to the selected default shell.
    let args = if configured_program.is_some() {
        &[][..]
    } else {
        command.args.as_slice()
    };
    let comspec = comspec.filter(|program| !program.to_string_lossy().trim().is_empty());
    let programs = [
        Some(OsString::from("pwsh.exe")),
        Some(OsString::from("powershell.exe")),
        comspec,
        Some(OsString::from("cmd.exe")),
    ];
    for program in programs.into_iter().flatten() {
        match create(&program, args) {
            Ok(process) => return Ok((process, shell_display_name(&program))),
            Err(error) => {
                tracing::warn!(?program, %error, "default shell failed; trying next candidate");
                failures.push(format!("{}: {error:#}", program.to_string_lossy()));
            }
        }
    }
    anyhow::bail!("failed to create shell process: {}", failures.join("; "))
}

fn try_create_shell_process(
    startup_info: &STARTUPINFOEXW,
    command_line: &mut [u16],
    environment_block: &[u16],
    directory: Option<&[u16]>,
) -> windows::core::Result<PROCESS_INFORMATION> {
    let mut process_info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR::from_raw(command_line.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            Some(environment_block.as_ptr().cast()),
            directory.map_or(PCWSTR::null(), |path| PCWSTR(path.as_ptr())),
            startup_info as *const STARTUPINFOEXW as *const _,
            &mut process_info,
        )
    }?;
    Ok(process_info)
}

pub(super) fn terminate_process(process_info: &PROCESS_INFORMATION) {
    unsafe {
        let _ = TerminateProcess(process_info.hProcess, 0xcfffffff);
        let _ = CloseHandle(process_info.hProcess);
        let _ = CloseHandle(process_info.hThread);
    }
}

pub(super) fn shell_command_line(program: &OsStr, args: &[String]) -> Vec<u16> {
    tracing::info!(
        ?program,
        argument_count = args.len(),
        "selected shell command"
    );

    let mut encoded = Vec::new();
    append_windows_argument(&mut encoded, &program.encode_wide().collect::<Vec<_>>());
    for argument in args {
        encoded.push(b' ' as u16);
        append_windows_argument(&mut encoded, &argument.encode_utf16().collect::<Vec<_>>());
    }
    encoded.push(0);
    encoded
}

pub(super) fn shell_display_name(program: &OsStr) -> String {
    let program = program.to_string_lossy();
    let basename = program
        .rsplit(['\\', '/'])
        .find(|component| !component.is_empty())
        .unwrap_or(&program);
    let suffix_start = basename.len().saturating_sub(4);
    basename
        .get(..suffix_start)
        .filter(|_| {
            basename
                .get(suffix_start..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        })
        .unwrap_or(basename)
        .to_owned()
}

/// Quotes one argv element according to the Windows CommandLineToArgvW rules.
pub(super) fn append_windows_argument(output: &mut Vec<u16>, argument: &[u16]) {
    // WSL parses its own command line and treats even quoted options as commands.
    // Leave simple argv elements bare; retain CRT escaping when quoting is needed.
    if !argument.is_empty()
        && !argument
            .iter()
            .any(|&unit| matches!(unit, 9 | 10 | 13 | 32 | 34))
    {
        output.extend_from_slice(argument);
        return;
    }
    output.push(b'"' as u16);
    let mut backslashes = 0;
    for &unit in argument {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            output.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2 + 1));
            output.push(unit);
            backslashes = 0;
        } else {
            output.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
            output.push(unit);
            backslashes = 0;
        }
    }
    output.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2));
    output.push(b'"' as u16);
}

/// Windows environment-name ordering, including non-ASCII case pairs and
/// inherited hidden drive entries. Compare ordinally, not with a user locale.
fn compare_environment_names(a: &OsStr, b: &OsStr) -> std::cmp::Ordering {
    use windows::Win32::Globalization::{CSTR_EQUAL, CSTR_LESS_THAN, CompareStringOrdinal};
    let a: Vec<_> = a.encode_wide().collect();
    let b: Vec<_> = b.encode_wide().collect();
    match unsafe { CompareStringOrdinal(&a, &b, true) } {
        CSTR_LESS_THAN => std::cmp::Ordering::Less,
        CSTR_EQUAL => std::cmp::Ordering::Equal,
        _ => std::cmp::Ordering::Greater,
    }
}

fn merge_environment_overrides(
    configured: &std::collections::BTreeMap<String, String>,
    extra: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    let mut merged = configured.clone();
    for (key, value) in extra {
        if key.eq_ignore_ascii_case("WSLENV") {
            merged.retain(|k, _| !k.eq_ignore_ascii_case("WSLENV"));
            merged.insert(key.clone(), value.clone());
        } else if !merged.keys().any(|existing| {
            compare_environment_names(OsStr::new(existing), OsStr::new(key))
                == std::cmp::Ordering::Equal
        }) {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged
}

/// Validate even callers which bypass TOML, before attempting any shell fallback.
#[cfg(test)]
#[allow(dead_code)]
fn build_environment_block(
    overrides: &std::collections::BTreeMap<String, String>,
    osc7577_token: Option<&crate::Osc7577Token>,
    pane_id: Option<u64>,
) -> anyhow::Result<Vec<u16>> {
    build_environment_block_from(std::env::vars_os(), overrides, osc7577_token, pane_id)
}

pub(super) fn build_environment_block_from(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    overrides: &std::collections::BTreeMap<String, String>,
    osc7577_token: Option<&crate::Osc7577Token>,
    pane_id: Option<u64>,
) -> anyhow::Result<Vec<u16>> {
    use std::cmp::Ordering::Equal;
    let mut configured: Vec<&OsStr> = Vec::new();
    for (name, value) in overrides {
        ensure!(
            !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0'),
            "shell.environment contains an invalid name or NUL value"
        );
        let key = OsStr::new(name);
        ensure!(
            !configured
                .iter()
                .any(|other| compare_environment_names(key, other) == Equal),
            "shell.environment contains conflicting case-insensitive names"
        );
        ensure!(
            compare_environment_names(key, OsStr::new("TERM")) != Equal
                || value == "xterm-256color",
            "shell.environment: TERM must remain xterm-256color"
        );
        ensure!(
            compare_environment_names(key, OsStr::new("OSC7577_TOKEN")) != Equal,
            "shell.environment: OSC7577_TOKEN is reserved and cannot be configured"
        );
        configured.push(key);
    }
    let mut entries: Vec<(OsString, OsString)> = Vec::new();
    for (name, value) in inherited
        .into_iter()
        .filter(|(name, _)| {
            compare_environment_names(name, OsStr::new("OSC7577_TOKEN")) != Equal
                && compare_environment_names(name, OsStr::new("HARBOR_PANE_ID")) != Equal
        })
        .chain([
            (OsString::from("TERM_PROGRAM"), OsString::from("Harbor")),
            (
                OsString::from("TERM_PROGRAM_VERSION"),
                OsString::from(env!("CARGO_PKG_VERSION")),
            ),
        ])
        .chain(
            overrides
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        )
        .chain(Some((
            OsString::from("TERM"),
            OsString::from("xterm-256color"),
        )))
        .chain(osc7577_token.map(|token| {
            (
                OsString::from("OSC7577_TOKEN"),
                OsString::from(token.as_str()),
            )
        }))
        .chain(pane_id.map(|id| {
            (
                OsString::from("HARBOR_PANE_ID"),
                OsString::from(id.to_string()),
            )
        }))
    {
        // Do not split at '=': Windows also inherits special '=C:' drive entries.
        ensure!(
            !name
                .encode_wide()
                .chain(value.encode_wide())
                .any(|c| c == 0),
            "shell.environment contains an inherited NUL"
        );
        if let Some(entry) = entries
            .iter_mut()
            .find(|(key, _)| compare_environment_names(key, &name) == Equal)
        {
            *entry = (name, value);
        } else {
            entries.push((name, value));
        }
    }
    entries.sort_by(|(a, _), (b, _)| compare_environment_names(a, b));
    let mut block = Vec::new();
    for (name, value) in entries {
        block.extend(name.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}
