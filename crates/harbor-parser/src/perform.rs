//! Sink trait for fully recognized VT actions.

use crate::params::Params;

/// Sink for fully recognized VT actions. Implementors provide sequence side effects.
///
/// Core never mentions `Screen`; handlers implement this trait.
pub trait VtHandler {
    fn print(&mut self, ch: char);

    fn execute(&mut self, byte: u8);

    /// The optional marker preserves the CSI private prefix (`?`, `>`, `<`, or `=`).
    fn csi_dispatch(
        &mut self,
        params: &Params,
        intermediates: &[u8],
        action: u8,
        private_marker: Option<u8>,
    );

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);

    /// `command` is the bytes before the first `;`; `payload` is everything after it.
    /// Both slices borrow the parser's bounded OSC buffer for this callback only.
    fn osc_dispatch(&mut self, command: &[u8], payload: &[u8], bell_terminated: bool);

    /// DCS introducer complete (final byte). Payload follows via `dcs_put` until `dcs_unhook`.
    fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], action: u8);

    fn dcs_put(&mut self, byte: u8);

    /// Ends a hooked DCS/APC/PM/SOS string.
    ///
    /// `terminated` is `true` for a completed 7-bit or enabled 8-bit ST, and
    /// `false` when CAN/SUB cancels the string.
    fn dcs_unhook(&mut self, terminated: bool);

    /// APC/PM/SOS start; payload via `dcs_put` until `dcs_unhook`.
    /// `kind` is introducer final (`b'_'`, `b'^'`, `b'X'`).
    fn start_string(&mut self, kind: u8);

    /// Starts a streaming Kitty graphics APC (`ESC _ G ... ST`) without the `4096`-byte string cap.
    fn kitty_graphics_start(&mut self) {}

    /// Delivers one payload byte for the active streaming Kitty graphics APC.
    fn kitty_graphics_put(&mut self, _byte: u8) {}

    /// Ends the active streaming Kitty graphics APC.
    ///
    /// `terminated` is `true` for a completed 7-bit or enabled 8-bit ST, and
    /// `false` when CAN/SUB cancels the frame.
    fn kitty_graphics_end(&mut self, _terminated: bool) {}
}
