//! `harbor.exe ctl` execution, target resolution, JSON formatting, and console attachment.

use std::fmt::Write as _;
use std::io::{self, Read as _, Write as _};

use harbor_config::state_json::push_json_string;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ControlCaptureMode, ControlCapturePayload, ControlFocusTarget, ControlLsPayload,
    ControlPaneLocation, ControlRequest, ControlResponse, ControlSendPayload, ControlSpawnResult,
    ControlTabResult, GroupIdDto, PaneIdDto, RailItemDto, TabIdDto,
};
use harbor_terminal::events::{CommandStatus, ProgramStatusKind, ProgressState};

use crate::cli::CtlCommand;

/// Error classification mapped to `harbor.exe ctl` exit codes (`1` runtime, `2` usage).
#[derive(Debug)]
pub(crate) enum CtlError {
    Usage(String),
    Runtime(String),
}

impl CtlError {
    pub(crate) fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::Runtime(_) => 1,
        }
    }

    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Usage(msg) | Self::Runtime(msg) => msg,
        }
    }
}

/// Attaches to the parent console on Windows only when stdout/stderr are not already redirected.
pub(crate) fn attach_parent_console_if_needed() {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
        use windows::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        };

        fn is_redirected(handle: std::result::Result<HANDLE, windows::core::Error>) -> bool {
            let Ok(h) = handle else {
                return false;
            };
            if h.is_invalid() || h.0.is_null() {
                return false;
            }
            // SAFETY: `h` is a valid non-null handle returned by `GetStdHandle`.
            unsafe { GetFileType(h) != FILE_TYPE_UNKNOWN }
        }

        // SAFETY: Standard console handle queries have no preconditions.
        let out_ok = is_redirected(unsafe { GetStdHandle(STD_OUTPUT_HANDLE) });
        let err_ok = is_redirected(unsafe { GetStdHandle(STD_ERROR_HANDLE) });
        if !out_ok && !err_ok {
            // SAFETY: Best-effort attachment for GUI-subsystem CLI invocations.
            unsafe {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

fn read_env_pane_id() -> Result<Option<u64>, CtlError> {
    let Ok(raw) = std::env::var("HARBOR_PANE_ID") else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed.parse::<u64>().map(Some).map_err(|_| {
        CtlError::Usage(format!(
            "HARBOR_PANE_ID must be an unsigned integer, got '{trimmed}'"
        ))
    })
}

fn resolve_target_pane(explicit: Option<u64>) -> Result<Option<PaneIdDto>, CtlError> {
    if let Some(id) = explicit {
        return Ok(Some(PaneIdDto(id)));
    }
    Ok(read_env_pane_id()?.map(PaneIdDto))
}

fn resolve_tab_target(
    tab_id: Option<u64>,
    pane_id: Option<u64>,
    env_pane_id: Option<u64>,
) -> Option<ControlFocusTarget> {
    if let Some(tid) = tab_id {
        Some(ControlFocusTarget::Tab(TabIdDto(tid)))
    } else if let Some(pid) = pane_id {
        Some(ControlFocusTarget::Pane(PaneIdDto(pid)))
    } else {
        env_pane_id.map(|pid| ControlFocusTarget::Pane(PaneIdDto(pid)))
    }
}

/// Runs one `harbor ctl` command and returns formatted stdout text on success.
pub(crate) fn run_ctl(
    endpoint: &PipeEndpoint,
    json: bool,
    command: CtlCommand,
) -> Result<String, CtlError> {
    let (request, capture_lines) = build_request(command)?;
    let response = crate::ipc_client::send_control_request(endpoint, &request)
        .map_err(|err| CtlError::Runtime(format!("{err:#}")))?;

    match response {
        ControlResponse::Ls(payload) => Ok(if json {
            format_ls_json(&payload)
        } else {
            format_ls_human(&payload)
        }),
        ControlResponse::New(result) => Ok(if json {
            format_spawn_json("new", &result)
        } else {
            format_spawn_human(&result)
        }),
        ControlResponse::Split(result) => Ok(if json {
            format_spawn_json("split", &result)
        } else {
            format_spawn_human(&result)
        }),
        ControlResponse::Sent {
            pane_id,
            session_id,
        } => Ok(if json {
            format_sent_json(pane_id, session_id)
        } else {
            format!("sent pane={} session={}\n", pane_id.0, session_id.0)
        }),
        ControlResponse::Capture(payload) => Ok(if json {
            format_capture_json(&payload, capture_lines)
        } else {
            payload.text
        }),
        ControlResponse::Focused(result) => Ok(if json {
            format_focused_json(&result)
        } else {
            format!(
                "focused tab={} pane={} session={}\n",
                result.tab_id.0, result.pane_id.0, result.session_id.0
            )
        }),
        ControlResponse::Tab(result) => Ok(if json {
            format_tab_json(&result)
        } else {
            format_tab_human(&result)
        }),
        ControlResponse::Error { message } => Err(CtlError::Runtime(message)),
    }
}

/// Writes `text` directly to stdout, ignoring broken-pipe errors only when appropriate.
pub(crate) fn write_stdout(text: &str) -> Result<(), CtlError> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|err| CtlError::Runtime(format!("write stdout: {err}")))
}

