//! Frontend command-line argument parser (`--instance`, `--pipe`, `--diagnostics`, `--quit-server`, `ctl`).

use std::ffi::OsString;
use std::path::PathBuf;

use harbor_config::state_json::push_json_string;
use harbor_ipc::endpoint::{PipeEndpoint, resolve_pipe_name_with_overrides};
use harbor_ipc::protocol::{
    ControlKey, ControlTabColorUpdate, ControlTabTitleUpdate, SplitAxisDto, TabColorTagDto,
};

/// Top-level CLI help text printed for `harbor -h` / `harbor --help`.
pub(crate) const TOP_HELP_TEXT: &str = "\
Harbor terminal frontend and CLI control plane

Usage:
  harbor.exe [OPTIONS]
  harbor.exe ctl [OPTIONS] <SUBCOMMAND> [ARGS]

Options:
  --instance <name>    Select a named Harbor server instance
  --pipe <name>        Override the local Windows Named Pipe path
  --diagnostics        Export a redacted diagnostic bundle and exit
  --output <dir>       Output directory for --diagnostics
  --quit-server        Stop the matching harbor-server instance and exit
  --json               Emit JSON output (with --version or ctl)
  -V, --version        Print version and build metadata and exit
  -h, --help           Show this help message and exit

Control subcommands:
  ls                   List regular groups, tabs, panes, CWD, and status
  new                  Create a new regular tab
  split                Split a pane horizontally or vertically
  send                 Send text or a named key to a single pane
  capture              Read plain text or latest OSC 133 command output
  focus                Focus a regular pane or tab
  tab                  Update a regular tab title, color tag, or pin state

Run 'harbor.exe ctl --help' for control-plane flags and exit codes.
";

/// Control-plane help text printed for `harbor ctl -h` / `harbor ctl --help`.
pub(crate) const CTL_HELP_TEXT: &str = "\
Harbor CLI control plane over local harbor-ipc Named Pipe

Usage:
  harbor.exe ctl [GLOBAL OPTIONS] <SUBCOMMAND> [SUBCOMMAND OPTIONS]

Global options (accepted before or after subcommand):
  --instance <name>    Select a named Harbor server instance
  --pipe <name>        Override the local Windows Named Pipe path
  --json               Emit one valid JSON object to stdout on success
  -h, --help           Show this help message and exit

Subcommands:
  ls
      List regular tab groups, rail order, tabs, and panes (excludes scratchpad).

  new [--group <id>] [--profile <id>] [--dir <abs-path>]
      Create a new regular workspace tab.

  split [--pane <id>] [--direction horizontal|vertical] [--profile <id>] [--dir <abs-path>]
      Split target pane (default: --pane -> $HARBOR_PANE_ID -> active pane; direction horizontal).

  send [--pane <id>] [--stdin] [--enter] [--no-paste] [--key <name>] [TEXT...]
      Send text or a named key strictly to one pane (ignores Broadcast Input and paste confirm).
      Keys: enter, tab, esc|escape, backspace, up, down, left, right, home, end,
            pageup, pagedown, ctrl+<a-z>.

  capture [--pane <id>] [--lines <N> | --last-command]
      Capture read-only plain UTF-8 text without mutating selection or scrollback.

  focus (--pane <id> | --tab <id>)
      Update server focus (falls back to $HARBOR_PANE_ID if neither flag is given).
      Never auto-spawns harbor.exe when headless.

  tab [--tab <id> | --pane <id>] [--title <text> | --clear-title]
      [--color <red|orange|yellow|green|cyan|blue|purple> | --clear-color]
      [--pin | --unpin]
      Update custom title, preset color tag (ungrouped tabs only), or pin state.
      Default target: --tab/--pane -> $HARBOR_PANE_ID -> active tab.

Exit codes:
  0  Success
  1  IPC, server, or runtime error
  2  CLI usage or argument error
";

/// Optional CLI endpoint overrides passed to `harbor.exe` (`--instance` / `--pipe`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CliEndpointArgs {
    pub(crate) instance: Option<String>,
    pub(crate) pipe: Option<String>,
}

impl CliEndpointArgs {
    /// Resolves the Named Pipe endpoint using these CLI overrides over environment variables.
    pub(crate) fn resolve(&self) -> PipeEndpoint {
        resolve_pipe_name_with_overrides(self.instance.as_deref(), self.pipe.as_deref())
    }
}

