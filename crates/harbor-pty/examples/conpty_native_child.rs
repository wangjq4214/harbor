//! Diagnostic Windows child fixture for Issue #171 (N03/N10/N12).
//!
//! Probe-only fixture, not product support. Exercises Win32 console and file
//! I/O APIs directly to observe ConPTY code-page conversions and extension
//! transport behavior at the application boundary.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("conpty_native_child requires Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    imp::main()
}

#[cfg(windows)]
mod imp {
    use anyhow::{Context, bail};
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::fs;
    use std::io::Write as _;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{GetLastError, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Globalization::WideCharToMultiByte;
    use windows::Win32::Storage::FileSystem::{
        FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, ReadFile, WriteFile,
    };
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        GetConsoleCP, GetConsoleMode, GetConsoleOutputCP, GetNumberOfConsoleInputEvents,
        GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleA, ReadConsoleInputW, ReadConsoleW,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
        WriteConsoleA, WriteConsoleW,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::PCSTR;

    const TEST_TEXT: &str = "中文ABC";
    const TEST_FILENAME: &str = "测试_αβ.txt";

    pub fn main() -> anyhow::Result<()> {
        let mut args = std::env::args().skip(1);
        let subcommand = args.next().context(
            "usage: conpty_native_child <codepage-probe|extension-probe|kitty-trace|kitty-graphics-trace> [OPTIONS]",
        )?;
        match subcommand.as_str() {
            "codepage-probe" => run_codepage_probe(args.collect()),
            "extension-probe" => run_extension_probe(args.collect()),
            "kitty-trace" => run_kitty_trace(args.collect()),
            "kitty-graphics-trace" => run_kitty_graphics_trace(args.collect()),
            other => bail!("unknown subcommand: {other}"),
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
                c if (c as u32) < 0x20 => {
                    out.push_str(&format!("\\u{:04x}", c as u32));
                }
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

    fn u16s_to_hex(units: &[u16]) -> String {
        let mut out = String::with_capacity(units.len() * 4);
        for u in units {
            out.push_str(&format!("{u:04x}"));
        }
        out
    }

    fn opt_u32_json(val: Option<u32>) -> String {
        match val {
            Some(v) => v.to_string(),
            None => "null".to_string(),
        }
    }

    fn opt_str_json(val: Option<&str>) -> String {
        match val {
            Some(s) => json_escape(s),
            None => "null".to_string(),
        }
    }

    fn file_type_name(handle: HANDLE) -> &'static str {
        if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
            return "invalid";
        }
        match unsafe { GetFileType(handle) } {
            FILE_TYPE_CHAR => "char",
            FILE_TYPE_PIPE => "pipe",
            FILE_TYPE_DISK => "disk",
            _ => "unknown",
        }
    }

    fn console_mode(handle: HANDLE) -> Option<u32> {
        let mut mode = CONSOLE_MODE(0);
        let ok = unsafe { GetConsoleMode(handle, &mut mode) }.is_ok();
        if ok { Some(mode.0) } else { None }
    }

    fn wide_to_cp_bytes(text: &str, cp: u32) -> Result<Vec<u8>, u32> {
        let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
        if wide.is_empty() {
            return Ok(Vec::new());
        }
        let needed = unsafe { WideCharToMultiByte(cp, 0, &wide, None, PCSTR::null(), None) };
        if needed <= 0 {
            return Err(unsafe { GetLastError().0 });
        }
        let mut buf = vec![0u8; needed as usize];
        let written =
            unsafe { WideCharToMultiByte(cp, 0, &wide, Some(&mut buf), PCSTR::null(), None) };
        if written <= 0 {
            return Err(unsafe { GetLastError().0 });
        }
        buf.truncate(written as usize);
        Ok(buf)
    }

    fn write_console_w_checked(handle: HANDLE, text: &str) -> (bool, Option<u32>, usize) {
        let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
        let mut written = 0u32;
        let res = unsafe { WriteConsoleW(handle, &wide, Some(&mut written), None) };
        match res {
            Ok(()) => (true, None, written as usize),
            Err(_) => (false, Some(unsafe { GetLastError().0 }), written as usize),
        }
    }

    fn write_console_a_checked(handle: HANDLE, bytes: &[u8]) -> (bool, Option<u32>, usize) {
        let mut written = 0u32;
        let res = unsafe { WriteConsoleA(handle, bytes, Some(&mut written), None) };
        match res {
            Ok(()) => (true, None, written as usize),
            Err(_) => (false, Some(unsafe { GetLastError().0 }), written as usize),
        }
    }

    fn write_file_checked(handle: HANDLE, bytes: &[u8]) -> (bool, Option<u32>, usize) {
        let mut written = 0u32;
        let res = unsafe { WriteFile(handle, Some(bytes), Some(&mut written), None) };
        match res {
            Ok(()) => (true, None, written as usize),
            Err(_) => (false, Some(unsafe { GetLastError().0 }), written as usize),
        }
    }

    fn wait_input_ready(handle: HANDLE, timeout_ms: u64) -> bool {
        if file_type_name(handle) != "char" {
            return true;
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let mut count = 0u32;
            if unsafe { GetNumberOfConsoleInputEvents(handle, &mut count) }.is_ok() && count > 0 {
                // Only proceed once at least one key event or char-producing event might exist,
                // or return true immediately when WaitForSingleObject signals.
                return true;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            let wait_ms = rem.as_millis().min(50) as u32;
            let _ = unsafe { WaitForSingleObject(handle, wait_ms) };
        }
    }

    fn read_console_w_line(handle: HANDLE, timeout_ms: u64) -> String {
        if file_type_name(handle) == "char" && !wait_input_ready(handle, timeout_ms) {
            return "{\"ok\":false,\"error\":null,\"timed_out\":true}".to_string();
        }
        let mut buf = vec![0u16; 256];
        let mut read = 0u32;
        let res = unsafe {
            ReadConsoleW(
                handle,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                buf.len() as u32,
                &mut read,
                None,
            )
        };
        match res {
            Ok(()) => {
                let slice = &buf[..read as usize];
                let text = String::from_utf16_lossy(slice);
                format!(
                    "{{\"ok\":true,\"error\":null,\"timed_out\":false,\"units\":{},\"utf16_hex\":{},\"text\":{}}}",
                    read,
                    json_escape(&u16s_to_hex(slice)),
                    json_escape(&text)
                )
            }
            Err(_) => {
                let err = unsafe { GetLastError().0 };
                format!("{{\"ok\":false,\"error\":{err},\"timed_out\":false}}")
            }
        }
    }

    fn read_console_a_line(handle: HANDLE, timeout_ms: u64) -> String {
        if file_type_name(handle) == "char" && !wait_input_ready(handle, timeout_ms) {
            return "{\"ok\":false,\"error\":null,\"timed_out\":true}".to_string();
        }
        let mut buf = vec![0u8; 256];
        let mut read = 0u32;
        let res = unsafe {
            ReadConsoleA(
                handle,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                buf.len() as u32,
                &mut read,
                None,
            )
        };
        match res {
            Ok(()) => {
                let slice = &buf[..read as usize];
                let utf8_lossy = String::from_utf8_lossy(slice);
                format!(
                    "{{\"ok\":true,\"error\":null,\"timed_out\":false,\"bytes\":{},\"hex\":{},\"utf8_lossy\":{}}}",
                    read,
                    json_escape(&bytes_to_hex(slice)),
                    json_escape(&utf8_lossy)
                )
            }
            Err(_) => {
                let err = unsafe { GetLastError().0 };
                format!("{{\"ok\":false,\"error\":{err},\"timed_out\":false}}")
            }
        }
    }

    fn read_file_chunk(handle: HANDLE, timeout_ms: u64) -> String {
        if file_type_name(handle) == "char" && !wait_input_ready(handle, timeout_ms) {
            return "{\"ok\":false,\"error\":null,\"timed_out\":true}".to_string();
        }
        let mut buf = vec![0u8; 512];
        let mut read = 0u32;
        let res = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) };
        match res {
            Ok(()) => {
                let slice = &buf[..read as usize];
                let utf8_lossy = String::from_utf8_lossy(slice);
                format!(
                    "{{\"ok\":true,\"error\":null,\"timed_out\":false,\"bytes\":{},\"hex\":{},\"utf8_lossy\":{}}}",
                    read,
                    json_escape(&bytes_to_hex(slice)),
                    json_escape(&utf8_lossy)
                )
            }
            Err(_) => {
                let err = unsafe { GetLastError().0 };
                format!("{{\"ok\":false,\"error\":{err},\"timed_out\":false}}")
            }
        }
    }