fn build_request(command: CtlCommand) -> Result<(ControlRequest, Option<usize>), CtlError> {
    match command {
        CtlCommand::Ls => Ok((ControlRequest::Ls, None)),
        CtlCommand::New {
            group_id,
            profile_id,
            directory,
        } => Ok((
            ControlRequest::New {
                group_id: group_id.map(GroupIdDto),
                profile_id,
                directory,
            },
            None,
        )),
        CtlCommand::Split {
            pane_id,
            direction,
            profile_id,
            directory,
        } => Ok((
            ControlRequest::Split {
                target_pane: resolve_target_pane(pane_id)?,
                direction,
                profile_id,
                directory,
            },
            None,
        )),
        CtlCommand::Send {
            pane_id,
            text,
            stdin,
            enter,
            no_paste,
            key,
        } => {
            let target_pane = resolve_target_pane(pane_id)?;
            let payload = if let Some(k) = key {
                ControlSendPayload::Key(k)
            } else {
                let body = if stdin {
                    let mut buf = String::new();
                    io::stdin()
                        .read_to_string(&mut buf)
                        .map_err(|err| CtlError::Runtime(format!("read stdin: {err}")))?;
                    buf
                } else {
                    text.unwrap_or_default()
                };
                ControlSendPayload::Text {
                    text: body,
                    enter,
                    no_paste,
                }
            };
            Ok((
                ControlRequest::Send {
                    target_pane,
                    payload,
                },
                None,
            ))
        }
        CtlCommand::Capture {
            pane_id,
            lines,
            last_command,
        } => {
            let mode = if last_command {
                ControlCaptureMode::LastCommand
            } else if let Some(n) = lines {
                ControlCaptureMode::Lines(n)
            } else {
                ControlCaptureMode::Visible
            };
            Ok((
                ControlRequest::Capture {
                    target_pane: resolve_target_pane(pane_id)?,
                    mode,
                },
                lines,
            ))
        }
        CtlCommand::Focus { pane_id, tab_id } => {
            let target = if let Some(pid) = pane_id {
                ControlFocusTarget::Pane(PaneIdDto(pid))
            } else if let Some(tid) = tab_id {
                ControlFocusTarget::Tab(TabIdDto(tid))
            } else if let Some(env_pid) = read_env_pane_id()? {
                ControlFocusTarget::Pane(PaneIdDto(env_pid))
            } else {
                return Err(CtlError::Usage(
                    "'ctl focus' requires --pane <id>, --tab <id>, or $HARBOR_PANE_ID".to_owned(),
                ));
            };
            Ok((ControlRequest::Focus { target }, None))
        }
        CtlCommand::Tab {
            pane_id,
            tab_id,
            title,
            color_tag,
            pinned,
        } => {
            let env_pane_id = if tab_id.is_none() && pane_id.is_none() {
                read_env_pane_id()?
            } else {
                None
            };
            let target = resolve_tab_target(tab_id, pane_id, env_pane_id);
            Ok((
                ControlRequest::Tab {
                    target,
                    title,
                    color_tag,
                    pinned,
                },
                None,
            ))
        }
    }
}

