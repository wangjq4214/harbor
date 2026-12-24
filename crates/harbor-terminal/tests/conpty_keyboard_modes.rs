//! Live Windows ConPTY verification for `?9001` (`win32-input-mode`),
//! `modifyOtherKeys`, and Kitty keyboard precedence (Issue #288).
#![cfg(windows)]

use harbor_pty::{PtyEndpoints, ShellCommand};
use harbor_terminal::Terminal;
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

struct LiveSession {
    terminal: Terminal,
    wake: Receiver<()>,
}

impl LiveSession {
    fn spawn(program: &str, args: &[&str]) -> Self {
        let command = ShellCommand::new(
            Some(program.to_owned()),
            args.iter().map(|s| (*s).to_owned()).collect(),
        );
        let endpoints = PtyEndpoints::spawn_shell(
            harbor_pty::TerminalSize {
                rows: 40,
                cols: 160,
            },
            &command,
        )
        .expect("bundled ConPTY must start");
        let (tx, wake) = mpsc::channel();
        let terminal = Terminal::new_headless(40, 160)
            .start_session_from_endpoints(endpoints, move || tx.send(()).is_ok())
            .expect("attach PTY endpoints");
        Self { terminal, wake }
    }

    fn screen_text(&self) -> String {
        (0..self.terminal.screen().rows())
            .map(|row| self.terminal.row_text(row))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_for(
        &mut self,
        label: &str,
        timeout: Duration,
        predicate: impl Fn(&Terminal, &str) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            self.terminal.drain_pty();
            let text = self.screen_text();
            if predicate(&self.terminal, &text) {
                return;
            }
            if self.terminal.is_session_closed() || Instant::now() >= deadline {
                panic!("timed out or closed waiting for {label}; screen:\n{text}");
            }
            let _ = self.wake.recv_timeout(Duration::from_millis(10));
        }
    }

    fn send_key(&mut self, key: TerminalKey, modifiers: TerminalModifiers) {
        self.terminal
            .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                key, modifiers,
            )))
            .expect("send key down");
    }

    fn send_key_up(&mut self, key: TerminalKey, modifiers: TerminalModifiers) {
        self.terminal
            .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::key_up(
                key, modifiers,
            )))
            .expect("send key up");
    }

    fn send_ime(&mut self, text: &str) {
        self.terminal
            .handle_event(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(
                text.to_owned(),
            )))
            .expect("send IME commit");
    }
}

fn ctrl() -> TerminalModifiers {
    TerminalModifiers {
        ctrl: true,
        ..TerminalModifiers::default()
    }
}

fn shift() -> TerminalModifiers {
    TerminalModifiers {
        shift: true,
        ..TerminalModifiers::default()
    }
}

fn ctrl_shift() -> TerminalModifiers {
    TerminalModifiers {
        ctrl: true,
        shift: true,
        ..TerminalModifiers::default()
    }
}

fn pwsh_exe() -> &'static str {
    "pwsh"
}

mod pty {
    use super::*;

