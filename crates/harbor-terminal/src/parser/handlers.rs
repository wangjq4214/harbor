//! Screen-backed `VtHandler` adapter — all current execute/dispatch behavior.

use super::dcs::DcsCollector;
use super::device_attributes::{PRIMARY_REPLY, SECONDARY_REPLY, accepts_default_query};
use super::mode_query;
use super::osc::{self, Action};
use super::{osc_color, osc_title, osc7, osc8, osc133, osc7577};
use crate::model::{CharacterProtection, CursorStyleArg};
use crate::screen::Screen;

use crate::events::TerminalOutputEvent;
use crate::graphics::KittyGraphicsDecoder;
use harbor_parser::{Params, VtHandler};

fn has_plain_params(params: &Params, max_len: usize) -> bool {
    params.len() <= max_len && (0..params.len()).all(|i| params.sub_params_len(i) == Some(1))
}

/// Applies recognized VT actions to a `Screen`.
pub struct ScreenHandler<'a> {
    pub screen: &'a mut Screen,
    pub dcs: &'a mut DcsCollector,
    pub graphics_decoder: &'a mut KittyGraphicsDecoder,
    pub output_events: &'a mut Vec<TerminalOutputEvent>,
    pub osc7577: &'a mut osc7577::Osc7577State,
    pub clipboard_delivery: crate::events::ClipboardDelivery,
}

impl ScreenHandler<'_> {
    /// Queues a cursor-position report in private (`?`) or standard form.
    fn push_cpr(&mut self, private: bool) {
        let (row, col) = self.screen.cpr_coordinates();
        let reply = if private {
            format!("\x1b[?{row};{col}R")
        } else {
            format!("\x1b[{row};{col}R")
        };
        self.screen.push_reply(reply.as_bytes());
    }
}