fn push_opt_str(out: &mut String, value: Option<&str>) {
    match value {
        Some(s) => push_json_string(out, s),
        None => out.push_str("null"),
    }
}

fn push_opt_display<T: std::fmt::Display>(out: &mut String, value: Option<T>) {
    match value {
        Some(v) => {
            let _ = write!(out, "{v}");
        }
        None => out.push_str("null"),
    }
}

fn command_status_label(status: CommandStatus) -> (&'static str, Option<i32>) {
    match status {
        CommandStatus::Running => ("running", None),
        CommandStatus::Finished(code) => ("finished", code),
    }
}

fn program_status_label(status: ProgramStatusKind) -> &'static str {
    match status {
        ProgramStatusKind::Running => "running",
        ProgramStatusKind::WaitingInput => "waiting_input",
        ProgramStatusKind::Idle => "idle",
        ProgramStatusKind::Error => "error",
    }
}

fn push_progress_json(out: &mut String, progress: ProgressState) {
    let (state, percent) = match progress {
        ProgressState::Hidden => ("hidden", None),
        ProgressState::Indeterminate => ("indeterminate", None),
        ProgressState::Normal(p) => ("normal", p),
        ProgressState::Error(p) => ("error", p),
        ProgressState::Paused(p) => ("paused", p),
    };
    let _ = write!(out, "{{\"state\":\"{state}\",\"percent\":");
    push_opt_display(out, percent);
    out.push('}');
}

pub(crate) fn format_ls_json(payload: &ControlLsPayload) -> String {
    let mut out = String::new();
    out.push_str("{\"active_tab\":");
    push_opt_display(&mut out, payload.active_tab.map(|t| t.0));
    out.push_str(",\"groups\":[");
    for (idx, g) in payload.groups.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        let _ = write!(out, "{}", g.id.0);
        out.push_str(",\"name\":");
        push_json_string(&mut out, &g.name);
        out.push_str(",\"default_directory\":");
        push_opt_str(&mut out, g.default_directory.as_deref());
        let _ = write!(
            out,
            ",\"collapsed\":{},\"persistent\":{}}}",
            g.collapsed, g.persistent
        );
    }
    out.push_str("],\"rail_order\":[");
    for (idx, item) in payload.rail_order.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        match item {
            RailItemDto::Tab(id) => {
                let _ = write!(out, "{{\"type\":\"tab\",\"id\":{}}}", id.0);
            }
            RailItemDto::Group(id) => {
                let _ = write!(out, "{{\"type\":\"group\",\"id\":{}}}", id.0);
            }
        }
    }
    out.push_str("],\"tabs\":[");
    for (tidx, t) in payload.tabs.iter().enumerate() {
        if tidx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"id\":{},\"group_id\":", t.id.0);
        push_opt_display(&mut out, t.group_id.map(|g| g.0));
        out.push_str(",\"title\":");
        push_json_string(&mut out, &t.title);
        out.push_str(",\"custom_title\":");
        push_opt_str(&mut out, t.custom_title.as_deref());
        out.push_str(",\"color_tag\":");
        push_opt_str(&mut out, t.color_tag.map(|c| c.as_str()));
        let _ = write!(
            out,
            ",\"pinned\":{},\"active\":{},\"focused_pane\":{},\"maximized_pane\":",
            t.pinned, t.active, t.focused_pane.0
        );
        push_opt_display(&mut out, t.maximized_pane.map(|p| p.0));
        let _ = write!(
            out,
            ",\"broadcast_input\":{},\"unread\":{},\"needs_attention\":{},\"panes\":[",
            t.broadcast_input, t.unread, t.needs_attention
        );
        for (pidx, p) in t.panes.iter().enumerate() {
            if pidx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"pane_id\":{},\"session_id\":{},\"tab_id\":{},\"focused\":{},\"active\":{},\"title\":",
                p.pane_id.0, p.session_id.0, p.tab_id.0, p.focused, p.active
            );
            push_json_string(&mut out, &p.title);
            out.push_str(",\"profile_id\":");
            push_opt_str(&mut out, p.profile_id.as_deref());
            out.push_str(",\"cwd\":");
            push_opt_str(&mut out, p.cwd.as_deref());
            let _ = write!(
                out,
                ",\"rows\":{},\"cols\":{},\"is_alt_screen\":{},\"unread\":{},\"needs_attention\":{},\"command_status\":",
                p.rows, p.cols, p.is_alt_screen, p.unread, p.needs_attention
            );
            match p.command_status {
                Some(cs) => {
                    let (state, code) = command_status_label(cs);
                    out.push_str("{\"state\":");
                    push_json_string(&mut out, state);
                    out.push_str(",\"exit_code\":");
                    push_opt_display(&mut out, code);
                    out.push('}');
                }
                None => out.push_str("null"),
            }
            out.push_str(",\"progress\":");
            push_progress_json(&mut out, p.progress);
            out.push_str(",\"program_status\":");
            push_opt_str(&mut out, p.program_status.map(program_status_label));
            out.push('}');
        }
        out.push_str("]}");
    }
    out.push_str("]}\n");
    out
}

