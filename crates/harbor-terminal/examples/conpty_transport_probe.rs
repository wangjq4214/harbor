//! GPU-free live Windows ConPTY transport probe host for Issue #171 (N03/N10/N12).
//!
//! Captures bounded raw ConPTY RX/TX wire bytes and parses ConPTY output through
//! `harbor_parser::Parser`. Any Kitty keyboard or graphics replies emitted under
//! `--diagnostic-responder` are strictly probe-only, not product support.

use anyhow::{Context, bail};
use harbor_parser::{Params, Parser, VtHandler};
use harbor_pty::{PtyEndpoints, ShellCommand, TerminalSize};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_CAPTURED_WIRE_BYTES: usize = 65_536;
const BUNDLED_CONPTY_VERSION: &str =
    include_str!("../../../third_party/conpty/VERSION").trim_ascii();

#[derive(Default)]
struct ProbeOptions {
    output: Option<PathBuf>,
    diagnostic_responder: bool,
    inject_kitty_keys: bool,
    inject_cp_input: bool,
    timeout_secs: u64,
    rows: usize,
    cols: usize,
    program: String,
    program_args: Vec<String>,
}

enum ReaderMsg {
    Data(Vec<u8>),
    Eof,
    Err(String),
}

struct WireChunk {
    direction: &'static str,
    note: String,
    bytes: Vec<u8>,
}

struct KittyKeyEvent {
    kind: &'static str,
    private_marker: Option<char>,
    params: Vec<Option<usize>>,
    intermediates: String,
    action: char,
}

struct ApcEvent {
    len: usize,
    terminated: bool,
    hit_parser_cap: bool,
    head_preview: String,
    head_hex: String,
    diagnostic_reply_hex: Option<String>,
}

/// Probe-only `VtHandler`. Never drives production `Screen` state.
struct DiagnosticVtHandler {
    diagnostic_responder: bool,
    printable_text: String,
    kitty_key_events: Vec<KittyKeyEvent>,
    apc_events: Vec<ApcEvent>,
    pending_replies: Vec<(&'static str, Vec<u8>)>,
    in_apc: bool,
    apc_buf: Vec<u8>,
}

impl DiagnosticVtHandler {
    fn new(diagnostic_responder: bool) -> Self {
        Self {
            diagnostic_responder,
            printable_text: String::new(),
            kitty_key_events: Vec::new(),
            apc_events: Vec::new(),
            pending_replies: Vec::new(),
            in_apc: false,
            apc_buf: Vec::new(),
        }
    }
}

fn parse_kitty_gfx_id(payload: &[u8]) -> Option<u64> {
    let body = payload.strip_prefix(b"G").unwrap_or(payload);
    let header_end = body.iter().position(|&b| b == b';').unwrap_or(body.len());
    let header = std::str::from_utf8(&body[..header_end]).ok()?;
    for part in header.split(',') {
        if let Some(id_str) = part.strip_prefix("i=")
            && let Ok(id) = id_str.parse::<u64>()
        {
            return Some(id);
        }
    }
    None
}

impl VtHandler for DiagnosticVtHandler {
    fn print(&mut self, ch: char) {
        if self.printable_text.len() < MAX_CAPTURED_WIRE_BYTES {
            self.printable_text.push(ch);
        }
    }