    fn capture_cp_snapshot(
        label: &str,
        stdin_h: HANDLE,
        stdout_h: HANDLE,
        expect_input: bool,
        read_timeout_ms: u64,
    ) -> String {
        let in_cp = unsafe { GetConsoleCP() };
        let out_cp = unsafe { GetConsoleOutputCP() };
        let in_mode = console_mode(stdin_h);
        let out_mode = console_mode(stdout_h);
        let in_type = file_type_name(stdin_h);
        let out_type = file_type_name(stdout_h);

        let w_text = format!("[{label}:W:{TEST_TEXT}]\r\n");
        let wcw = write_console_w_checked(stdout_h, &w_text);

        let cp_encoded = wide_to_cp_bytes(&format!("[{label}:A_CP:{TEST_TEXT}]\r\n"), out_cp);
        let wca_cp = match &cp_encoded {
            Ok(bytes) => write_console_a_checked(stdout_h, bytes),
            Err(e) => (false, Some(*e), 0),
        };

        let utf8_a_text = format!("[{label}:A_UTF8:{TEST_TEXT}]\r\n");
        let wca_utf8 = write_console_a_checked(stdout_h, utf8_a_text.as_bytes());

        let gbk_a_bytes: Vec<u8> = [
            format!("[{label}:A_936:").as_bytes(),
            &[0xd6, 0xd0, 0xce, 0xc4],
            b"ABC]\r\n",
        ]
        .concat();
        let wca_936 = write_console_a_checked(stdout_h, &gbk_a_bytes);

        let wf_utf8_text = format!("[{label}:WF_UTF8:{TEST_TEXT}]\r\n");
        let wf_utf8 = write_file_checked(stdout_h, wf_utf8_text.as_bytes());

        let gbk_wf_bytes: Vec<u8> = [
            format!("[{label}:WF_936:").as_bytes(),
            &[0xd6, 0xd0, 0xce, 0xc4],
            b"ABC]\r\n",
        ]
        .concat();
        let wf_936 = write_file_checked(stdout_h, &gbk_wf_bytes);

        let (rc_w, rc_a, rf) = if expect_input {
            if in_type == "char" {
                let _ = write_file_checked(
                    stdout_h,
                    format!("HARBOR_CP_READY:{label}:read_console_w\r\n").as_bytes(),
                );
                let _ = std::io::stdout().flush();
            }
            let r_w = read_console_w_line(stdin_h, read_timeout_ms);

            if in_type == "char" {
                let _ = write_file_checked(
                    stdout_h,
                    format!("HARBOR_CP_READY:{label}:read_console_a\r\n").as_bytes(),
                );
                let _ = std::io::stdout().flush();
            }
            let r_a = read_console_a_line(stdin_h, read_timeout_ms);

            if in_type == "char" {
                let _ = write_file_checked(
                    stdout_h,
                    format!("HARBOR_CP_READY:{label}:read_file\r\n").as_bytes(),
                );
                let _ = std::io::stdout().flush();
            }
            let r_f = read_file_chunk(stdin_h, read_timeout_ms);
            (Some(r_w), Some(r_a), Some(r_f))
        } else {
            (None, None, None)
        };

        let format_write = |res: (bool, Option<u32>, usize), bytes_hex: &str| {
            format!(
                "{{\"ok\":{},\"error\":{},\"written\":{},\"sent_hex\":{}}}",
                res.0,
                opt_u32_json(res.1),
                res.2,
                json_escape(bytes_hex)
            )
        };

        let cp_sent_hex = cp_encoded
            .as_ref()
            .map(|b| bytes_to_hex(b))
            .unwrap_or_default();

        format!(
            concat!(
                "{{\"label\":{},\"console_cp\":{},\"console_output_cp\":{},",
                "\"stdin_type\":{},\"stdout_type\":{},",
                "\"stdin_mode\":{},\"stdout_mode\":{},",
                "\"writes\":{{",
                "\"write_console_w\":{},",
                "\"write_console_a_active_cp\":{},",
                "\"write_console_a_utf8\":{},",
                "\"write_console_a_936\":{},",
                "\"write_file_utf8\":{},",
                "\"write_file_936\":{}",
                "}},",
                "\"reads\":{{",
                "\"read_console_w\":{},",
                "\"read_console_a\":{},",
                "\"read_file\":{}",
                "}}}}"
            ),
            json_escape(label),
            in_cp,
            out_cp,
            json_escape(in_type),
            json_escape(out_type),
            opt_u32_json(in_mode),
            opt_u32_json(out_mode),
            format_write(wcw, &bytes_to_hex(w_text.as_bytes())),
            format_write(wca_cp, &cp_sent_hex),
            format_write(wca_utf8, &bytes_to_hex(utf8_a_text.as_bytes())),
            format_write(wca_936, &bytes_to_hex(&gbk_a_bytes)),
            format_write(wf_utf8, &bytes_to_hex(wf_utf8_text.as_bytes())),
            format_write(wf_936, &bytes_to_hex(&gbk_wf_bytes)),
            rc_w.as_deref().unwrap_or("null"),
            rc_a.as_deref().unwrap_or("null"),
            rf.as_deref().unwrap_or("null"),
        )
    }