/// Parsed `harbor ctl <subcommand>` action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CtlCommand {
    Ls,
    New {
        group_id: Option<u64>,
        profile_id: Option<String>,
        directory: Option<String>,
    },
    Split {
        pane_id: Option<u64>,
        direction: SplitAxisDto,
        profile_id: Option<String>,
        directory: Option<String>,
    },
    Send {
        pane_id: Option<u64>,
        text: Option<String>,
        stdin: bool,
        enter: bool,
        no_paste: bool,
        key: Option<ControlKey>,
    },
    Capture {
        pane_id: Option<u64>,
        lines: Option<usize>,
        last_command: bool,
    },
    Focus {
        pane_id: Option<u64>,
        tab_id: Option<u64>,
    },
    Tab {
        pane_id: Option<u64>,
        tab_id: Option<u64>,
        title: Option<ControlTabTitleUpdate>,
        color_tag: Option<ControlTabColorUpdate>,
        pinned: Option<bool>,
    },
}

/// Parsed CLI intent for Harbor's main entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CliAction {
    RunApp {
        endpoint: CliEndpointArgs,
    },
    ExportDiagnostics {
        output: Option<PathBuf>,
        endpoint: CliEndpointArgs,
    },
    QuitServer {
        endpoint: CliEndpointArgs,
    },
    Ctl {
        endpoint: CliEndpointArgs,
        json: bool,
        command: CtlCommand,
    },
    PrintVersion {
        json: bool,
    },
    PrintHelp {
        text: &'static str,
    },
}

/// Formats a SemVer-compatible display version string matching `prepare_nightly_release.py`.
pub(crate) fn format_display_version(
    version: &str,
    channel: Option<&str>,
    commit: Option<&str>,
    build_number: Option<u64>,
) -> String {
    let mut display = version.to_owned();
    if let Some(ch) = channel
        && ch != "stable"
    {
        display.push('-');
        display.push_str(ch);
        if let Some(num) = build_number {
            display.push('.');
            display.push_str(&num.to_string());
        }
    } else if let Some(num) = build_number {
        display.push_str("-build.");
        display.push_str(&num.to_string());
    }
    if let Some(sha) = commit {
        let short = &sha[..sha.len().min(7)];
        display.push('+');
        display.push_str(short);
    }
    display
}

/// Formats version output as plain text or a single compact RFC 8259 JSON object.
pub(crate) fn format_version_output(
    version: &str,
    channel: Option<&str>,
    commit: Option<&str>,
    build_number: Option<u64>,
    json: bool,
) -> String {
    let display = format_display_version(version, channel, commit, build_number);
    if !json {
        return format!("harbor {display}\n");
    }
    let mut out = String::from("{\"version\":");
    push_json_string(&mut out, version);
    out.push_str(",\"display_version\":");
    push_json_string(&mut out, &display);
    out.push_str(",\"channel\":");
    match channel {
        Some(ch) => push_json_string(&mut out, ch),
        None => out.push_str("null"),
    }
    out.push_str(",\"build_number\":");
    match build_number {
        Some(num) => out.push_str(&num.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"commit\":");
    match commit {
        Some(sha) => push_json_string(&mut out, sha),
        None => out.push_str("null"),
    }
    out.push_str("}\n");
    out
}

/// Returns formatted version metadata compiled into the current `harbor` binary.
pub(crate) fn current_version_output(json: bool) -> String {
    let channel = match env!("HARBOR_BUILD_CHANNEL") {
        "" => None,
        value => Some(value),
    };
    let commit = match env!("HARBOR_BUILD_COMMIT") {
        "" => None,
        value => Some(value),
    };
    let build_number = match env!("HARBOR_BUILD_NUMBER") {
        "" => None,
        value => value.parse::<u64>().ok(),
    };
    format_version_output(
        env!("CARGO_PKG_VERSION"),
        channel,
        commit,
        build_number,
        json,
    )
}

fn parse_non_empty_cli_value(flag: &str, value: Option<OsString>) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("{flag} requires a value"))?;
    let text = value.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    Ok(trimmed.to_owned())
}

fn parse_u64_cli_value(flag: &str, value: Option<OsString>) -> Result<u64, String> {
    let raw = parse_non_empty_cli_value(flag, value)?;
    raw.parse::<u64>()
        .map_err(|_| format!("{flag} requires an unsigned integer value, got '{raw}'"))
}