    #[test]
    #[ignore = "pty: run the matching explicit test recipe"]
    fn pwsh_enables_win32_input_mode_and_delivers_modified_enter_to_classic_console() {
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class ConIn {
    [StructLayout(LayoutKind.Explicit, CharSet = CharSet.Unicode)]
    public struct KEY_EVENT_RECORD {
        [FieldOffset(0)] public int bKeyDown;
        [FieldOffset(4)] public ushort wRepeatCount;
        [FieldOffset(6)] public ushort wVirtualKeyCode;
        [FieldOffset(8)] public ushort wVirtualScanCode;
        [FieldOffset(10)] public ushort UnicodeChar;
        [FieldOffset(12)] public uint dwControlKeyState;
    }
    [StructLayout(LayoutKind.Explicit)]
    public struct INPUT_RECORD {
        [FieldOffset(0)] public ushort EventType;
        [FieldOffset(4)] public KEY_EVENT_RECORD KeyEvent;
    }
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr GetStdHandle(int nStdHandle);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetConsoleMode(IntPtr h, out uint mode);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool SetConsoleMode(IntPtr h, uint mode);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool ReadConsoleInputW(IntPtr h, [Out] INPUT_RECORD[] buf, uint len, out uint read);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool FlushConsoleInputBuffer(IntPtr h);
}
"@
$h = [ConIn]::GetStdHandle(-10)
$mode = 0
[void][ConIn]::GetConsoleMode($h, [ref]$mode)
# Classic console input: disable line/echo/processed/VT input.
[void][ConIn]::SetConsoleMode($h, ($mode -band (-bnot (0x0001 -bor 0x0002 -bor 0x0004 -bor 0x0200))))
[void][ConIn]::FlushConsoleInputBuffer($h)
function Read-NextKeyDown($tag) {
    [Console]::Out.WriteLine("READY:$tag")
    [Console]::Out.Flush()
    $buf = New-Object 'ConIn+INPUT_RECORD[]' 1
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while ([DateTime]::UtcNow -lt $deadline) {
        $n = 0
        if ([ConIn]::ReadConsoleInputW($h, $buf, 1, [ref]$n) -and $n -eq 1) {
            if ($buf[0].EventType -eq 1 -and $buf[0].KeyEvent.bKeyDown -ne 0) {
                $k = $buf[0].KeyEvent
                [Console]::Out.WriteLine("GOT:${tag}:$($k.wVirtualKeyCode):$($k.UnicodeChar):$($k.dwControlKeyState)")
                [Console]::Out.Flush()
                return
            }
        }
    }
    [Console]::Out.WriteLine("TIMEOUT:$tag")
    [Console]::Out.Flush()
}
Read-NextKeyDown 'enter'
Read-NextKeyDown 'ctrl_enter'
Read-NextKeyDown 'shift_enter'
Read-NextKeyDown 'ctrl_shift_enter'
Read-NextKeyDown 'char_a'
Read-NextKeyDown 'ctrl_c'
[Console]::Out.WriteLine('DONE_CLASSIC')
[Console]::Out.Flush()
"#;
        let mut live =
            LiveSession::spawn(pwsh_exe(), &["-NoLogo", "-NoProfile", "-Command", script]);
        live.wait_for(
            "win32_input_mode and READY:enter",
            Duration::from_secs(45),
            |t, text| t.screen().input_modes().win32_input_mode && text.contains("READY:enter"),
        );

        let steps = [
            (
                "ctrl_enter",
                TerminalKey::Enter,
                TerminalModifiers::default(),
            ),
            ("shift_enter", TerminalKey::Enter, ctrl()),
            ("ctrl_shift_enter", TerminalKey::Enter, shift()),
            ("char_a", TerminalKey::Enter, ctrl_shift()),
            (
                "ctrl_c",
                TerminalKey::Character('a'),
                TerminalModifiers::default(),
            ),
        ];
        for (next_ready, key, mods) in steps {
            live.send_key(key, mods);
            live.send_key_up(key, mods);
            live.wait_for(next_ready, Duration::from_secs(10), |_, text| {
                text.contains(&format!("READY:{next_ready}"))
            });
        }
        live.send_key(TerminalKey::Character('c'), ctrl());
        live.send_key_up(TerminalKey::Character('c'), ctrl());
        live.wait_for("DONE_CLASSIC", Duration::from_secs(10), |_, text| {
            text.contains("DONE_CLASSIC")
        });

        let text = live.screen_text();
        assert!(
            text.contains("GOT:enter:13:13:0"),
            "plain Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("GOT:ctrl_enter:13:10:8"),
            "Ctrl+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("GOT:shift_enter:13:13:16"),
            "Shift+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("GOT:ctrl_shift_enter:13:10:24"),
            "Ctrl+Shift+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("GOT:char_a:65:97:0"),
            "ASCII 'a' mismatch:\n{text}"
        );
        assert!(
            text.contains("GOT:ctrl_c:67:3:8"),
            "Ctrl+C mismatch:\n{text}"
        );
    }