    fn run_filename_probe(dir: &Path) -> String {
        if let Err(err) = fs::create_dir_all(dir) {
            return format!(
                "{{\"ok\":false,\"error\":{}}}",
                json_escape(&err.to_string())
            );
        }
        let target = dir.join(TEST_FILENAME);
        let payload = format!("{TEST_TEXT}\n");
        if let Err(err) = fs::write(&target, payload.as_bytes()) {
            return format!(
                "{{\"ok\":false,\"error\":{}}}",
                json_escape(&err.to_string())
            );
        }
        let mut entries = Vec::new();
        match fs::read_dir(dir) {
            Ok(rd) => {
                for entry in rd.flatten() {
                    let name = entry.file_name();
                    let utf16: Vec<u16> = name.encode_wide().collect();
                    let lossy = name.to_string_lossy().into_owned();
                    entries.push(format!(
                        "{{\"name\":{},\"utf16_hex\":{}}}",
                        json_escape(&lossy),
                        json_escape(&u16s_to_hex(&utf16))
                    ));
                }
            }
            Err(err) => {
                return format!(
                    "{{\"ok\":false,\"error\":{}}}",
                    json_escape(&err.to_string())
                );
            }
        }
        let read_back = fs::read(&target)
            .map(|b| bytes_to_hex(&b))
            .unwrap_or_default();
        format!(
            "{{\"ok\":true,\"target\":{},\"read_back_hex\":{},\"entries\":[{}]}}",
            json_escape(&target.to_string_lossy()),
            json_escape(&read_back),
            entries.join(",")
        )
    }