fn format_ls_human(payload: &ControlLsPayload) -> String {
    let mut out = String::new();
    for g in &payload.groups {
        let _ = writeln!(
            out,
            "GROUP {} {} collapsed={} persistent={} dir={}",
            g.id.0,
            g.name,
            g.collapsed,
            g.persistent,
            g.default_directory.as_deref().unwrap_or("-")
        );
    }
    for t in &payload.tabs {
        let active_mark = if t.active { "*" } else { " " };
        let group_label = t
            .group_id
            .map_or_else(|| "-".to_owned(), |g| g.0.to_string());
        let custom_title = t
            .custom_title
            .as_deref()
            .map_or_else(|| "-".to_owned(), |s| format!("{s:?}"));
        let color_tag = t.color_tag.map_or("-", |c| c.as_str());
        let _ = writeln!(
            out,
            "TAB{active_mark} {} group={} title={:?} custom_title={} color_tag={} pinned={} broadcast={} unread={} attention={}",
            t.id.0,
            group_label,
            t.title,
            custom_title,
            color_tag,
            t.pinned,
            t.broadcast_input,
            t.unread,
            t.needs_attention
        );
        for p in &t.panes {
            let focus_mark = if p.active {
                "*"
            } else if p.focused {
                "+"
            } else {
                " "
            };
            let cwd = p.cwd.as_deref().unwrap_or("-");
            let status = p.program_status.map(program_status_label).unwrap_or("-");
            let _ = writeln!(
                out,
                "  PANE{focus_mark} {} session={} {}x{} alt={} status={} title={:?} cwd={}",
                p.pane_id.0, p.session_id.0, p.cols, p.rows, p.is_alt_screen, status, p.title, cwd
            );
        }
    }
    out
}

fn write_pane_location_fields(out: &mut String, loc: &ControlPaneLocation) {
    let _ = write!(
        out,
        "\"tab_id\":{},\"pane_id\":{},\"session_id\":{}",
        loc.tab_id.0, loc.pane_id.0, loc.session_id.0
    );
}

pub(crate) fn format_spawn_json(action: &str, result: &ControlPaneLocation) -> String {
    let mut out = String::new();
    out.push_str("{\"action\":");
    push_json_string(&mut out, action);
    out.push(',');
    write_pane_location_fields(&mut out, result);
    out.push_str("}\n");
    out
}

fn format_spawn_human(result: &ControlSpawnResult) -> String {
    format!(
        "tab={} pane={} session={}\n",
        result.tab_id.0, result.pane_id.0, result.session_id.0
    )
}

