//! Streaming VT parser: bridge between `harbor_parser` core and `Screen`.

mod dcs;
mod device_attributes;
mod handlers;
mod hex;
mod mode_query;
mod osc;
mod osc133;
mod osc52;
mod osc7;
mod osc7501;
mod osc7577;
mod osc777;
mod osc8;
mod osc9;
mod osc_color;
mod osc_title;
mod status_strings;
mod xtgettcap;

#[cfg(test)]
mod incremental_tests;
#[cfg(test)]
mod osc52_tests;
#[cfg(test)]
mod osc_action_tests;
#[cfg(test)]
mod osc_benchmark;
#[cfg(test)]
mod tests;

use crate::events::TerminalOutputEvent;
use crate::graphics::KittyGraphicsDecoder;
use crate::model::AltScreenAction;
use crate::screen::Screen;
use dcs::DcsCollector;
use handlers::ScreenHandler;
use harbor_parser::Parser;

/// Streaming terminal parser.
///
/// `TerminalParser` owns only parser state. It mutates a supplied `Screen`, which keeps the
/// renderable grid separate from byte-stream parsing.
#[derive(Debug, Default)]
pub struct TerminalParser {
    inner: Parser,
    dcs: DcsCollector,
    graphics_decoder: KittyGraphicsDecoder,
    output_events: Vec<TerminalOutputEvent>,
    osc7577: osc7577::Osc7577State,
    clipboard_delivery: crate::events::ClipboardDelivery,
    c1_enabled: bool,
}

/// Result of feeding bytes through the parser.
pub struct PutResult {
    /// Number of bytes consumed. Less than input length when a screen switch
    /// was triggered mid-batch; caller should re-feed remaining bytes after
    /// handling the switch.
    pub consumed: usize,
    /// Non-None when the parser dispatched a screen-switch sequence.
    pub alt_request: Option<AltScreenAction>,
}

impl TerminalParser {
    /// Consumes a PTY byte slice incrementally, preserving parser state for the next call.
    /// Returns a `PutResult` indicating how many bytes were consumed and whether an
    /// alternate-screen switch was triggered.
    pub fn put_bytes(&mut self, screen: &mut Screen, bytes: &[u8]) -> PutResult {
        let mut i = 0;
        while i < bytes.len() {
            if self.inner.is_ground_ascii_ready() {
                let ascii_start = i;
                while i < bytes.len() && (0x20..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i > ascii_start {
                    screen.write_ascii_bytes(&bytes[ascii_start..i]);
                    continue;
                }
            }
            let byte = bytes[i];
            i += 1;
            self.inner.advance(
                &mut ScreenHandler {
                    screen,
                    dcs: &mut self.dcs,
                    graphics_decoder: &mut self.graphics_decoder,
                    output_events: &mut self.output_events,
                    osc7577: &mut self.osc7577,
                    clipboard_delivery: self.clipboard_delivery,
                },
                byte,
            );
            if let Some(alt_request) = screen.take_alt_request() {
                return PutResult {
                    consumed: i,
                    alt_request: Some(alt_request),
                };
            }
        }
        PutResult {
            consumed: bytes.len(),
            alt_request: None,
        }
    }

    pub fn set_c1_enabled(&mut self, enabled: bool) {
        self.c1_enabled = enabled;
        self.inner.set_c1_enabled(enabled);
    }

    /// Resets the streaming parser, DCS collector, Kitty graphics decoder, and pending events
    /// back to ground state while preserving delivery and C1 configuration.
    pub(crate) fn reset(&mut self) {
        let mut inner = Parser::default();
        inner.set_c1_enabled(self.c1_enabled);
        self.inner = inner;
        self.dcs.cancel();
        self.graphics_decoder.reset();
        self.output_events.clear();
    }

    /// Configure bounded pending clipboard delivery, independently of host authorization.
    pub fn set_clipboard_delivery(&mut self, delivery: crate::events::ClipboardDelivery) {
        self.clipboard_delivery = delivery;
        if delivery == crate::events::ClipboardDelivery::Discard {
            self.output_events
                .retain(|event| !matches!(event, TerminalOutputEvent::ClipboardWrite(_)));
        }
    }

    /// Installs or clears the per-session OSC 7577 authentication token.
    pub(crate) fn set_osc7577_token(&mut self, token: Option<harbor_pty::Osc7577Token>) {
        self.osc7577.set_token(token);
    }

    pub(crate) fn close_session(&mut self) {
        self.set_clipboard_delivery(crate::events::ClipboardDelivery::Discard);
        self.osc7577.clear_session();
        // A closed tab may stay visible; release partial wire data and its capacity too.
        self.inner = Parser::default();
        self.dcs.cancel();
        self.graphics_decoder.reset();
    }

    pub(crate) fn clipboard_delivery(&self) -> crate::events::ClipboardDelivery {
        self.clipboard_delivery
    }

    pub(crate) fn drain_output_events(&mut self) -> Vec<TerminalOutputEvent> {
        std::mem::take(&mut self.output_events)
    }
}
