//! Mouse/pointer event encoding for legacy X10, UTF-8, URXVT, SGR, and SGR-pixel reporting.

use crate::input::InputModes;
use crate::model::{MouseEncoding, MouseTrackingMode};
use crate::types::{
    TerminalModifiers, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};

pub(super) fn encode_pointer(pointer: &TerminalPointerEvent, modes: InputModes) -> Option<Vec<u8>> {
    if matches!(pointer.phase, TerminalPointerPhase::Cancel) {
        return None;
    }
    let tracking = modes.mouse_tracking;
    let is_motion = matches!(pointer.phase, TerminalPointerPhase::Move);
    let should_report = match tracking {
        MouseTrackingMode::Disabled => false,
        MouseTrackingMode::Button => !is_motion,
        MouseTrackingMode::ButtonMotion => {
            !is_motion || pointer.button != TerminalPointerButton::None
        }
        MouseTrackingMode::AnyMotion => true,
    };
    if !should_report {
        return None;
    }

    let encoding = modes.mouse_encoding();
    let col = report_coordinate(pointer.position.0)?;
    let row = report_coordinate(pointer.position.1)?;
    // Reject whole reports instead of wrapping or clamping encoding overflows.
    match encoding {
        MouseEncoding::Legacy if col > 223 || row > 223 => return None,
        MouseEncoding::Utf8 if col > 2015 || row > 2015 => return None,
        _ => {}
    }
    let sgr = matches!(encoding, MouseEncoding::Sgr | MouseEncoding::SgrPixel);
    let modifiers = mouse_modifier_code(pointer.modifiers);
    let mut bytes = Vec::new();
    if let TerminalPointerPhase::WheelLine { dx, dy }
    | TerminalPointerPhase::WheelPixel { dx, dy } = pointer.phase
    {
        // Preserve vertical multiplicity; dual-axis SGR order is vertical, horizontal.
        if dy.is_finite() && dy != 0.0 {
            append_mouse_report(
                &mut bytes,
                encoding,
                (if dy > 0.0 { 64 } else { 65 }) | modifiers,
                col,
                row,
                false,
            );
        }
        // winit positive dx moves content right (reveals the left).
        if sgr && dx.is_finite() && dx != 0.0 {
            append_mouse_report(
                &mut bytes,
                encoding,
                (if dx > 0.0 { 66 } else { 67 }) | modifiers,
                col,
                row,
                false,
            );
        }
    } else {
        let release = matches!(pointer.phase, TerminalPointerPhase::Up);
        let button = if release && !sgr {
            3
        } else {
            match pointer.button {
                TerminalPointerButton::None => 3,
                TerminalPointerButton::Left => 0,
                TerminalPointerButton::Middle => 1,
                TerminalPointerButton::Right => 2,
            }
        };
        let button = button | modifiers | if is_motion { 32 } else { 0 };
        append_mouse_report(&mut bytes, encoding, button, col, row, release);
    }
    (!bytes.is_empty()).then_some(bytes)
}

/// Positions are zero-based cells or physical pixels. Negative finite samples
/// clamp to the content origin; non-finite or unrepresentable samples are dropped.
fn report_coordinate(position: f32) -> Option<u32> {
    if !position.is_finite() {
        return None;
    }
    let coordinate = f64::from(position).max(0.0).floor() + 1.0;
    (coordinate <= f64::from(u32::MAX)).then_some(coordinate as u32)
}

fn append_mouse_report(
    bytes: &mut Vec<u8>,
    encoding: MouseEncoding,
    button: u8,
    col: u32,
    row: u32,
    release: bool,
) {
    match encoding {
        MouseEncoding::Legacy => {
            bytes.extend_from_slice(&[
                0x1b,
                b'[',
                b'M',
                button + 32,
                (col + 32) as u8,
                (row + 32) as u8,
            ]);
        }
        MouseEncoding::Utf8 => {
            bytes.extend_from_slice(b"\x1b[M");
            for value in [u32::from(button) + 32, col + 32, row + 32] {
                let mut utf8 = [0; 4];
                // Range checks above guarantee scalar values <= 2047.
                bytes.extend_from_slice(
                    char::from_u32(value)
                        .expect("mouse scalar")
                        .encode_utf8(&mut utf8)
                        .as_bytes(),
                );
            }
        }
        MouseEncoding::Urxvt => {
            use std::io::Write as _;
            let _ = write!(bytes, "\x1b[{};{};{}M", button + 32, col, row);
        }
        MouseEncoding::Sgr | MouseEncoding::SgrPixel => {
            use std::io::Write as _;
            let suffix = if release { 'm' } else { 'M' };
            let _ = write!(bytes, "\x1b[<{};{};{}{}", button, col, row, suffix);
        }
    }
}

fn mouse_modifier_code(modifiers: TerminalModifiers) -> u8 {
    (if modifiers.shift { 4 } else { 0 })
        | (if modifiers.alt || modifiers.meta {
            8
        } else {
            0
        })
        | (if modifiers.ctrl { 16 } else { 0 })
}