fn parse_usize_cli_value(flag: &str, value: Option<OsString>) -> Result<usize, String> {
    let raw = parse_non_empty_cli_value(flag, value)?;
    raw.parse::<usize>()
        .map_err(|_| format!("{flag} requires a non-negative integer value, got '{raw}'"))
}

fn parse_direction(raw: &str) -> Result<SplitAxisDto, String> {
    match raw.to_ascii_lowercase().as_str() {
        "horizontal" => Ok(SplitAxisDto::Horizontal),
        "vertical" => Ok(SplitAxisDto::Vertical),
        other => Err(format!(
            "--direction must be 'horizontal' or 'vertical', got '{other}'"
        )),
    }
}

pub(crate) fn parse_control_key(raw: &str) -> Result<ControlKey, String> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "enter" | "return" => Ok(ControlKey::Enter),
        "tab" => Ok(ControlKey::Tab),
        "esc" | "escape" => Ok(ControlKey::Escape),
        "backspace" | "bs" => Ok(ControlKey::Backspace),
        "up" => Ok(ControlKey::Up),
        "down" => Ok(ControlKey::Down),
        "left" => Ok(ControlKey::Left),
        "right" => Ok(ControlKey::Right),
        "home" => Ok(ControlKey::Home),
        "end" => Ok(ControlKey::End),
        "pageup" | "page-up" => Ok(ControlKey::PageUp),
        "pagedown" | "page-down" => Ok(ControlKey::PageDown),
        other => {
            if let Some(rest) = other.strip_prefix("ctrl+") {
                let mut chars = rest.chars();
                if let (Some(ch), None) = (chars.next(), chars.next())
                    && ch.is_ascii_alphabetic()
                {
                    return Ok(ControlKey::Ctrl(ch.to_ascii_lowercase()));
                }
            }
            Err(format!("unsupported key name: '{raw}'"))
        }
    }
}

fn take_inline_or_next(
    text: &str,
    flag: &str,
    iter: &mut impl Iterator<Item = OsString>,
) -> Option<Result<OsString, String>> {
    if text == flag {
        Some(
            iter.next()
                .ok_or_else(|| format!("{flag} requires a value")),
        )
    } else {
        text.strip_prefix(flag)
            .and_then(|s| s.strip_prefix('='))
            .map(|rest| Ok(OsString::from(rest)))
    }
}

fn try_consume_global_flag(
    text: &str,
    iter: &mut impl Iterator<Item = OsString>,
    endpoint: &mut CliEndpointArgs,
    json: Option<&mut bool>,
    help: &mut bool,
) -> Result<bool, String> {
    if text == "-h" || text == "--help" {
        *help = true;
        return Ok(true);
    }
    if let Some(value) = take_inline_or_next(text, "--instance", iter) {
        endpoint.instance = Some(parse_non_empty_cli_value("--instance", Some(value?))?);
        return Ok(true);
    }
    if let Some(value) = take_inline_or_next(text, "--pipe", iter) {
        endpoint.pipe = Some(parse_non_empty_cli_value("--pipe", Some(value?))?);
        return Ok(true);
    }
    if text == "--json"
        && let Some(json_flag) = json
    {
        *json_flag = true;
        return Ok(true);
    }
    Ok(false)
}