impl VtHandler for ScreenHandler<'_> {
    fn print(&mut self, ch: char) {
        self.screen.write_char(ch);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x05 | 0x07 => {}
            0x08 => self.screen.backspace(),
            0x09 => self.screen.horizontal_tab(),
            0x0a..=0x0c => self.screen.line_feed(),
            0x0d => self.screen.carriage_return(),
            0x0e => self.screen.set_active_charset(1),
            0x0f => self.screen.set_active_charset(0),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        intermediates: &[u8],
        action: u8,
        private_marker: Option<u8>,
    ) {
        if intermediates == b"$" && action == b'p' && matches!(private_marker, None | Some(b'?')) {
            if let Some(param) = mode_query::param(params) {
                let private = private_marker == Some(b'?');
                let reply =
                    mode_query::reply(param, self.screen.mode_status(private, param), private);
                self.screen.push_reply(&reply);
            }
            return;
        }

        match private_marker {
            Some(b'?') => {
                match action {
                    b'h' | b'l' => {
                        let enabled = action == b'h';
                        for param in params.iter_flat().flatten() {
                            self.screen.set_private_mode(param, enabled);
                        }
                    }
                    b'J' => self.screen.selective_erase_display(params.get_or(0, 0)),
                    b'K' => self.screen.selective_erase_line(params.get_or(0, 0)),
                    b'n' => {
                        let mode = params.get_or(0, 0);
                        if mode == 6 {
                            // Private CPR (Cursor Position Report)
                            self.push_cpr(true);
                        }
                    }
                    b'u' if intermediates.is_empty() => {
                        let valid_empty = params.is_empty()
                            || (has_plain_params(params, 1) && params.get(0).is_none());
                        if valid_empty {
                            let reply = format!("\x1b[?{}u", self.screen.kitty_keyboard_flags());
                            self.screen.push_reply(reply.as_bytes());
                        }
                    }
                    b'm' if intermediates.is_empty()
                        && has_plain_params(params, 1)
                        && params.get(0) == Some(4) =>
                    {
                        let reply = format!("\x1b[>4;{}m", self.screen.modify_other_keys());
                        self.screen.push_reply(reply.as_bytes());
                    }
                    b'W' if intermediates.is_empty()
                        && has_plain_params(params, 1)
                        && params.get(0) == Some(5) =>
                    {
                        self.screen.reset_tab_stops();
                    }
                    _ => {
                        tracing::warn!(
                            "unsupported private CSI sequence: params={:?} final=0x{action:02x}",
                            params.iter_flat().collect::<Vec<_>>(),
                        );
                    }
                }
                return;
            }
            Some(b'>') => {
                if intermediates.is_empty() {
                    match action {
                        b'c' if accepts_default_query(params) => {
                            self.screen.push_reply(SECONDARY_REPLY);
                        }
                        b'u' if has_plain_params(params, 1) => {
                            self.screen.push_kitty_keyboard_flags(params.get_or(0, 0));
                        }
                        b'm' if has_plain_params(params, 2) && params.get(0) == Some(4) => {
                            let level = if params.len() == 1 {
                                0
                            } else {
                                params.get_or(1, 0)
                            };
                            if let Ok(level) = u8::try_from(level) {
                                self.screen.set_modify_other_keys(level);
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            Some(b'<') => {
                if intermediates.is_empty() && action == b'u' {
                    if has_plain_params(params, 1) {
                        self.screen.pop_kitty_keyboard_flags(params.get_or(0, 1));
                    }
                } else {
                    tracing::warn!(
                        "unsupported CSI private marker 0x3c: params={:?} final=0x{action:02x}",
                        params.iter_flat().collect::<Vec<_>>(),
                    );
                }
                return;
            }
            Some(b'=') => {
                if intermediates.is_empty() && action == b'u' && has_plain_params(params, 2) {
                    self.screen
                        .set_kitty_keyboard_flags(params.get_or(0, 0), params.get_or(1, 1));
                }
                return;
            }
            Some(marker) => {
                tracing::warn!(
                    "unsupported CSI private marker 0x{marker:02x}: params={:?} final=0x{action:02x}",
                    params.iter_flat().collect::<Vec<_>>(),
                );
                return;
            }
            None => {}
        }

        if !intermediates.is_empty() {
            match (intermediates, action) {
                (b" ", b'q') => match params.get_or(0, 0) {
                    0 => self.screen.reset_cursor_style(),
                    ps => self.screen.set_cursor_style(CursorStyleArg::from_param(ps)),
                },
                (b"!", b'p') => self.screen.soft_reset(),
                (b"\"", b'q') => self
                    .screen
                    .set_character_protection(CharacterProtection::from_param(params.get_or(0, 0))),
                (b"$", b'z') => self.screen.decera(params),
                (b"$", b'{') => self.screen.decsera(params),
                (b"$", b'x') => self.screen.decfra(params),
                (b"$", b'v') => self.screen.deccra(params),
                (b"$", b'r') => self.screen.deccara(params),
                (b"$", b't') => self.screen.decrara(params),
                _ => tracing::warn!(
                    "unsupported CSI intermediates {intermediates:?}: params={:?} final=0x{action:02x}",
                    params.iter_flat().collect::<Vec<_>>(),
                ),
            }
            return;
        }

        match action {
            b'c' => {
                if accepts_default_query(params) {
                    self.screen.push_reply(PRIMARY_REPLY);
                }
            }
            b'A' => self.screen.cursor_up(params.get_or(0, 1)),
            // VPR (`e`) is an alias of CUD (`B`).
            b'B' | b'e' => self.screen.cursor_down(params.get_or(0, 1)),
            // HPR (`a`) is an alias of CUF (`C`).
            b'C' | b'a' => self.screen.cursor_right(params.get_or(0, 1)),
            b'D' => self.screen.cursor_left(params.get_or(0, 1)),
            b'E' => {
                let n = params.get_or(0, 1);
                self.screen.cursor_down(n);
                self.screen.carriage_return();
            }
            b'F' => {
                let n = params.get_or(0, 1);
                self.screen.cursor_up(n);
                self.screen.carriage_return();
            }
            // HPA (`` ` ``) is an alias of CHA (`G`).
            b'G' | b'`' => self.screen.set_cursor_col(params.get_or(0, 1)),
            b'H' | b'f' => {
                self.screen
                    .set_cursor_position(params.get_or(0, 1), params.get_or(1, 1));
            }
            b'J' => self.screen.erase_display(params.get_or(0, 0)),
            b'K' => self.screen.erase_line(params.get_or(0, 0)),
            b'd' => {
                self.screen.set_cursor_row(params.get_or(0, 1));
            }
            b'g' => {
                self.screen.clear_tab_stops(params.get_or(0, 0));
            }
            b'I' => self.screen.forward_tab(params.get_or(0, 1).max(1)),
            b'Z' => self.screen.backward_tab(params.get_or(0, 1).max(1)),
            b'b' => {
                self.screen.repeat_char(params.get_or(0, 1));
            }
            b'm' => self.screen.set_sgr(params),
            b'X' => self.screen.erase_chars(params.get_or(0, 1)),
            b'r' => self
                .screen
                .set_scroll_region(params.get_or(0, 0), params.get_or(1, 0)),
            b's' => {
                if self.screen.margin_mode() {
                    self.screen
                        .set_left_right_margins(params.get_or(0, 0), params.get_or(1, 0));
                } else {
                    self.screen.save_cursor();
                }
            }
            b'u' => self.screen.restore_cursor(),
            b'@' => self.screen.insert_chars(params.get_or(0, 1)),
            b'P' => self.screen.delete_chars(params.get_or(0, 1)),
            b'L' => self.screen.insert_lines(params.get_or(0, 1)),
            b'M' => self.screen.delete_lines(params.get_or(0, 1)),
            b'S' => self.screen.scroll_up_region(params.get_or(0, 1)),
            b'T' => self.screen.scroll_down_region(params.get_or(0, 1)),
            b'n' => {
                let mode = params.get_or(0, 0);
                match mode {
                    5 => {
                        // Device Status Report: status OK
                        self.screen.push_reply(b"\x1b[0n");
                    }
                    6 => {
                        // Standard CPR
                        self.push_cpr(false);
                    }
                    _ => {}
                }
            }
            b'h' | b'l' => {
                let enabled = action == b'h';
                for param in params.iter_flat().flatten() {
                    self.screen.set_standard_mode(param, enabled);
                }
            }
            _ => {
                tracing::warn!(
                    "unsupported CSI sequence: params={:?} final=0x{:02x}",
                    params.iter_flat().collect::<Vec<_>>(),
                    action,
                );
            }
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        if !intermediates.is_empty() {
            match (intermediates, byte) {
                (b"(", charset) => self.screen.designate_g0(charset),
                (b")", charset) => self.screen.designate_g1(charset),
                (b"*", charset) => self.screen.designate_g2(charset),
                (b"+", charset) => self.screen.designate_g3(charset),
                (b"#", b'8') => self.screen.decaln(),
                _ => {}
            }
            return;
        }

        match byte {
            b'N' => {
                self.screen.single_shift_2();
            }
            b'O' => {
                self.screen.single_shift_3();
            }
            b'c' => {
                self.screen.reset_display();
                self.graphics_decoder.reset();
                self.output_events.push(TerminalOutputEvent::TitleReset);
                self.output_events
                    .push(TerminalOutputEvent::WorkingDirectoryReset);
                self.output_events
                    .push(TerminalOutputEvent::ShellIntegrationReset);
                self.output_events
                    .push(TerminalOutputEvent::ProgressChanged(
                        crate::events::ProgressState::Hidden,
                    ));
                self.output_events
                    .push(TerminalOutputEvent::ProgramStatusReset);
            }
            b'D' => {
                self.screen.index();
            }
            b'E' => {
                self.screen.newline();
            }
            b'M' => {
                self.screen.reverse_index();
            }
            b'H' => {
                self.screen.set_tab_stop();
            }
            b'7' => {
                self.screen.save_cursor();
            }
            b'8' => {
                self.screen.restore_cursor();
            }
            b'=' => {
                self.screen.set_application_keypad(true);
            }
            b'>' => {
                self.screen.set_application_keypad(false);
            }
            b'Z' => self.screen.push_reply(PRIMARY_REPLY),
            _ => {
                tracing::warn!("unsupported escape sequence: ESC 0x{byte:02x}");
            }
        }
    }

    fn osc_dispatch(&mut self, command: &[u8], payload: &[u8], bell_terminated: bool) {
        if command == b"7577" {
            if let Some(event) = self.osc7577.process(payload) {
                self.output_events
                    .push(TerminalOutputEvent::ProgramResume(event));
            }
            return;
        }
        // Denied delivery and an occupied First slot need not allocate decoded candidates.
        if command == b"52"
            && (self.clipboard_delivery == crate::events::ClipboardDelivery::Discard
                || (self.clipboard_delivery == crate::events::ClipboardDelivery::First
                    && self
                        .output_events
                        .iter()
                        .any(|event| matches!(event, TerminalOutputEvent::ClipboardWrite(_)))))
        {
            tracing::debug!("OSC 52 write ignored by delivery policy");
            return;
        }
        let Some(action) = osc::parse(command, payload, bell_terminated) else {
            if command == b"52" {
                tracing::debug!("OSC 52 request ignored: unsupported or invalid write");
            }
            return;
        };
        match action {
            Action::ClipboardWrite(write) => {
                // Remove, then append: replacement must not jump ahead of intervening events.
                self.output_events
                    .retain(|event| !matches!(event, TerminalOutputEvent::ClipboardWrite(_)));
                self.output_events
                    .push(TerminalOutputEvent::ClipboardWrite(write));
            }
            Action::Title(osc_title::Action::Change(title)) => self
                .output_events
                .push(TerminalOutputEvent::TitleChanged(title)),
            Action::Title(osc_title::Action::Reset) => {
                self.output_events.push(TerminalOutputEvent::TitleReset);
            }
            Action::WorkingDirectory(osc7::Action::Change(metadata)) => self
                .output_events
                .push(TerminalOutputEvent::WorkingDirectoryChanged(metadata)),
            Action::WorkingDirectory(osc7::Action::Reset) => self
                .output_events
                .push(TerminalOutputEvent::WorkingDirectoryReset),
            Action::Hyperlink(osc8::Action::Open { uri, id }) => {
                self.screen.open_hyperlink(uri, id);
            }
            Action::Hyperlink(osc8::Action::Close) => self.screen.close_hyperlink(),
            Action::Color(osc_color::Action::Set(slot, rgb), _) => {
                self.screen.set_default_color_rgb(slot, rgb);
            }
            Action::Color(osc_color::Action::Query(slot), bell_terminated) => {
                let reply =
                    osc_color::format_query(slot, self.screen.default_color(slot), bell_terminated);
                self.screen.push_reply(reply.as_bytes());
            }
            Action::Color(osc_color::Action::Reset(slot), _) => {
                self.screen.reset_default_color(slot);
            }
            Action::Palette(action, bell_terminated) => match action {
                osc_color::PaletteAction::Entries(entries) => {
                    for entry in entries {
                        match entry {
                            osc_color::PaletteEntry::Set(index, rgb) => {
                                self.screen.set_indexed_color_rgb(index, rgb);
                            }
                            osc_color::PaletteEntry::Query(index) => {
                                let reply = osc_color::format_palette_query(
                                    index,
                                    self.screen.indexed_color(index),
                                    bell_terminated,
                                );
                                self.screen.push_reply(reply.as_bytes());
                            }
                            osc_color::PaletteEntry::Reset(index) => {
                                self.screen.reset_indexed_color(index);
                            }
                        }
                    }
                }
                osc_color::PaletteAction::ResetAll => {
                    for index in 0..=255 {
                        self.screen.reset_indexed_color(index);
                    }
                }
            },
            Action::ShellIntegration(osc133::Action::Marker(marker)) => {
                self.screen.record_shell_integration_marker(marker);
                self.output_events
                    .push(TerminalOutputEvent::ShellIntegration(marker));
            }
            Action::ShellIntegration(osc133::Action::Reset) => {
                self.screen.reset_shell_integration();
                self.output_events
                    .push(TerminalOutputEvent::ShellIntegrationReset);
            }
            Action::Progress(progress) => {
                self.screen.set_progress_state(progress);
                self.output_events
                    .push(TerminalOutputEvent::ProgressChanged(progress));
            }
            Action::Notification(notification) => {
                self.output_events
                    .push(TerminalOutputEvent::Notification(notification));
            }
            Action::ProgramStatus(status) => {
                self.screen.set_program_status(Some(status.clone()));
                self.output_events
                    .push(TerminalOutputEvent::ProgramStatusChanged(status));
            }
            Action::Osc777Extension(payload) => self
                .output_events
                .push(TerminalOutputEvent::Osc777Extension(payload)),
        }
    }

    fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.dcs.hook(params, intermediates, action);
    }

    fn dcs_put(&mut self, byte: u8) {
        self.dcs.put(byte);
    }

    fn dcs_unhook(&mut self, terminated: bool) {
        self.dcs.finish(self.screen, terminated);
    }

    fn start_string(&mut self, kind: u8) {
        self.dcs.cancel();
        tracing::trace!("start string family 0x{kind:02x}");
    }

    fn kitty_graphics_start(&mut self) {
        self.graphics_decoder.start();
    }

    fn kitty_graphics_put(&mut self, byte: u8) {
        self.graphics_decoder.put(byte);
    }

    fn kitty_graphics_end(&mut self, terminated: bool) {
        let Some(action) = self.graphics_decoder.finish(terminated) else {
            return;
        };
        self.screen.apply_graphics_action(action);
    }
}