    #[test]
    #[ignore = "pty: run the matching explicit test recipe"]
    fn vt_input_modify_other_keys_and_kitty_precedence_and_win32_fallback() {
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class VtIn {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr GetStdHandle(int nStdHandle);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetConsoleMode(IntPtr h, out uint mode);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool SetConsoleMode(IntPtr h, uint mode);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool ReadFile(IntPtr h, byte[] buf, uint len, out uint read, IntPtr ov);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool FlushConsoleInputBuffer(IntPtr h);
}
"@
$h = [VtIn]::GetStdHandle(-10)
$mode = 0
[void][VtIn]::GetConsoleMode($h, [ref]$mode)
# Enable ENABLE_VIRTUAL_TERMINAL_INPUT, disable line/echo/processed input.
[void][VtIn]::SetConsoleMode($h, (($mode -band (-bnot (0x0001 -bor 0x0002 -bor 0x0004))) -bor 0x0200))
[void][VtIn]::FlushConsoleInputBuffer($h)
function Read-Hex($tag) {
    [Console]::Out.WriteLine("READY:$tag")
    [Console]::Out.Flush()
    $buf = New-Object byte[] 64
    $read = 0
    [void][VtIn]::ReadFile($h, $buf, 64, [ref]$read, [IntPtr]::Zero)
    $hex = ($buf[0..($read-1)] | ForEach-Object { $_.ToString('x2') }) -join ''
    [Console]::Out.WriteLine("HEX:${tag}:$hex")
    [Console]::Out.Flush()
}
# 1. win32-input-mode fallback under VT input (no Kitty, no modifyOtherKeys)
Read-Hex 'w32_a'
Read-Hex 'w32_cjk'
Read-Hex 'w32_ime'
Read-Hex 'w32_enter'
Read-Hex 'w32_ctrl_enter'
Read-Hex 'w32_ctrl_c'
# 2. modifyOtherKeys level 2 (Kitty still 0)
[Console]::Out.Write("`e[>4;2m")
[Console]::Out.Flush()
Read-Hex 'mok_ctrl_enter'
Read-Hex 'mok_shift_enter'
Read-Hex 'mok_ctrl_c'
# 3. Kitty keyboard flags 7 (takes precedence over both modifyOtherKeys and win32-input-mode)
[Console]::Out.Write("`e[>7u")
[Console]::Out.Flush()
Read-Hex 'kitty_ctrl_enter'
Read-Hex 'kitty_shift_enter'
[Console]::Out.WriteLine('DONE_VT')
[Console]::Out.Flush()
"#;
        let mut live =
            LiveSession::spawn(pwsh_exe(), &["-NoLogo", "-NoProfile", "-Command", script]);
        live.wait_for(
            "win32_input_mode and READY:w32_a",
            Duration::from_secs(45),
            |t, text| t.screen().input_modes().win32_input_mode && text.contains("READY:w32_a"),
        );

        live.send_key(TerminalKey::Character('a'), TerminalModifiers::default());
        live.wait_for("READY:w32_cjk", Duration::from_secs(10), |_, text| {
            text.contains("READY:w32_cjk")
        });

        live.send_key(TerminalKey::Character('中'), TerminalModifiers::default());
        live.wait_for("READY:w32_ime", Duration::from_secs(10), |_, text| {
            text.contains("READY:w32_ime")
        });

        live.send_ime("你");
        live.wait_for("READY:w32_enter", Duration::from_secs(10), |_, text| {
            text.contains("READY:w32_enter")
        });

        live.send_key(TerminalKey::Enter, TerminalModifiers::default());
        live.wait_for(
            "READY:w32_ctrl_enter",
            Duration::from_secs(10),
            |_, text| text.contains("READY:w32_ctrl_enter"),
        );

        live.send_key(TerminalKey::Enter, ctrl());
        live.wait_for("READY:w32_ctrl_c", Duration::from_secs(10), |_, text| {
            text.contains("READY:w32_ctrl_c")
        });

        live.send_key(TerminalKey::Character('c'), ctrl());
        live.wait_for(
            "READY:mok_ctrl_enter",
            Duration::from_secs(10),
            |t, text| {
                t.screen().input_modes().modify_other_keys == 2
                    && text.contains("READY:mok_ctrl_enter")
            },
        );

        live.send_key(TerminalKey::Enter, ctrl());
        live.wait_for(
            "READY:mok_shift_enter",
            Duration::from_secs(10),
            |_, text| text.contains("READY:mok_shift_enter"),
        );

        live.send_key(TerminalKey::Enter, shift());
        live.wait_for("READY:mok_ctrl_c", Duration::from_secs(10), |_, text| {
            text.contains("READY:mok_ctrl_c")
        });

        live.send_key(TerminalKey::Character('c'), ctrl());
        live.wait_for(
            "READY:kitty_ctrl_enter",
            Duration::from_secs(10),
            |t, text| {
                t.screen().input_modes().kitty_keyboard_flags == 7
                    && text.contains("READY:kitty_ctrl_enter")
            },
        );

        live.send_key(TerminalKey::Enter, ctrl());
        live.wait_for(
            "READY:kitty_shift_enter",
            Duration::from_secs(10),
            |_, text| text.contains("READY:kitty_shift_enter"),
        );

        live.send_key(TerminalKey::Enter, shift());
        live.wait_for("DONE_VT", Duration::from_secs(10), |_, text| {
            text.contains("DONE_VT")
        });

        let text = live.screen_text();
        assert!(
            text.contains("HEX:w32_a:61"),
            "win32-input-mode VT ASCII 'a' mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:w32_enter:0d"),
            "win32-input-mode VT Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:w32_ctrl_enter:0a"),
            "win32-input-mode VT Ctrl+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:w32_ctrl_c:03"),
            "win32-input-mode VT Ctrl+C mismatch:\n{text}"
        );
        assert!(
            text.lines()
                .any(|l| l.trim_start().starts_with("HEX:w32_cjk:")
                    && l.trim().len() > "HEX:w32_cjk:".len()),
            "win32-input-mode VT CJK mismatch:\n{text}"
        );
        assert!(
            text.lines()
                .any(|l| l.trim_start().starts_with("HEX:w32_ime:")
                    && l.trim().len() > "HEX:w32_ime:".len()),
            "win32-input-mode VT IME mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:mok_ctrl_enter:1b5b32373b353b31337e"),
            "modifyOtherKeys Ctrl+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:mok_shift_enter:1b5b32373b323b31337e"),
            "modifyOtherKeys Shift+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:mok_ctrl_c:1b5b32373b353b39397e"),
            "modifyOtherKeys Ctrl+C mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:kitty_ctrl_enter:1b5b31333b3575"),
            "Kitty Ctrl+Enter mismatch:\n{text}"
        );
        assert!(
            text.contains("HEX:kitty_shift_enter:1b5b31333b3275"),
            "Kitty Shift+Enter mismatch:\n{text}"
        );
    }
}