pub(crate) fn format_sent_json(
    pane_id: PaneIdDto,
    session_id: harbor_ipc::protocol::SessionIdDto,
) -> String {
    format!(
        "{{\"pane_id\":{},\"session_id\":{},\"sent\":true}}\n",
        pane_id.0, session_id.0
    )
}

pub(crate) fn format_capture_json(payload: &ControlCapturePayload, lines: Option<usize>) -> String {
    let mode_label = match payload.mode {
        ControlCaptureMode::Visible => "visible",
        ControlCaptureMode::Lines(_) => "lines",
        ControlCaptureMode::LastCommand => "last_command",
    };
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"pane_id\":{},\"session_id\":{},\"mode\":",
        payload.pane_id.0, payload.session_id.0
    );
    push_json_string(&mut out, mode_label);
    out.push_str(",\"lines\":");
    push_opt_display(&mut out, lines);
    out.push_str(",\"text\":");
    push_json_string(&mut out, &payload.text);
    out.push_str("}\n");
    out
}

pub(crate) fn format_focused_json(result: &ControlPaneLocation) -> String {
    let mut out = String::from("{");
    write_pane_location_fields(&mut out, result);
    out.push_str("}\n");
    out
}

pub(crate) fn format_tab_json(result: &ControlTabResult) -> String {
    let mut out = String::new();
    let _ = write!(out, "{{\"tab_id\":{},\"title\":", result.tab_id.0);
    push_json_string(&mut out, &result.title);
    out.push_str(",\"custom_title\":");
    push_opt_str(&mut out, result.custom_title.as_deref());
    out.push_str(",\"color_tag\":");
    push_opt_str(&mut out, result.color_tag.map(|c| c.as_str()));
    let _ = writeln!(out, ",\"pinned\":{}}}", result.pinned);
    out
}