fn parse_ctl_args(
    mut iter: impl Iterator<Item = OsString>,
    mut endpoint: CliEndpointArgs,
    mut json: bool,
) -> Result<CliAction, String> {
    let mut help = false;
    let subcommand = loop {
        let Some(arg) = iter.next() else {
            break None;
        };
        let text = arg.to_string_lossy();
        if try_consume_global_flag(&text, &mut iter, &mut endpoint, Some(&mut json), &mut help)? {
            continue;
        }
        if text.starts_with('-') {
            return Err(format!("unknown ctl option: {text}"));
        }
        break Some(text.into_owned());
    };

    if help {
        return Ok(CliAction::PrintHelp {
            text: CTL_HELP_TEXT,
        });
    }
    let Some(sub) = subcommand else {
        return Err(
            "missing ctl subcommand (expected ls, new, split, send, capture, focus, or tab)"
                .to_owned(),
        );
    };

    let command = match sub.as_str() {
        "ls" => {
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                return Err(format!("unexpected argument for 'ctl ls': {text}"));
            }
            CtlCommand::Ls
        }
        "new" => {
            let mut group_id = None;
            let mut profile_id = None;
            let mut directory = None;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                if let Some(value) = take_inline_or_next(&text, "--group", &mut iter) {
                    group_id = Some(parse_u64_cli_value("--group", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--profile", &mut iter) {
                    profile_id = Some(parse_non_empty_cli_value("--profile", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--dir", &mut iter) {
                    directory = Some(parse_non_empty_cli_value("--dir", Some(value?))?);
                } else {
                    return Err(format!("unknown argument for 'ctl new': {text}"));
                }
            }
            CtlCommand::New {
                group_id,
                profile_id,
                directory,
            }
        }
        "split" => {
            let mut pane_id = None;
            let mut direction = SplitAxisDto::Horizontal;
            let mut profile_id = None;
            let mut directory = None;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                if let Some(value) = take_inline_or_next(&text, "--pane", &mut iter) {
                    pane_id = Some(parse_u64_cli_value("--pane", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--direction", &mut iter) {
                    let raw = parse_non_empty_cli_value("--direction", Some(value?))?;
                    direction = parse_direction(&raw)?;
                } else if let Some(value) = take_inline_or_next(&text, "--profile", &mut iter) {
                    profile_id = Some(parse_non_empty_cli_value("--profile", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--dir", &mut iter) {
                    directory = Some(parse_non_empty_cli_value("--dir", Some(value?))?);
                } else {
                    return Err(format!("unknown argument for 'ctl split': {text}"));
                }
            }
            CtlCommand::Split {
                pane_id,
                direction,
                profile_id,
                directory,
            }
        }
        "send" => {
            let mut pane_id = None;
            let mut stdin = false;
            let mut enter = false;
            let mut no_paste = false;
            let mut key = None;
            let mut positionals: Vec<String> = Vec::new();
            let mut after_double_dash = false;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if !after_double_dash {
                    if text == "--" {
                        after_double_dash = true;
                        continue;
                    }
                    if try_consume_global_flag(
                        &text,
                        &mut iter,
                        &mut endpoint,
                        Some(&mut json),
                        &mut help,
                    )? {
                        continue;
                    }
                    if let Some(value) = take_inline_or_next(&text, "--pane", &mut iter) {
                        pane_id = Some(parse_u64_cli_value("--pane", Some(value?))?);
                        continue;
                    }
                    if let Some(value) = take_inline_or_next(&text, "--key", &mut iter) {
                        let raw = parse_non_empty_cli_value("--key", Some(value?))?;
                        key = Some(parse_control_key(&raw)?);
                        continue;
                    }
                    match text.as_ref() {
                        "--stdin" => {
                            stdin = true;
                            continue;
                        }
                        "--enter" => {
                            enter = true;
                            continue;
                        }
                        "--no-paste" => {
                            no_paste = true;
                            continue;
                        }
                        other if other.starts_with('-') => {
                            return Err(format!("unknown argument for 'ctl send': {other}"));
                        }
                        _ => {}
                    }
                }
                positionals.push(text.into_owned());
            }
            if !help {
                let has_text = !positionals.is_empty();
                if key.is_some() && (has_text || stdin || enter || no_paste) {
                    return Err(
                        "--key cannot be combined with text, --stdin, --enter, or --no-paste"
                            .to_owned(),
                    );
                }
                if stdin && has_text {
                    return Err("--stdin cannot be combined with positional text".to_owned());
                }
                if key.is_none() && !stdin && !has_text && !enter {
                    return Err(
                        "'ctl send' requires text, --stdin, --enter, or --key <name>".to_owned(),
                    );
                }
            }
            let text = (!positionals.is_empty()).then(|| positionals.join(" "));
            CtlCommand::Send {
                pane_id,
                text,
                stdin,
                enter,
                no_paste,
                key,
            }
        }
        "capture" => {
            let mut pane_id = None;
            let mut lines = None;
            let mut last_command = false;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                if let Some(value) = take_inline_or_next(&text, "--pane", &mut iter) {
                    pane_id = Some(parse_u64_cli_value("--pane", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--lines", &mut iter) {
                    lines = Some(parse_usize_cli_value("--lines", Some(value?))?);
                } else if text == "--last-command" {
                    last_command = true;
                } else {
                    return Err(format!("unknown argument for 'ctl capture': {text}"));
                }
            }
            if !help && lines.is_some() && last_command {
                return Err("--lines cannot be combined with --last-command".to_owned());
            }
            CtlCommand::Capture {
                pane_id,
                lines,
                last_command,
            }
        }
        "focus" => {
            let mut pane_id = None;
            let mut tab_id = None;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                if let Some(value) = take_inline_or_next(&text, "--pane", &mut iter) {
                    pane_id = Some(parse_u64_cli_value("--pane", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--tab", &mut iter) {
                    tab_id = Some(parse_u64_cli_value("--tab", Some(value?))?);
                } else {
                    return Err(format!("unknown argument for 'ctl focus': {text}"));
                }
            }
            if !help && pane_id.is_some() && tab_id.is_some() {
                return Err("--pane cannot be combined with --tab".to_owned());
            }
            CtlCommand::Focus { pane_id, tab_id }
        }
        "tab" => {
            let mut pane_id = None;
            let mut tab_id = None;
            let mut title_set = None;
            let mut clear_title = false;
            let mut color_set = None;
            let mut clear_color = false;
            let mut pin = false;
            let mut unpin = false;
            while let Some(arg) = iter.next() {
                let text = arg.to_string_lossy();
                if try_consume_global_flag(
                    &text,
                    &mut iter,
                    &mut endpoint,
                    Some(&mut json),
                    &mut help,
                )? {
                    continue;
                }
                if let Some(value) = take_inline_or_next(&text, "--pane", &mut iter) {
                    pane_id = Some(parse_u64_cli_value("--pane", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--tab", &mut iter) {
                    tab_id = Some(parse_u64_cli_value("--tab", Some(value?))?);
                } else if let Some(value) = take_inline_or_next(&text, "--title", &mut iter) {
                    title_set = Some(parse_non_empty_cli_value("--title", Some(value?))?);
                } else if text == "--clear-title" {
                    clear_title = true;
                } else if let Some(value) = take_inline_or_next(&text, "--color", &mut iter) {
                    let raw = parse_non_empty_cli_value("--color", Some(value?))?;
                    let parsed = TabColorTagDto::from_str_name(&raw).ok_or_else(|| {
                        format!(
                            "--color must be one of red, orange, yellow, green, cyan, blue, purple; got '{raw}'"
                        )
                    })?;
                    color_set = Some(parsed);
                } else if text == "--clear-color" {
                    clear_color = true;
                } else if text == "--pin" {
                    pin = true;
                } else if text == "--unpin" {
                    unpin = true;
                } else {
                    return Err(format!("unknown argument for 'ctl tab': {text}"));
                }
            }
            if !help {
                if pane_id.is_some() && tab_id.is_some() {
                    return Err("--pane cannot be combined with --tab".to_owned());
                }
                if title_set.is_some() && clear_title {
                    return Err("--title cannot be combined with --clear-title".to_owned());
                }
                if color_set.is_some() && clear_color {
                    return Err("--color cannot be combined with --clear-color".to_owned());
                }
                if pin && unpin {
                    return Err("--pin cannot be combined with --unpin".to_owned());
                }
                if title_set.is_none()
                    && !clear_title
                    && color_set.is_none()
                    && !clear_color
                    && !pin
                    && !unpin
                {
                    return Err(
                        "'ctl tab' requires at least one of --title, --clear-title, --color, --clear-color, --pin, or --unpin"
                            .to_owned(),
                    );
                }
            }
            let title = if clear_title {
                Some(ControlTabTitleUpdate::Clear)
            } else {
                title_set.map(ControlTabTitleUpdate::Set)
            };
            let color_tag = if clear_color {
                Some(ControlTabColorUpdate::Clear)
            } else {
                color_set.map(ControlTabColorUpdate::Set)
            };
            let pinned = if pin {
                Some(true)
            } else if unpin {
                Some(false)
            } else {
                None
            };
            CtlCommand::Tab {
                pane_id,
                tab_id,
                title,
                color_tag,
                pinned,
            }
        }
        other => {
            return Err(format!(
                "unknown ctl subcommand: '{other}' (expected ls, new, split, send, capture, focus, or tab)"
            ));
        }
    };

    if help {
        return Ok(CliAction::PrintHelp {
            text: CTL_HELP_TEXT,
        });
    }
    Ok(CliAction::Ctl {
        endpoint,
        json,
        command,
    })
}

/// Parses command-line arguments prior to creating a GUI window, GPU, or PTY.
pub(crate) fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut diagnostics = false;
    let mut quit_server = false;
    let mut print_version = false;
    let mut output: Option<PathBuf> = None;
    let mut endpoint = CliEndpointArgs::default();
    let mut json = false;
    let mut help = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        if try_consume_global_flag(&text, &mut iter, &mut endpoint, Some(&mut json), &mut help)? {
            continue;
        }
        if let Some(value) = take_inline_or_next(&text, "--output", &mut iter) {
            let value = value?;
            if value.is_empty() {
                return Err("--output requires a non-empty directory path".to_owned());
            }
            output = Some(PathBuf::from(value));
            continue;
        }
        match text.as_ref() {
            "ctl" => {
                if diagnostics || quit_server || print_version || output.is_some() {
                    return Err(
                        "ctl cannot be combined with --diagnostics, --output, --quit-server, or --version"
                            .to_owned(),
                    );
                }
                if help {
                    return Ok(CliAction::PrintHelp {
                        text: CTL_HELP_TEXT,
                    });
                }
                return parse_ctl_args(iter, endpoint, json);
            }
            "--diagnostics" => diagnostics = true,
            "--quit-server" => quit_server = true,
            "-V" | "--version" => print_version = true,
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }
    if help {
        return Ok(CliAction::PrintHelp {
            text: TOP_HELP_TEXT,
        });
    }
    if print_version {
        if diagnostics
            || quit_server
            || output.is_some()
            || endpoint.instance.is_some()
            || endpoint.pipe.is_some()
        {
            return Err(
                "--version cannot be combined with --diagnostics, --output, --quit-server, --instance, or --pipe"
                    .to_owned(),
            );
        }
        return Ok(CliAction::PrintVersion { json });
    }
    if json {
        return Err("--json can only be used together with 'ctl' or '--version'".to_owned());
    }
    if output.is_some() && !diagnostics {
        return Err("--output can only be used together with --diagnostics".to_owned());
    }
    if diagnostics && quit_server {
        return Err("--diagnostics cannot be combined with --quit-server".to_owned());
    }
    if quit_server {
        Ok(CliAction::QuitServer { endpoint })
    } else if diagnostics {
        Ok(CliAction::ExportDiagnostics { output, endpoint })
    } else {
        Ok(CliAction::RunApp { endpoint })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parser_supports_diagnostics_quit_instance_pipe_and_output() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_cli_args(args(&[])),
            Ok(CliAction::RunApp {
                endpoint: CliEndpointArgs::default()
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--instance", "dev-1", "--pipe=p1"])),
            Ok(CliAction::RunApp {
                endpoint: CliEndpointArgs {
                    instance: Some("dev-1".to_owned()),
                    pipe: Some("p1".to_owned()),
                }
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--quit-server", "--instance=dev-2"])),
            Ok(CliAction::QuitServer {
                endpoint: CliEndpointArgs {
                    instance: Some("dev-2".to_owned()),
                    pipe: None,
                }
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--diagnostics"])),
            Ok(CliAction::ExportDiagnostics {
                output: None,
                endpoint: CliEndpointArgs::default(),
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "--diagnostics",
                "--output",
                "C:\\temp\\diag",
                "--instance",
                "wt-a"
            ])),
            Ok(CliAction::ExportDiagnostics {
                output: Some(PathBuf::from("C:\\temp\\diag")),
                endpoint: CliEndpointArgs {
                    instance: Some("wt-a".to_owned()),
                    pipe: None,
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--diagnostics", "--output=/tmp/diag"])),
            Ok(CliAction::ExportDiagnostics {
                output: Some(PathBuf::from("/tmp/diag")),
                endpoint: CliEndpointArgs::default(),
            })
        );

        assert!(parse_cli_args(args(&["--output", "C:\\temp"])).is_err());
        assert!(parse_cli_args(args(&["--diagnostics", "--output"])).is_err());
        assert!(parse_cli_args(args(&["--diagnostics", "--quit-server"])).is_err());
        assert!(parse_cli_args(args(&["--instance"])).is_err());
        assert!(parse_cli_args(args(&["--instance=   "])).is_err());
        assert!(parse_cli_args(args(&["--pipe"])).is_err());
        assert!(parse_cli_args(args(&["--pipe="])).is_err());
        assert!(parse_cli_args(args(&["--unknown-flag"])).is_err());
        assert!(parse_cli_args(args(&["--json"])).is_err());
    }

    #[test]
    fn cli_parser_supports_ctl_subcommands_global_flags_and_errors() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_cli_args(args(&["--help"])),
            Ok(CliAction::PrintHelp {
                text: TOP_HELP_TEXT
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "-h"])),
            Ok(CliAction::PrintHelp {
                text: CTL_HELP_TEXT
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "split", "-h"])),
            Ok(CliAction::PrintHelp {
                text: CTL_HELP_TEXT
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--json", "--instance", "a", "ctl", "ls"])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs {
                    instance: Some("a".to_owned()),
                    pipe: None,
                },
                json: true,
                command: CtlCommand::Ls,
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "ctl",
                "new",
                "--group=3",
                "--profile",
                "pwsh",
                "--dir",
                r"C:\work",
                "--json"
            ])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: true,
                command: CtlCommand::New {
                    group_id: Some(3),
                    profile_id: Some("pwsh".to_owned()),
                    directory: Some(r"C:\work".to_owned()),
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "ctl",
                "split",
                "--pane",
                "7",
                "--direction",
                "vertical",
                "--pipe=custom"
            ])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs {
                    instance: None,
                    pipe: Some("custom".to_owned()),
                },
                json: false,
                command: CtlCommand::Split {
                    pane_id: Some(7),
                    direction: SplitAxisDto::Vertical,
                    profile_id: None,
                    directory: None,
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "ctl",
                "send",
                "--pane",
                "2",
                "--enter",
                "--no-paste",
                "--",
                "-flag",
                "val"
            ])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: false,
                command: CtlCommand::Send {
                    pane_id: Some(2),
                    text: Some("-flag val".to_owned()),
                    stdin: false,
                    enter: true,
                    no_paste: true,
                    key: None,
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "send", "--key", "Ctrl+C"])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: false,
                command: CtlCommand::Send {
                    pane_id: None,
                    text: None,
                    stdin: false,
                    enter: false,
                    no_paste: false,
                    key: Some(ControlKey::Ctrl('c')),
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "capture", "--lines", "50", "--json"])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: true,
                command: CtlCommand::Capture {
                    pane_id: None,
                    lines: Some(50),
                    last_command: false,
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "focus", "--tab=4"])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: false,
                command: CtlCommand::Focus {
                    pane_id: None,
                    tab_id: Some(4),
                },
            })
        );

        assert!(parse_cli_args(args(&["ctl"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "bogus"])).is_err());
        assert!(parse_cli_args(args(&["--quit-server", "ctl", "ls"])).is_err());
        assert!(
            parse_cli_args(args(&["ctl", "capture", "--lines", "5", "--last-command"])).is_err()
        );
        assert!(parse_cli_args(args(&["ctl", "focus", "--pane", "1", "--tab", "2"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "send"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "send", "--stdin", "hi"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "send", "--key", "enter", "hi"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "send", "--key", "ctrl+1"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "split", "--direction", "diag"])).is_err());

        // `ctl tab` parsing and validation.
        assert_eq!(
            parse_cli_args(args(&["ctl", "tab", "-h"])),
            Ok(CliAction::PrintHelp {
                text: CTL_HELP_TEXT
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "ctl", "tab", "--tab", "3", "--title", "API", "--color", "Green", "--pin", "--json"
            ])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: true,
                command: CtlCommand::Tab {
                    pane_id: None,
                    tab_id: Some(3),
                    title: Some(ControlTabTitleUpdate::Set("API".to_owned())),
                    color_tag: Some(ControlTabColorUpdate::Set(TabColorTagDto::Green)),
                    pinned: Some(true),
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "ctl",
                "tab",
                "--pane=5",
                "--clear-title",
                "--clear-color",
                "--unpin"
            ])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: false,
                command: CtlCommand::Tab {
                    pane_id: Some(5),
                    tab_id: None,
                    title: Some(ControlTabTitleUpdate::Clear),
                    color_tag: Some(ControlTabColorUpdate::Clear),
                    pinned: Some(false),
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["ctl", "tab", "--pin"])),
            Ok(CliAction::Ctl {
                endpoint: CliEndpointArgs::default(),
                json: false,
                command: CtlCommand::Tab {
                    pane_id: None,
                    tab_id: None,
                    title: None,
                    color_tag: None,
                    pinned: Some(true),
                },
            })
        );
        assert!(parse_cli_args(args(&["ctl", "tab"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "tab", "--tab", "1"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "tab", "--color", "magenta"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "tab", "--title", "   "])).is_err());
        assert!(
            parse_cli_args(args(&["ctl", "tab", "--tab", "1", "--pane", "2", "--pin"])).is_err()
        );
        assert!(parse_cli_args(args(&["ctl", "tab", "--title", "a", "--clear-title"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "tab", "--color", "red", "--clear-color"])).is_err());
        assert!(parse_cli_args(args(&["ctl", "tab", "--pin", "--unpin"])).is_err());
    }

    #[test]
    fn cli_parser_and_formatter_support_version_metadata() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_cli_args(args(&["-V"])),
            Ok(CliAction::PrintVersion { json: false })
        );
        assert_eq!(
            parse_cli_args(args(&["--version"])),
            Ok(CliAction::PrintVersion { json: false })
        );
        assert_eq!(
            parse_cli_args(args(&["--version", "--json"])),
            Ok(CliAction::PrintVersion { json: true })
        );
        assert_eq!(
            parse_cli_args(args(&["--json", "-V"])),
            Ok(CliAction::PrintVersion { json: true })
        );
        assert_eq!(
            parse_cli_args(args(&["--version", "--help"])),
            Ok(CliAction::PrintHelp {
                text: TOP_HELP_TEXT
            })
        );

        assert!(parse_cli_args(args(&["--version", "--instance", "a"])).is_err());
        assert!(parse_cli_args(args(&["--version", "--pipe", "p"])).is_err());
        assert!(parse_cli_args(args(&["--version", "--diagnostics"])).is_err());
        assert!(parse_cli_args(args(&["--version", "--quit-server"])).is_err());
        assert!(parse_cli_args(args(&["--version", "ctl", "ls"])).is_err());

        assert_eq!(format_display_version("0.2.0", None, None, None), "0.2.0");
        assert_eq!(
            format_display_version(
                "0.2.0",
                Some("nightly"),
                Some("43629dd0123456789abcdef0123456789abcdef0"),
                Some(42),
            ),
            "0.2.0-nightly.42+43629dd"
        );
        assert_eq!(
            format_display_version(
                "0.2.0",
                Some("nightly"),
                Some("43629dd0123456789abcdef0123456789abcdef0"),
                None,
            ),
            "0.2.0-nightly+43629dd"
        );
        assert_eq!(
            format_display_version(
                "0.2.0",
                Some("stable"),
                Some("43629dd0123456789abcdef0123456789abcdef0"),
                None,
            ),
            "0.2.0+43629dd"
        );
        assert_eq!(
            format_display_version("0.2.0", Some("stable"), None, Some(7)),
            "0.2.0-build.7"
        );

        assert_eq!(
            format_version_output("0.2.0", None, None, None, false),
            "harbor 0.2.0\n"
        );
        assert_eq!(
            format_version_output("0.2.0", None, None, None, true),
            "{\"version\":\"0.2.0\",\"display_version\":\"0.2.0\",\"channel\":null,\"build_number\":null,\"commit\":null}\n"
        );
        assert_eq!(
            format_version_output(
                "0.2.0",
                Some("nightly"),
                Some("43629dd0123456789abcdef0123456789abcdef0"),
                Some(42),
                true,
            ),
            "{\"version\":\"0.2.0\",\"display_version\":\"0.2.0-nightly.42+43629dd\",\"channel\":\"nightly\",\"build_number\":42,\"commit\":\"43629dd0123456789abcdef0123456789abcdef0\"}\n"
        );
        assert_eq!(
            format_version_output(
                "0.2.2",
                Some("stable"),
                Some("43629dd0123456789abcdef0123456789abcdef0"),
                None,
                true,
            ),
            "{\"version\":\"0.2.2\",\"display_version\":\"0.2.2+43629dd\",\"channel\":\"stable\",\"build_number\":null,\"commit\":\"43629dd0123456789abcdef0123456789abcdef0\"}\n"
        );
    }
}