    fn run_codepage_probe(args: Vec<String>) -> anyhow::Result<()> {
        let mut report_path: Option<PathBuf> = None;
        let mut phase = "single".to_string();
        let mut temp_dir: Option<PathBuf> = None;
        let mut expect_input = false;
        let mut change_cp_via_cmd: Option<u32> = None;
        let mut set_cp_in_proc: Option<u32> = None;
        let mut timeout_ms = 5000u64;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--report" => {
                    i += 1;
                    report_path = Some(PathBuf::from(args.get(i).context("--report needs value")?));
                }
                "--phase" => {
                    i += 1;
                    phase = args.get(i).context("--phase needs value")?.clone();
                }
                "--temp-dir" => {
                    i += 1;
                    temp_dir = Some(PathBuf::from(
                        args.get(i).context("--temp-dir needs value")?,
                    ));
                }
                "--expect-input" => expect_input = true,
                "--change-cp-cmd" => {
                    i += 1;
                    change_cp_via_cmd = Some(
                        args.get(i)
                            .context("--change-cp-cmd needs value")?
                            .parse()?,
                    );
                }
                "--set-cp" => {
                    i += 1;
                    set_cp_in_proc = Some(args.get(i).context("--set-cp needs value")?.parse()?);
                }
                "--timeout-ms" => {
                    i += 1;
                    timeout_ms = args.get(i).context("--timeout-ms needs value")?.parse()?;
                }
                other => bail!("unknown argument to codepage-probe: {other}"),
            }
            i += 1;
        }
        let report_path = report_path.context("--report is required")?;

        let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
        let stdout_h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }?;

        let mut snapshots = Vec::new();
        snapshots.push(capture_cp_snapshot(
            &phase,
            stdin_h,
            stdout_h,
            expect_input,
            timeout_ms,
        ));

        let mut cp_change_note: Option<String> = None;
        if let Some(target_cp) = change_cp_via_cmd {
            let status = Command::new("cmd.exe")
                .args(["/c", &format!("chcp {target_cp}")])
                .status();
            cp_change_note = Some(match status {
                Ok(s) => format!("cmd /c chcp {target_cp} exited with {:?}", s.code()),
                Err(e) => format!("cmd /c chcp {target_cp} failed: {e}"),
            });
            snapshots.push(capture_cp_snapshot(
                &format!("{phase}-after-cmd-chcp-{target_cp}"),
                stdin_h,
                stdout_h,
                expect_input,
                timeout_ms,
            ));
        }
        if let Some(target_cp) = set_cp_in_proc {
            let r1 = unsafe { SetConsoleCP(target_cp) };
            let r2 = unsafe { SetConsoleOutputCP(target_cp) };
            cp_change_note = Some(format!(
                "SetConsoleCP({target_cp})={:?}, SetConsoleOutputCP({target_cp})={:?}",
                r1.is_ok(),
                r2.is_ok()
            ));
            snapshots.push(capture_cp_snapshot(
                &format!("{phase}-after-set-cp-{target_cp}"),
                stdin_h,
                stdout_h,
                expect_input,
                timeout_ms,
            ));
        }

        let filename_probe = temp_dir
            .as_deref()
            .map(run_filename_probe)
            .unwrap_or_else(|| "null".to_string());

        let json = format!(
            concat!(
                "{{\"probe\":\"codepage-probe\",\"phase\":{},\"cp_change_note\":{},",
                "\"snapshots\":[{}],\"filename_probe\":{}}}\n"
            ),
            json_escape(&phase),
            opt_str_json(cp_change_note.as_deref()),
            snapshots.join(","),
            filename_probe
        );

        if let Some(parent) = report_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&report_path, json.as_bytes())?;
        let _ = write_file_checked(stdout_h, b"HARBOR_CP_PROBE_DONE\r\n");
        Ok(())
    }

    fn read_available_console_input(stdin_h: HANDLE, timeout_ms: u64) -> (Vec<String>, Vec<u8>) {
        let mut records_json = Vec::new();
        let mut raw_bytes = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut last_activity = Instant::now();

        while Instant::now() < deadline {
            let mut avail = 0u32;
            if unsafe { GetNumberOfConsoleInputEvents(stdin_h, &mut avail) }.is_err() {
                break;
            }
            if avail == 0 {
                if !records_json.is_empty()
                    && Instant::now().duration_since(last_activity) >= Duration::from_millis(120)
                {
                    break;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let _ = unsafe { WaitForSingleObject(stdin_h, rem.as_millis().min(30) as u32) };
                continue;
            }

            let mut buf = vec![INPUT_RECORD::default(); avail.min(64) as usize];
            let mut read = 0u32;
            if unsafe { ReadConsoleInputW(stdin_h, &mut buf, &mut read) }.is_err() {
                break;
            }
            last_activity = Instant::now();
            for rec in &buf[..read as usize] {
                if rec.EventType == KEY_EVENT as u16 {
                    let k = unsafe { rec.Event.KeyEvent };
                    let ch = unsafe { k.uChar.UnicodeChar };
                    if k.bKeyDown.as_bool() && ch != 0 && ch < 0x80 {
                        raw_bytes.push(ch as u8);
                    }
                    records_json.push(format!(
                        "{{\"key_down\":{},\"vk\":{},\"scan\":{},\"char_u16\":{},\"ctrl_state\":{}}}",
                        k.bKeyDown.as_bool(),
                        k.wVirtualKeyCode,
                        k.wVirtualScanCode,
                        ch,
                        k.dwControlKeyState
                    ));
                } else {
                    records_json.push(format!("{{\"other_event_type\":{}}}", rec.EventType));
                }
            }
        }
        (records_json, raw_bytes)
    }

    fn read_available_vt_bytes(stdin_h: HANDLE, timeout_ms: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut last_activity = Instant::now();

        while Instant::now() < deadline {
            let mut avail = 0u32;
            if unsafe { GetNumberOfConsoleInputEvents(stdin_h, &mut avail) }.is_err() {
                break;
            }
            if avail == 0 {
                if !out.is_empty()
                    && Instant::now().duration_since(last_activity) >= Duration::from_millis(150)
                {
                    break;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let _ = unsafe { WaitForSingleObject(stdin_h, rem.as_millis().min(30) as u32) };
                continue;
            }
            let mut buf = [0u8; 512];
            let mut read = 0u32;
            if unsafe { ReadFile(stdin_h, Some(&mut buf), Some(&mut read), None) }.is_ok()
                && read > 0
            {
                out.extend_from_slice(&buf[..read as usize]);
                last_activity = Instant::now();
            } else {
                break;
            }
        }
        out
    }

    fn drain_input(stdin_h: HANDLE) {
        let mut avail = 0u32;
        while unsafe { GetNumberOfConsoleInputEvents(stdin_h, &mut avail) }.is_ok() && avail > 0 {
            let mut buf = vec![INPUT_RECORD::default(); avail.min(64) as usize];
            let mut read = 0u32;
            if unsafe { ReadConsoleInputW(stdin_h, &mut buf, &mut read) }.is_err() || read == 0 {
                break;
            }
        }
    }

    fn run_extension_probe(args: Vec<String>) -> anyhow::Result<()> {
        let mut input_mode = "vt".to_string();
        let mut report_path: Option<PathBuf> = None;
        let mut timeout_ms = 1200u64;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--input-mode" => {
                    i += 1;
                    input_mode = args.get(i).context("--input-mode needs value")?.clone();
                }
                "--report" => {
                    i += 1;
                    report_path = Some(PathBuf::from(args.get(i).context("--report needs value")?));
                }
                "--timeout-ms" => {
                    i += 1;
                    timeout_ms = args.get(i).context("--timeout-ms needs value")?.parse()?;
                }
                other => bail!("unknown argument to extension-probe: {other}"),
            }
            i += 1;
        }
        if input_mode != "classic" && input_mode != "vt" {
            bail!("--input-mode must be 'classic' or 'vt'");
        }
        let report_path = report_path.context("--report is required")?;

        let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
        let stdout_h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }?;
        let orig_in_mode = console_mode(stdin_h);
        let orig_out_mode = console_mode(stdout_h);

        if let Some(m) = orig_out_mode {
            let desired_out =
                CONSOLE_MODE(m | ENABLE_PROCESSED_OUTPUT.0 | ENABLE_VIRTUAL_TERMINAL_PROCESSING.0);
            let _ = unsafe { SetConsoleMode(stdout_h, desired_out) };
        }
        if let Some(m) = orig_in_mode {
            let base = m & !(ENABLE_LINE_INPUT.0 | ENABLE_ECHO_INPUT.0 | ENABLE_PROCESSED_INPUT.0);
            let desired_in = if input_mode == "vt" {
                CONSOLE_MODE(base | ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            } else {
                CONSOLE_MODE(base & !ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            };
            let _ = unsafe { SetConsoleMode(stdin_h, desired_in) };
        }
        let active_in_mode = console_mode(stdin_h);
        let active_out_mode = console_mode(stdout_h);

        drain_input(stdin_h);

        // 1. Kitty keyboard query: CSI ? u
        let kbd_query = b"\x1b[?u";
        let _ = write_file_checked(stdout_h, kbd_query);
        let (kbd_query_records, kbd_query_bytes) = if input_mode == "vt" {
            (Vec::new(), read_available_vt_bytes(stdin_h, timeout_ms))
        } else {
            read_available_console_input(stdin_h, timeout_ms)
        };

        // 2. Kitty keyboard push + ready marker + read encoded keys + pop
        let _ = write_file_checked(stdout_h, b"\x1b[>1u");
        let _ = write_file_checked(stdout_h, b"HARBOR_KITTY_KEY_READY\r\n");
        let (kbd_keys_records, kbd_keys_bytes) = if input_mode == "vt" {
            (Vec::new(), read_available_vt_bytes(stdin_h, timeout_ms))
        } else {
            read_available_console_input(stdin_h, timeout_ms)
        };
        let _ = write_file_checked(stdout_h, b"\x1b[<u");

        // 3. Kitty graphics bounded APC query: 1x1 RGB query
        drain_input(stdin_h);
        let gfx_query = b"\x1b_Gi=1,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
        let _ = write_file_checked(stdout_h, gfx_query);
        let (gfx_query_records, gfx_query_bytes) = if input_mode == "vt" {
            (Vec::new(), read_available_vt_bytes(stdin_h, timeout_ms))
        } else {
            read_available_console_input(stdin_h, timeout_ms)
        };

        // 4. Kitty graphics bounded small transmit APC
        let gfx_tx_small = b"\x1b_Gi=2,s=1,v=1,a=t,t=d,f=24;AAAA\x1b\\";
        let _ = write_file_checked(stdout_h, gfx_tx_small);
        let (gfx_tx_records, gfx_tx_bytes) = if input_mode == "vt" {
            (Vec::new(), read_available_vt_bytes(stdin_h, timeout_ms))
        } else {
            read_available_console_input(stdin_h, timeout_ms)
        };

        // 5. Kitty graphics >4096B bounded overflow probe (5000 'A' payload)
        let mut gfx_overflow = Vec::with_capacity(5060);
        gfx_overflow.extend_from_slice(b"\x1b_Gi=3,s=1,v=1,a=t,t=d,f=24;");
        gfx_overflow.resize(gfx_overflow.len() + 5000, b'A');
        gfx_overflow.extend_from_slice(b"\x1b\\");
        let _ = write_file_checked(stdout_h, &gfx_overflow);
        let (gfx_ovf_records, gfx_ovf_bytes) = if input_mode == "vt" {
            (Vec::new(), read_available_vt_bytes(stdin_h, 400))
        } else {
            read_available_console_input(stdin_h, 400)
        };

        // Restore console modes before exit.
        if let Some(m) = orig_in_mode {
            let _ = unsafe { SetConsoleMode(stdin_h, CONSOLE_MODE(m)) };
        }
        if let Some(m) = orig_out_mode {
            let _ = unsafe { SetConsoleMode(stdout_h, CONSOLE_MODE(m)) };
        }

        let obs_json = |recs: &[String], bytes: &[u8]| {
            format!(
                "{{\"bytes_hex\":{},\"bytes_utf8_lossy\":{},\"console_records\":[{}]}}",
                json_escape(&bytes_to_hex(bytes)),
                json_escape(&String::from_utf8_lossy(bytes)),
                recs.join(",")
            )
        };

        let mut summary: BTreeMap<&str, String> = BTreeMap::new();
        summary.insert(
            "kbd_query_reply_observed",
            obs_json(&kbd_query_records, &kbd_query_bytes),
        );
        summary.insert(
            "kbd_encoded_keys_observed",
            obs_json(&kbd_keys_records, &kbd_keys_bytes),
        );
        summary.insert(
            "gfx_query_reply_observed",
            obs_json(&gfx_query_records, &gfx_query_bytes),
        );
        summary.insert(
            "gfx_small_tx_reply_observed",
            obs_json(&gfx_tx_records, &gfx_tx_bytes),
        );
        summary.insert(
            "gfx_overflow_reply_observed",
            obs_json(&gfx_ovf_records, &gfx_ovf_bytes),
        );

        let entries: Vec<String> = summary
            .into_iter()
            .map(|(k, v)| format!("{}:{}", json_escape(k), v))
            .collect();

        let json = format!(
            concat!(
                "{{\"probe\":\"extension-probe\",\"input_mode\":{},",
                "\"orig_stdin_mode\":{},\"active_stdin_mode\":{},",
                "\"orig_stdout_mode\":{},\"active_stdout_mode\":{},",
                "\"observations\":{{{}}}}}\n"
            ),
            json_escape(&input_mode),
            opt_u32_json(orig_in_mode),
            opt_u32_json(active_in_mode),
            opt_u32_json(orig_out_mode),
            opt_u32_json(active_out_mode),
            entries.join(",")
        );

        if let Some(parent) = report_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&report_path, json.as_bytes())?;
        let _ = write_file_checked(stdout_h, b"HARBOR_NATIVE_PROBE_DONE\r\n");
        Ok(())
    }

    fn read_kitty_reply_or_key(
        stdin_h: HANDLE,
        input_mode: &str,
        timeout_ms: u64,
    ) -> (Vec<String>, Vec<u8>) {
        if input_mode == "vt" {
            let mut out = Vec::new();
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            while Instant::now() < deadline {
                let mut avail = 0u32;
                if unsafe { GetNumberOfConsoleInputEvents(stdin_h, &mut avail) }.is_err() {
                    break;
                }
                if avail == 0 {
                    if !out.is_empty() {
                        // Brief settle for split escape sequence bytes; stop immediately once
                        // a complete CSI ... u frame or single legacy byte arrived.
                        if out == b"\x01"
                            || (out.starts_with(b"\x1b[")
                                && out[2..].iter().any(|b| (0x40..=0x7e).contains(b)))
                        {
                            break;
                        }
                    }
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let _ = unsafe { WaitForSingleObject(stdin_h, rem.as_millis().min(20) as u32) };
                    continue;
                }
                let mut buf = [0u8; 512];
                let mut read = 0u32;
                if unsafe { ReadFile(stdin_h, Some(&mut buf), Some(&mut read), None) }.is_ok()
                    && read > 0
                {
                    out.extend_from_slice(&buf[..read as usize]);
                    if out == b"\x01"
                        || (out.starts_with(b"\x1b[")
                            && out[2..].iter().any(|b| (0x40..=0x7e).contains(b)))
                    {
                        break;
                    }
                } else {
                    break;
                }
            }
            (Vec::new(), out)
        } else {
            read_available_console_input(stdin_h, timeout_ms)
        }
    }

    fn run_kitty_trace(args: Vec<String>) -> anyhow::Result<()> {
        let mut input_mode = "vt".to_string();
        let mut report_path: Option<PathBuf> = None;
        let mut timeout_ms = 1200u64;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--input-mode" => {
                    i += 1;
                    input_mode = args.get(i).context("--input-mode needs value")?.clone();
                }
                "--report" => {
                    i += 1;
                    report_path = Some(PathBuf::from(args.get(i).context("--report needs value")?));
                }
                "--timeout-ms" => {
                    i += 1;
                    timeout_ms = args.get(i).context("--timeout-ms needs value")?.parse()?;
                }
                other => bail!("unknown argument to kitty-trace: {other}"),
            }
            i += 1;
        }
        if input_mode != "classic" && input_mode != "vt" {
            bail!("--input-mode must be 'classic' or 'vt'");
        }
        let report_path = report_path.context("--report is required")?;

        let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
        let stdout_h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }?;
        let orig_in_mode = console_mode(stdin_h);
        let orig_out_mode = console_mode(stdout_h);

        if let Some(m) = orig_out_mode {
            let desired_out =
                CONSOLE_MODE(m | ENABLE_PROCESSED_OUTPUT.0 | ENABLE_VIRTUAL_TERMINAL_PROCESSING.0);
            let _ = unsafe { SetConsoleMode(stdout_h, desired_out) };
        }
        if let Some(m) = orig_in_mode {
            let base = m & !(ENABLE_LINE_INPUT.0 | ENABLE_ECHO_INPUT.0 | ENABLE_PROCESSED_INPUT.0);
            let desired_in = if input_mode == "vt" {
                CONSOLE_MODE(base | ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            } else {
                CONSOLE_MODE(base & !ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            };
            let _ = unsafe { SetConsoleMode(stdin_h, desired_in) };
        }
        let active_in_mode = console_mode(stdin_h);
        let active_out_mode = console_mode(stdout_h);
        let effective_timeout_ms = if input_mode == "classic" {
            timeout_ms.min(250)
        } else {
            timeout_ms
        };

        drain_input(stdin_h);

        let mut case_jsons = Vec::new();
        let mut all_pass = true;
        let mut record =
            |name: &str, request: &[u8], expected: &[u8], recs: &[String], obs: &[u8]| {
                let passed = obs == expected;
                if !passed {
                    all_pass = false;
                }
                let status = if passed { "PASS" } else { "FAIL" };
                case_jsons.push(format!(
                    concat!(
                        "{{\"name\":{},\"status\":{},\"request_hex\":{},\"expected_hex\":{},",
                        "\"observed_hex\":{},\"observed_utf8_lossy\":{},\"console_records\":[{}]}}"
                    ),
                    json_escape(name),
                    json_escape(status),
                    json_escape(&bytes_to_hex(request)),
                    json_escape(&bytes_to_hex(expected)),
                    json_escape(&bytes_to_hex(obs)),
                    json_escape(&String::from_utf8_lossy(obs)),
                    recs.join(",")
                ));
            };

        // Phase 1: Initial query -> CSI ? 0 u
        let _ = write_file_checked(stdout_h, b"\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record("query_initial", b"\x1b[?u", b"\x1b[?0u", &recs, &obs);

        // Phase 2: Push flags 31 and query -> CSI ? 31 u
        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b[>31u\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record(
            "push_31_and_query",
            b"\x1b[>31u\x1b[?u",
            b"\x1b[?31u",
            &recs,
            &obs,
        );

        // Phase 3: Full 5-flag key encoding checks via host readiness markers
        let key_steps: &[(&str, &str, &[u8])] = &[
            ("key_ctrl_a", "HARBOR_KITTY_KEY:ctrl_a\r\n", b"\x1b[97;5u"),
            (
                "key_shift_enter",
                "HARBOR_KITTY_KEY:shift_enter\r\n",
                b"\x1b[13;2u",
            ),
            (
                "key_a_repeat",
                "HARBOR_KITTY_KEY:a_repeat\r\n",
                b"\x1b[97;1:2;97u",
            ),
            (
                "key_a_release",
                "HARBOR_KITTY_KEY:a_release\r\n",
                b"\x1b[97;1:3u",
            ),
            (
                "key_shift_1",
                "HARBOR_KITTY_KEY:shift_1\r\n",
                b"\x1b[49:33;2;33u",
            ),
            (
                "key_non_us_ctrl_c",
                "HARBOR_KITTY_KEY:non_us_ctrl_c\r\n",
                b"\x1b[1089::99;5u",
            ),
            (
                "key_shift_left",
                "HARBOR_KITTY_KEY:shift_left\r\n",
                b"\x1b[57441u",
            ),
            (
                "key_plain_x",
                "HARBOR_KITTY_KEY:plain_x\r\n",
                b"\x1b[120;1;120u",
            ),
        ];
        for (name, marker, expected) in key_steps {
            drain_input(stdin_h);
            let _ = write_file_checked(stdout_h, marker.as_bytes());
            let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
            record(name, marker.as_bytes(), expected, &recs, &obs);
        }

        // Phase 4: Alternate screen stack isolation (enter clean 0 -> push 1 -> exit restores 31)
        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b[?1049h\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record(
            "alt_screen_isolation",
            b"\x1b[?1049h\x1b[?u",
            b"\x1b[?0u",
            &recs,
            &obs,
        );

        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b[>1u\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record(
            "alt_screen_push_1",
            b"\x1b[>1u\x1b[?u",
            b"\x1b[?1u",
            &recs,
            &obs,
        );

        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b[?1049l\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record(
            "alt_screen_exit_restores_primary_31",
            b"\x1b[?1049l\x1b[?u",
            b"\x1b[?31u",
            &recs,
            &obs,
        );

        // Phase 5: Pop primary stack and verify legacy Ctrl+a (\x01)
        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b[<u\x1b[?u");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record("pop_to_legacy", b"\x1b[<u\x1b[?u", b"\x1b[?0u", &recs, &obs);

        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"HARBOR_KITTY_KEY:legacy_ctrl_a\r\n");
        let (recs, obs) = read_kitty_reply_or_key(stdin_h, &input_mode, effective_timeout_ms);
        record(
            "key_legacy_ctrl_a",
            b"HARBOR_KITTY_KEY:legacy_ctrl_a\r\n",
            b"\x01",
            &recs,
            &obs,
        );

        if let Some(m) = orig_in_mode {
            let _ = unsafe { SetConsoleMode(stdin_h, CONSOLE_MODE(m)) };
        }
        if let Some(m) = orig_out_mode {
            let _ = unsafe { SetConsoleMode(stdout_h, CONSOLE_MODE(m)) };
        }

        let json = format!(
            concat!(
                "{{\"trace\":\"kitty-keyboard-native\",\"input_mode\":{},\"overall\":{},",
                "\"orig_stdin_mode\":{},\"active_stdin_mode\":{},",
                "\"orig_stdout_mode\":{},\"active_stdout_mode\":{},",
                "\"cases\":[{}]}}\n"
            ),
            json_escape(&input_mode),
            json_escape(if all_pass { "PASS" } else { "FAIL" }),
            opt_u32_json(orig_in_mode),
            opt_u32_json(active_in_mode),
            opt_u32_json(orig_out_mode),
            opt_u32_json(active_out_mode),
            case_jsons.join(",")
        );

        if let Some(parent) = report_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&report_path, json.as_bytes())?;
        let done_marker = if all_pass {
            b"HARBOR_KITTY_TRACE_DONE:PASS\r\n".as_slice()
        } else {
            b"HARBOR_KITTY_TRACE_DONE:FAIL\r\n".as_slice()
        };
        let _ = write_file_checked(stdout_h, done_marker);
        Ok(())
    }

    fn encode_b64(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0];
            let b1 = chunk.get(1).copied().unwrap_or(0);
            let b2 = chunk.get(2).copied().unwrap_or(0);
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(b2 & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    fn read_kitty_apc_reply(stdin_h: HANDLE, input_mode: &str, timeout_ms: u64) -> Vec<u8> {
        if input_mode != "vt" {
            let (_, obs) = read_available_console_input(stdin_h, timeout_ms);
            return obs;
        }
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            let mut avail = 0u32;
            if unsafe { GetNumberOfConsoleInputEvents(stdin_h, &mut avail) }.is_err() {
                break;
            }
            if avail == 0 {
                if out.starts_with(b"\x1b_G") && out.ends_with(b"\x1b\\") {
                    break;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let _ = unsafe { WaitForSingleObject(stdin_h, rem.as_millis().min(20) as u32) };
                continue;
            }
            let mut buf = [0u8; 512];
            let mut read = 0u32;
            if unsafe { ReadFile(stdin_h, Some(&mut buf), Some(&mut read), None) }.is_ok()
                && read > 0
            {
                out.extend_from_slice(&buf[..read as usize]);
                if out.starts_with(b"\x1b_G") && out.ends_with(b"\x1b\\") {
                    break;
                }
            } else {
                break;
            }
        }
        out
    }

    fn run_kitty_graphics_trace(args: Vec<String>) -> anyhow::Result<()> {
        let mut input_mode = "vt".to_string();
        let mut report_path: Option<PathBuf> = None;
        let mut timeout_ms = 2000u64;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--input-mode" => {
                    i += 1;
                    input_mode = args.get(i).context("--input-mode needs value")?.clone();
                }
                "--report" => {
                    i += 1;
                    report_path = Some(PathBuf::from(args.get(i).context("--report needs value")?));
                }
                "--timeout-ms" => {
                    i += 1;
                    timeout_ms = args.get(i).context("--timeout-ms needs value")?.parse()?;
                }
                other => bail!("unknown argument to kitty-graphics-trace: {other}"),
            }
            i += 1;
        }
        if input_mode != "classic" && input_mode != "vt" {
            bail!("--input-mode must be 'classic' or 'vt'");
        }
        let report_path = report_path.context("--report is required")?;

        let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
        let stdout_h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }?;
        let orig_in_mode = console_mode(stdin_h);
        let orig_out_mode = console_mode(stdout_h);

        if let Some(m) = orig_out_mode {
            let desired_out =
                CONSOLE_MODE(m | ENABLE_PROCESSED_OUTPUT.0 | ENABLE_VIRTUAL_TERMINAL_PROCESSING.0);
            let _ = unsafe { SetConsoleMode(stdout_h, desired_out) };
        }
        if let Some(m) = orig_in_mode {
            let base = m & !(ENABLE_LINE_INPUT.0 | ENABLE_ECHO_INPUT.0 | ENABLE_PROCESSED_INPUT.0);
            let desired_in = if input_mode == "vt" {
                CONSOLE_MODE(base | ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            } else {
                CONSOLE_MODE(base & !ENABLE_VIRTUAL_TERMINAL_INPUT.0)
            };
            let _ = unsafe { SetConsoleMode(stdin_h, desired_in) };
        }
        let active_in_mode = console_mode(stdin_h);
        let active_out_mode = console_mode(stdout_h);

        drain_input(stdin_h);
        let mut case_jsons = Vec::new();
        let mut all_pass = true;
        let mut record_exact = |name: &str, expected: &[u8], obs: &[u8]| {
            let passed = obs == expected;
            if !passed {
                all_pass = false;
            }
            case_jsons.push(format!(
                "{{\"name\":{},\"status\":{},\"expected_hex\":{},\"observed_hex\":{},\"observed_utf8_lossy\":{}}}",
                json_escape(name),
                json_escape(if passed { "PASS" } else { "FAIL" }),
                json_escape(&bytes_to_hex(expected)),
                json_escape(&bytes_to_hex(obs)),
                json_escape(&String::from_utf8_lossy(obs)),
            ));
        };

        // 1. Kitty graphics capability query
        let _ = write_file_checked(stdout_h, b"\x1b_Ga=q,i=31;AAAA\x1b\\");
        let obs = read_kitty_apc_reply(stdin_h, &input_mode, timeout_ms);
        record_exact("query_a_q", b"\x1b_Gi=31;OK\x1b\\", &obs);

        // 2. Multi-chunk (> 4096 B) f=24 RGB transmit+display
        drain_input(stdin_h);
        let rgb: Vec<u8> = (0..(64 * 64 * 3)).map(|idx| (idx % 251) as u8).collect();
        let b64 = encode_b64(&rgb);
        assert!(b64.len() > 4096);
        let chunks: Vec<&str> = b64
            .as_bytes()
            .chunks(2048)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        for (idx, chunk) in chunks.iter().enumerate() {
            let more = u8::from(idx + 1 < chunks.len());
            let frame = if idx == 0 {
                format!("\x1b_Ga=T,i=101,f=24,s=64,v=64,c=12,r=6,C=1,m={more};{chunk}\x1b\\")
            } else {
                format!("\x1b_Gm={more};{chunk}\x1b\\")
            };
            let _ = write_file_checked(stdout_h, frame.as_bytes());
        }
        let obs = read_kitty_apc_reply(stdin_h, &input_mode, timeout_ms);
        record_exact(
            "multichunk_rgb_transmit_display",
            b"\x1b_Gi=101;OK\x1b\\",
            &obs,
        );

        // 3. Secondary placement with negative z-band
        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b_Ga=p,i=101,p=2,c=8,r=4,z=-2,C=1\x1b\\");
        let obs = read_kitty_apc_reply(stdin_h, &input_mode, timeout_ms);
        record_exact("place_below_text", b"\x1b_Gi=101,p=2;OK\x1b\\", &obs);

        // 4. Reject t=f host file transfer without accessing disk
        drain_input(stdin_h);
        let _ = write_file_checked(stdout_h, b"\x1b_Ga=t,i=102,t=f;L2V0Yy9wYXNzd2Q=\x1b\\");
        let obs = read_kitty_apc_reply(stdin_h, &input_mode, timeout_ms);
        let enotsup_ok = obs.starts_with(b"\x1b_Gi=102;ENOTSUP:") && obs.ends_with(b"\x1b\\");
        if !enotsup_ok {
            all_pass = false;
        }
        case_jsons.push(format!(
            "{{\"name\":\"reject_file_transfer_tf\",\"status\":{},\"expected_hex\":{},\"observed_hex\":{},\"observed_utf8_lossy\":{}}}",
            json_escape(if enotsup_ok { "PASS" } else { "FAIL" }),
            json_escape("prefix:1b5f47693d3130323b454e4f545355503a"),
            json_escape(&bytes_to_hex(&obs)),
            json_escape(&String::from_utf8_lossy(&obs)),
        ));

        // 5. Delete placements/images and RIS cleanup
        let _ = write_file_checked(stdout_h, b"\x1b_Ga=d,d=A\x1b\\\x1bc");

        if let Some(m) = orig_in_mode {
            let _ = unsafe { SetConsoleMode(stdin_h, CONSOLE_MODE(m)) };
        }
        if let Some(m) = orig_out_mode {
            let _ = unsafe { SetConsoleMode(stdout_h, CONSOLE_MODE(m)) };
        }

        let json = format!(
            concat!(
                "{{\"trace\":\"kitty-graphics-native\",\"input_mode\":{},\"overall\":{},",
                "\"payload_b64_bytes\":{},\"chunk_count\":{},",
                "\"orig_stdin_mode\":{},\"active_stdin_mode\":{},",
                "\"orig_stdout_mode\":{},\"active_stdout_mode\":{},",
                "\"cases\":[{}]}}\n"
            ),
            json_escape(&input_mode),
            json_escape(if all_pass { "PASS" } else { "FAIL" }),
            b64.len(),
            chunks.len(),
            opt_u32_json(orig_in_mode),
            opt_u32_json(active_in_mode),
            opt_u32_json(orig_out_mode),
            opt_u32_json(active_out_mode),
            case_jsons.join(",")
        );

        if let Some(parent) = report_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&report_path, json.as_bytes())?;
        let done_marker = if all_pass {
            b"HARBOR_KITTY_GFX_DONE:PASS\r\n".as_slice()
        } else {
            b"HARBOR_KITTY_GFX_DONE:FAIL\r\n".as_slice()
        };
        let _ = write_file_checked(stdout_h, done_marker);
        Ok(())
    }
}