fn format_tab_human(result: &ControlTabResult) -> String {
    let custom_title = result
        .custom_title
        .as_deref()
        .map_or_else(|| "-".to_owned(), |s| format!("{s:?}"));
    let color_tag = result.color_tag.map_or("-", |c| c.as_str());
    format!(
        "tab={} title={:?} custom_title={} color_tag={} pinned={}\n",
        result.tab_id.0, result.title, custom_title, color_tag, result.pinned
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_config::state_json::{JsonValue, find_field, parse_json};
    use harbor_ipc::protocol::{
        ControlPaneDto, ControlTabDto, SessionIdDto, TabColorTagDto, TabGroupDto,
    };

    #[test]
    fn formatted_json_outputs_are_valid_rfc8259_with_special_chars() {
        let ls = ControlLsPayload {
            groups: vec![TabGroupDto {
                id: GroupIdDto(1),
                name: "Dev \"Alpha\"".to_owned(),
                default_directory: Some(r"C:\work\a\b".to_owned()),
                color_tag: None,
                collapsed: false,
                persistent: true,
            }],
            rail_order: vec![RailItemDto::Group(GroupIdDto(1))],
            active_tab: Some(TabIdDto(2)),
            tabs: vec![ControlTabDto {
                id: TabIdDto(2),
                group_id: Some(GroupIdDto(1)),
                title: "API \"1\"".to_owned(),
                custom_title: Some("API \"1\"".to_owned()),
                color_tag: Some(TabColorTagDto::Green),
                pinned: true,
                active: true,
                focused_pane: PaneIdDto(5),
                maximized_pane: None,
                broadcast_input: false,
                unread: false,
                needs_attention: true,
                panes: vec![ControlPaneDto {
                    pane_id: PaneIdDto(5),
                    session_id: SessionIdDto(8),
                    tab_id: TabIdDto(2),
                    focused: true,
                    active: true,
                    title: "标题\t\"x\"".to_owned(),
                    profile_id: Some("default".to_owned()),
                    cwd: Some(r"C:\Users\中文\repo".to_owned()),
                    rows: 24,
                    cols: 80,
                    is_alt_screen: false,
                    unread: false,
                    needs_attention: true,
                    command_status: Some(CommandStatus::Finished(Some(2))),
                    progress: ProgressState::Normal(Some(50)),
                    program_status: Some(ProgramStatusKind::WaitingInput),
                }],
            }],
        };

        let ls_json = format_ls_json(&ls);
        let JsonValue::Object(ls_obj) = parse_json(&ls_json, 32).expect("valid ls json") else {
            panic!("expected ls object");
        };
        let tabs = find_field(&ls_obj, "tabs").unwrap().as_array().unwrap();
        let JsonValue::Object(tab_obj) = &tabs[0] else {
            panic!("expected tab object");
        };
        assert_eq!(
            find_field(tab_obj, "custom_title").and_then(JsonValue::as_str),
            Some("API \"1\"")
        );
        assert_eq!(
            find_field(tab_obj, "color_tag").and_then(JsonValue::as_str),
            Some("green")
        );
        assert_eq!(
            find_field(tab_obj, "pinned").and_then(JsonValue::as_bool),
            Some(true)
        );
        let ls_human = format_ls_human(&ls);
        assert!(ls_human.contains("custom_title=\"API \\\"1\\\"\""));
        assert!(ls_human.contains("color_tag=green"));
        assert!(ls_human.contains("pinned=true"));

        let tab_result = ControlTabResult {
            tab_id: TabIdDto(2),
            title: "pwsh".to_owned(),
            custom_title: None,
            color_tag: None,
            pinned: false,
        };
        let tab_json = format_tab_json(&tab_result);
        let JsonValue::Object(tab_res_obj) =
            parse_json(&tab_json, 32).expect("valid tab result json")
        else {
            panic!("expected tab result object");
        };
        assert_eq!(
            find_field(&tab_res_obj, "tab_id").and_then(JsonValue::as_u64),
            Some(2)
        );
        assert!(matches!(
            find_field(&tab_res_obj, "custom_title"),
            Some(JsonValue::Null)
        ));
        assert!(matches!(
            find_field(&tab_res_obj, "color_tag"),
            Some(JsonValue::Null)
        ));
        assert_eq!(
            find_field(&tab_res_obj, "pinned").and_then(JsonValue::as_bool),
            Some(false)
        );
        assert_eq!(
            format_tab_human(&tab_result),
            "tab=2 title=\"pwsh\" custom_title=- color_tag=- pinned=false\n"
        );
        assert!(
            parse_json(
                &format_spawn_json(
                    "new",
                    &ControlSpawnResult {
                        tab_id: TabIdDto(1),
                        pane_id: PaneIdDto(2),
                        session_id: SessionIdDto(3),
                    }
                ),
                32
            )
            .is_ok()
        );
        assert!(parse_json(&format_sent_json(PaneIdDto(2), SessionIdDto(3)), 32).is_ok());
        assert!(
            parse_json(
                &format_capture_json(
                    &ControlCapturePayload {
                        pane_id: PaneIdDto(2),
                        session_id: SessionIdDto(3),
                        mode: ControlCaptureMode::Lines(10),
                        text: "line1\n\"quoted\" \\ 世界\x07".to_owned(),
                    },
                    Some(10),
                ),
                32
            )
            .is_ok()
        );
        assert!(
            parse_json(
                &format_focused_json(&ControlPaneLocation {
                    tab_id: TabIdDto(1),
                    pane_id: PaneIdDto(2),
                    session_id: SessionIdDto(3),
                }),
                32
            )
            .is_ok()
        );
    }

    #[test]
    fn resolve_tab_target_follows_explicit_then_env_then_active_fallback() {
        assert_eq!(
            resolve_tab_target(Some(3), None, Some(9)),
            Some(ControlFocusTarget::Tab(TabIdDto(3)))
        );
        assert_eq!(
            resolve_tab_target(None, Some(4), Some(9)),
            Some(ControlFocusTarget::Pane(PaneIdDto(4)))
        );
        assert_eq!(
            resolve_tab_target(None, None, Some(9)),
            Some(ControlFocusTarget::Pane(PaneIdDto(9)))
        );
        assert_eq!(resolve_tab_target(None, None, None), None);
    }
}
