//! GPU-free production-backed live Windows ConPTY trace host for Issue #161 (N10 Kitty keyboard).
//!
//! Spawns a real child process over Windows ConPTY attached to `harbor_terminal::Terminal`
//! (the production parser, `Screen` Kitty stack, reply draining, and keyboard encoder) and
//! injects deterministic `TerminalEvent::Keyboard` events when the child prints readiness
//! markers.

use anyhow::{Context, bail};
use harbor_pty::{PtyEndpoints, ShellCommand};
use harbor_terminal::Terminal;
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyLocation, TerminalKeyMetadata, TerminalKeyboardEvent,
    TerminalModifiers,
};
use std::collections::HashSet;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn scripted_key_event(marker: &str) -> Option<TerminalEvent> {
    let ev = match marker {
        "HARBOR_KITTY_KEY:ctrl_a" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('a'),
            modifiers: TerminalModifiers {
                ctrl: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                base_layout_key: Some('a'),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:shift_enter" => TerminalKeyboardEvent::key_down(
            TerminalKey::Enter,
            TerminalModifiers {
                shift: true,
                ..TerminalModifiers::default()
            },
        ),
        "HARBOR_KITTY_KEY:a_repeat" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('a'),
            modifiers: TerminalModifiers::default(),
            metadata: TerminalKeyMetadata {
                repeat: true,
                base_layout_key: Some('a'),
                text: Some("a".into()),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:a_release" => TerminalKeyboardEvent::KeyUp {
            key: TerminalKey::Character('a'),
            modifiers: TerminalModifiers::default(),
            metadata: TerminalKeyMetadata {
                base_layout_key: Some('a'),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:shift_1" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('!'),
            modifiers: TerminalModifiers {
                shift: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                unshifted_key: Some('1'),
                shifted_key: Some('!'),
                base_layout_key: Some('1'),
                text: Some("!".into()),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:non_us_ctrl_c" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('с'),
            modifiers: TerminalModifiers {
                ctrl: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                base_layout_key: Some('c'),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:shift_left" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::ShiftLeft,
            modifiers: TerminalModifiers::default(),
            metadata: TerminalKeyMetadata {
                location: TerminalKeyLocation::Left,
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:plain_x" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('x'),
            modifiers: TerminalModifiers::default(),
            metadata: TerminalKeyMetadata {
                base_layout_key: Some('x'),
                text: Some("x".into()),
                ..TerminalKeyMetadata::default()
            },
        },
        "HARBOR_KITTY_KEY:legacy_ctrl_a" => TerminalKeyboardEvent::KeyDown {
            key: TerminalKey::Character('a'),
            modifiers: TerminalModifiers {
                ctrl: true,
                ..TerminalModifiers::default()
            },
            metadata: TerminalKeyMetadata {
                base_layout_key: Some('a'),
                ..TerminalKeyMetadata::default()
            },
        },
        _ => return None,
    };
    Some(TerminalEvent::Keyboard(ev))
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut timeout_secs = 60u64;
    let mut program = String::new();
    let mut program_args = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--timeout-secs" => {
                timeout_secs = args
                    .next()
                    .context("--timeout-secs needs integer")?
                    .parse()?;
            }
            "--" => {
                program = args.next().context("missing PROGRAM after --")?;
                program_args = args.collect();
                break;
            }
            other if !other.starts_with('-') => {
                program = other.to_string();
                program_args = args.collect();
                break;
            }
            other => bail!(
                "unknown flag {other}; usage: kitty_keyboard_trace [--timeout-secs N] -- PROGRAM [ARGS...]"
            ),
        }
    }
    if program.is_empty() {
        bail!(
            "missing PROGRAM; usage: kitty_keyboard_trace [--timeout-secs N] -- PROGRAM [ARGS...]"
        );
    }

    let command = ShellCommand::new(Some(program), program_args);
    let endpoints = PtyEndpoints::spawn_shell(
        harbor_pty::TerminalSize {
            rows: 40,
            cols: 160,
        },
        &command,
    )?;
    let (tx, wake) = mpsc::channel();
    let mut terminal = Terminal::new_headless(40, 160)
        .start_session_from_endpoints(endpoints, move || tx.send(()).is_ok())?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut sent = HashSet::new();

    const MARKERS: [&str; 9] = [
        "HARBOR_KITTY_KEY:ctrl_a",
        "HARBOR_KITTY_KEY:shift_enter",
        "HARBOR_KITTY_KEY:a_repeat",
        "HARBOR_KITTY_KEY:a_release",
        "HARBOR_KITTY_KEY:shift_1",
        "HARBOR_KITTY_KEY:non_us_ctrl_c",
        "HARBOR_KITTY_KEY:shift_left",
        "HARBOR_KITTY_KEY:plain_x",
        "HARBOR_KITTY_KEY:legacy_ctrl_a",
    ];

    loop {
        terminal.drain_pty();
        let lines: Vec<String> = (0..terminal.screen().rows())
            .map(|row| terminal.row_text(row))
            .collect();

        if lines
            .iter()
            .any(|line| line.trim() == "HARBOR_KITTY_TRACE_DONE:PASS")
        {
            println!(
                "PASS: production Terminal/Screen Kitty keyboard trace completed over live ConPTY."
            );
            return Ok(());
        }
        if lines
            .iter()
            .any(|line| line.trim() == "HARBOR_KITTY_TRACE_DONE:FAIL")
        {
            bail!("child reported HARBOR_KITTY_TRACE_DONE:FAIL; inspect the JSON report");
        }

        for marker in MARKERS {
            if !sent.contains(marker) && lines.iter().any(|line| line.trim() == marker) {
                if let Some(event) = scripted_key_event(marker) {
                    terminal.handle_event(event)?;
                }
                sent.insert(marker);
            }
        }

        if terminal.is_session_closed() || Instant::now() >= deadline {
            bail!(
                "trace closed or timed out before completion marker; sent={}; screen={lines:?}",
                sent.len()
            );
        }
        let _ = wake.recv_timeout(Duration::from_millis(10));
    }
}
