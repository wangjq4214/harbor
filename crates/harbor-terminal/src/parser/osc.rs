//! Static routing of completed, bounded OSC payloads into terminal-internal actions.
//!
//! Note: stateful `OSC 7577` authentication is handled directly in `handlers.rs`.
use super::{osc_color, osc_title, osc7, osc8, osc9, osc52, osc133, osc777, osc7501};

pub(super) enum Action {
    ClipboardWrite(crate::events::ClipboardWrite),
    Title(osc_title::Action),
    WorkingDirectory(osc7::Action),
    Hyperlink(osc8::Action),
    Color(osc_color::Action, bool),
    Palette(osc_color::PaletteAction, bool),
    ShellIntegration(osc133::Action),
    Progress(crate::events::ProgressState),
    Notification(crate::events::TerminalNotification),
    ProgramStatus(crate::types::ProgramStatus),
    Project(harbor_config::project::ProjectEvent),
}

/// `None` means consume-ignore, including unknown or malformed commands.
pub(super) fn parse(command: &[u8], payload: &[u8], bell_terminated: bool) -> Option<Action> {
    match command {
        b"52" => osc52::parse(payload).map(Action::ClipboardWrite),
        b"0" | b"1" | b"2" => osc_title::parse(payload).map(Action::Title),
        b"7" => osc7::action(payload).map(Action::WorkingDirectory),
        b"8" => osc8::parse(payload).map(Action::Hyperlink),
        b"9" => osc9::parse(payload).map(|action| match action {
            osc9::Action::Progress(progress) => Action::Progress(progress),
            osc9::Action::WorkingDirectory(wd) => Action::WorkingDirectory(wd),
            osc9::Action::Notification(notification) => Action::Notification(notification),
        }),
        b"4" | b"104" => osc_color::parse_palette(command, payload)
            .map(|action| Action::Palette(action, bell_terminated)),
        b"10" | b"11" | b"12" | b"110" | b"111" | b"112" => {
            osc_color::parse(command, payload).map(|action| Action::Color(action, bell_terminated))
        }
        b"133" => osc133::action(payload).map(Action::ShellIntegration),
        b"777" if payload.starts_with(b"harbor;") => Some(Action::Project(
            harbor_config::project::ProjectEvent::parse(payload),
        )),
        b"777" => payload
            .strip_prefix(b"notify;")
            .and_then(osc777::parse_notify)
            .map(Action::Notification),
        b"7501" => osc7501::parse(payload).map(Action::ProgramStatus),
        _ => None,
    }
}