    fn execute(&mut self, byte: u8) {
        if (byte == b'\n' || byte == b'\r') && self.printable_text.len() < MAX_CAPTURED_WIRE_BYTES {
            self.printable_text.push('\n');
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        intermediates: &[u8],
        action: u8,
        private_marker: Option<u8>,
    ) {
        if matches!(action, b'H' | b'f' | b'd' | b'J')
            && self.printable_text.len() < MAX_CAPTURED_WIRE_BYTES
        {
            self.printable_text.push('\n');
        }
        if action == b'u' && matches!(private_marker, Some(b'?' | b'>' | b'<' | b'=')) {
            let marker_ch = private_marker.map(char::from);
            let kind = match private_marker {
                Some(b'?') => "query",
                Some(b'>') => "push",
                Some(b'<') => "pop",
                Some(b'=') => "set",
                _ => "other",
            };
            self.kitty_key_events.push(KittyKeyEvent {
                kind,
                private_marker: marker_ch,
                params: params.iter_flat().collect(),
                intermediates: String::from_utf8_lossy(intermediates).into_owned(),
                action: char::from(action),
            });
            if self.diagnostic_responder && private_marker == Some(b'?') {
                // Probe-only diagnostic reply for Kitty keyboard capability query.
                self.pending_replies
                    .push(("diagnostic_kitty_kbd_reply", b"\x1b[?1u".to_vec()));
            }
        }
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _byte: u8) {}

    fn osc_dispatch(&mut self, _command: &[u8], _payload: &[u8], _bell_terminated: bool) {}

    fn dcs_hook(&mut self, _params: &Params, _intermediates: &[u8], _action: u8) {}

    fn start_string(&mut self, kind: u8) {
        if kind == b'_' {
            self.in_apc = true;
            self.apc_buf.clear();
        }
    }

    fn dcs_put(&mut self, byte: u8) {
        if self.in_apc {
            self.apc_buf.push(byte);
        }
    }

    fn dcs_unhook(&mut self, terminated: bool) {
        if !self.in_apc {
            return;
        }
        self.in_apc = false;
        let len = self.apc_buf.len();
        let hit_parser_cap = len >= 4096;
        let head_len = len.min(96);
        let head_preview = String::from_utf8_lossy(&self.apc_buf[..head_len]).into_owned();
        let head_hex = bytes_to_hex(&self.apc_buf[..len.min(64)]);
        let mut diagnostic_reply_hex = None;

        if self.diagnostic_responder && terminated && self.apc_buf.starts_with(b"G") {
            let id = parse_kitty_gfx_id(&self.apc_buf).unwrap_or(1);
            let reply = if hit_parser_cap {
                format!("\x1b_Gi={id};EINVAL:parser_cap_4096\x1b\\")
            } else {
                format!("\x1b_Gi={id};OK\x1b\\")
            };
            let bytes = reply.into_bytes();
            diagnostic_reply_hex = Some(bytes_to_hex(&bytes));
            self.pending_replies
                .push(("diagnostic_kitty_gfx_reply", bytes));
        }

        self.apc_events.push(ApcEvent {
            len,
            terminated,
            hit_parser_cap,
            head_preview,
            head_hex,
            diagnostic_reply_hex,
        });
        self.apc_buf.clear();
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn parse_args() -> anyhow::Result<ProbeOptions> {
    let mut opts = ProbeOptions {
        timeout_secs: 60,
        rows: 40,
        cols: 160,
        ..ProbeOptions::default()
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--output" => {
                opts.output = Some(PathBuf::from(args.next().context("--output needs path")?));
            }
            "--diagnostic-responder" => opts.diagnostic_responder = true,
            "--inject-kitty-keys" => opts.inject_kitty_keys = true,
            "--inject-cp-input" => opts.inject_cp_input = true,
            "--timeout-secs" => {
                opts.timeout_secs = args
                    .next()
                    .context("--timeout-secs needs integer")?
                    .parse()?;
            }
            "--rows" => {
                opts.rows = args.next().context("--rows needs integer")?.parse()?;
            }
            "--cols" => {
                opts.cols = args.next().context("--cols needs integer")?.parse()?;
            }
            "--" => {
                opts.program = args
                    .next()
                    .context("missing program after -- in conpty_transport_probe")?;
                opts.program_args = args.collect();
                break;
            }
            other if !other.starts_with('-') => {
                opts.program = other.to_string();
                opts.program_args = args.collect();
                break;
            }
            other => bail!(
                "unknown flag {other}; usage: conpty_transport_probe [--output PATH] [--diagnostic-responder] [--inject-kitty-keys] [--inject-cp-input] [--timeout-secs N] -- PROGRAM [ARGS...]"
            ),
        }
    }
    if opts.program.is_empty() {
        bail!("missing PROGRAM; pass -- PROGRAM [ARGS...]");
    }
    Ok(opts)
}

fn main() -> anyhow::Result<()> {
    let opts = parse_args()?;
    let command = ShellCommand::new(Some(opts.program.clone()), opts.program_args.clone());
    let endpoints = PtyEndpoints::spawn_shell(
        TerminalSize {
            rows: opts.rows,
            cols: opts.cols,
        },
        &command,
    )?;

    let (mut reader, mut writer, control) = endpoints.into_parts();
    let (tx, rx) = mpsc::channel();
    let reader_handle = std::thread::Builder::new()
        .name("conpty-probe-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(ReaderMsg::Eof);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(ReaderMsg::Data(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(ReaderMsg::Err(err.to_string()));
                        break;
                    }
                }
            }
        })
        .context("spawn conpty probe reader thread")?;

    let mut parser = Parser::default();
    let mut handler = DiagnosticVtHandler::new(opts.diagnostic_responder);
    let mut wire_log: Vec<WireChunk> = Vec::new();
    let mut captured_wire_bytes = 0usize;
    let mut wire_truncated = false;
    let mut injected_markers: HashSet<String> = HashSet::new();
    let mut eof_seen = false;
    let mut reader_error: Option<String> = None;
    let mut timed_out = false;
    let mut exit_observed_at: Option<Instant> = None;
    let deadline = Instant::now() + Duration::from_secs(opts.timeout_secs);

    let mut record_wire = |direction: &'static str, note: &str, bytes: &[u8]| {
        if captured_wire_bytes + bytes.len() <= MAX_CAPTURED_WIRE_BYTES {
            captured_wire_bytes += bytes.len();
            wire_log.push(WireChunk {
                direction,
                note: note.to_string(),
                bytes: bytes.to_vec(),
            });
        } else {
            wire_truncated = true;
        }
    };

    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ReaderMsg::Data(chunk) => {
                    record_wire("rx", "conpty_output", &chunk);
                    for &byte in &chunk {
                        parser.advance(&mut handler, byte);
                    }
                }
                ReaderMsg::Eof => eof_seen = true,
                ReaderMsg::Err(err) => {
                    reader_error = Some(err);
                    eof_seen = true;
                }
            }
        }

        // Flush any probe-only diagnostic replies queued by the parser handler.
        for (note, reply_bytes) in handler.pending_replies.drain(..) {
            writer.write_all(&reply_bytes)?;
            writer.flush()?;
            record_wire("tx", note, &reply_bytes);
        }

        // Scan accumulated printable lines for readiness markers.
        if opts.inject_cp_input || opts.inject_kitty_keys {
            let lines: Vec<String> = handler
                .printable_text
                .lines()
                .map(|l| l.trim().to_string())
                .collect();
            for line in &lines {
                if opts.inject_cp_input
                    && line.starts_with("HARBOR_CP_READY:")
                    && injected_markers.insert(line.clone())
                {
                    let payload = "中文ABC\r\n".as_bytes();
                    writer.write_all(payload)?;
                    writer.flush()?;
                    record_wire("tx", &format!("inject_cp_input:{line}"), payload);
                }
                if opts.inject_kitty_keys
                    && line == "HARBOR_KITTY_KEY_READY"
                    && injected_markers.insert(line.clone())
                {
                    let payload = b"\x1b[97;5u\x1b[13;2u";
                    writer.write_all(payload)?;
                    writer.flush()?;
                    record_wire("tx", "inject_kitty_keys", payload);
                }
            }
        }

        if control.process_exited() {
            if exit_observed_at.is_none() {
                exit_observed_at = Some(Instant::now());
            }
            if eof_seen
                || exit_observed_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(300))
            {
                break;
            }
        }

        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }

        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(ReaderMsg::Data(chunk)) => {
                record_wire("rx", "conpty_output", &chunk);
                for &byte in &chunk {
                    parser.advance(&mut handler, byte);
                }
            }
            Ok(ReaderMsg::Eof) => eof_seen = true,
            Ok(ReaderMsg::Err(err)) => {
                reader_error = Some(err);
                eof_seen = true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => eof_seen = true,
        }
    }

    let exit_code = control.process_exit_code();
    drop(writer);
    control.shutdown(reader_handle, None);

    let wire_json: Vec<String> = wire_log
        .iter()
        .map(|w| {
            format!(
                "{{\"dir\":{},\"note\":{},\"len\":{},\"hex\":{},\"utf8_lossy\":{}}}",
                json_escape(w.direction),
                json_escape(&w.note),
                w.bytes.len(),
                json_escape(&bytes_to_hex(&w.bytes)),
                json_escape(&String::from_utf8_lossy(&w.bytes))
            )
        })
        .collect();

    let kitty_key_json: Vec<String> = handler
        .kitty_key_events
        .iter()
        .map(|k| {
            let params_str: Vec<String> = k
                .params
                .iter()
                .map(|p| p.map_or_else(|| "null".to_string(), |v| v.to_string()))
                .collect();
            format!(
                "{{\"kind\":{},\"private_marker\":{},\"params\":[{}],\"intermediates\":{},\"action\":{}}}",
                json_escape(k.kind),
                k.private_marker
                    .map_or_else(|| "null".to_string(), |c| json_escape(&c.to_string())),
                params_str.join(","),
                json_escape(&k.intermediates),
                json_escape(&k.action.to_string())
            )
        })
        .collect();

    let apc_json: Vec<String> = handler
        .apc_events
        .iter()
        .map(|a| {
            format!(
                "{{\"len\":{},\"terminated\":{},\"hit_parser_cap\":{},\"head_preview\":{},\"head_hex\":{},\"diagnostic_reply_hex\":{}}}",
                a.len,
                a.terminated,
                a.hit_parser_cap,
                json_escape(&a.head_preview),
                json_escape(&a.head_hex),
                a.diagnostic_reply_hex
                    .as_deref()
                    .map_or_else(|| "null".to_string(), json_escape)
            )
        })
        .collect();

    let args_json: Vec<String> = opts.program_args.iter().map(|a| json_escape(a)).collect();
    let json = format!(
        concat!(
            "{{\"probe\":\"conpty_transport_probe\",",
            "\"probe_disclaimer\":\"probe-only diagnostic capture, not product support\",",
            "\"bundled_conpty_version\":{},",
            "\"rows\":{},\"cols\":{},",
            "\"program\":{},\"args\":[{}],",
            "\"diagnostic_responder\":{},\"inject_kitty_keys\":{},\"inject_cp_input\":{},",
            "\"timed_out\":{},\"eof_seen\":{},\"exit_code\":{},\"reader_error\":{},",
            "\"wire_truncated\":{},",
            "\"kitty_key_events\":[{}],",
            "\"apc_events\":[{}],",
            "\"printable_text\":{},",
            "\"wire_log\":[{}]}}\n"
        ),
        json_escape(BUNDLED_CONPTY_VERSION),
        opts.rows,
        opts.cols,
        json_escape(&opts.program),
        args_json.join(","),
        opts.diagnostic_responder,
        opts.inject_kitty_keys,
        opts.inject_cp_input,
        timed_out,
        eof_seen,
        exit_code.map_or_else(|| "null".to_string(), |c| c.to_string()),
        reader_error
            .as_deref()
            .map_or_else(|| "null".to_string(), json_escape),
        wire_truncated,
        kitty_key_json.join(","),
        apc_json.join(","),
        json_escape(&handler.printable_text),
        wire_json.join(","),
    );

    if let Some(output_path) = opts.output {
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&output_path, json.as_bytes())?;
    } else {
        println!("{json}");
    }

    if timed_out {
        bail!(
            "conpty_transport_probe timed out after {}s",
            opts.timeout_secs
        );
    }
    Ok(())
}
