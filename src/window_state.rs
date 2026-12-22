//! Client-local atomic JSON persistence and monitor work-area validation for window geometry.

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use winit::window::Window;

const STATE_SCHEMA_VERSION: u64 = 1;
/// Win32 places minimized windows near `-32000`; reject sentinel coordinates.
const MINIMIZED_SENTINEL_LIMIT: i32 = -30_000;
const MIN_CLAMPED_WIDTH: i32 = 320;
const MIN_CLAMPED_HEIGHT: i32 = 200;

/// Win32 `SW_SHOWMINIMIZED` / `SW_SHOWMAXIMIZED` / `WPF_RESTORETOMAXIMIZED` constants.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SHOW_MINIMIZED: u32 = 2;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SHOW_MAXIMIZED: u32 = 3;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const RESTORE_TO_MAXIMIZED_FLAG: u32 = 0x2;

/// Debounce delay after window move/resize before persisting updated geometry.
pub(crate) const WINDOW_STATE_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);

/// Outer window rectangle in virtual-screen physical pixel coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl WindowRect {
    pub(crate) const fn right(self) -> i32 {
        self.x.saturating_add(self.width)
    }

    pub(crate) const fn bottom(self) -> i32 {
        self.y.saturating_add(self.height)
    }

    pub(crate) const fn is_valid_normal(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.x > MINIMIZED_SENTINEL_LIMIT
            && self.y > MINIMIZED_SENTINEL_LIMIT
    }
}

/// Persisted normal (restored) window bounds and maximized state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PersistedWindowState {
    pub bounds: WindowRect,
    pub maximized: bool,
}

/// Connected monitor work area in virtual-screen physical pixel coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MonitorWorkArea {
    pub work: WindowRect,
    pub is_primary: bool,
}

/// Loads persisted window geometry from `path`.
///
/// Missing files return `None` silently; unreadable or malformed files log a
/// warning and fall back to default placement without modifying disk state.
pub(crate) fn load_window_state(path: &Path) -> Option<PersistedWindowState> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring unreadable window-state file"
            );
            return None;
        }
    };

    match parse_window_state(&source) {
        Ok(state) => Some(state),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring malformed window-state file"
            );
            None
        }
    }
}

/// Atomically writes `state` as versioned JSON to `path`.
pub(crate) fn save_window_state(path: &Path, state: PersistedWindowState) -> Result<()> {
    if !state.bounds.is_valid_normal() {
        bail!(
            "refusing to persist invalid window bounds: {:?}",
            state.bounds
        );
    }
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("window-state path '{}' has no parent", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create parent directory for '{}'", path.display()))?;

    let payload = serialize_window_state(state);
    let mut staged = tempfile::Builder::new()
        .prefix(".harbor-window-state-")
        .tempfile_in(parent)
        .with_context(|| format!("stage temp file in '{}'", parent.display()))?;
    staged
        .write_all(payload.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .with_context(|| {
            format!(
                "write/sync staged window-state file for '{}'",
                path.display()
            )
        })?;
    staged
        .persist(path)
        .map_err(|err| err.error)
        .with_context(|| format!("persist window-state file to '{}'", path.display()))?;
    Ok(())
}

/// Validates and fully clamps `saved` into the best matching connected monitor's work area.
pub(crate) fn validate_and_clamp_bounds(
    saved: WindowRect,
    monitors: &[MonitorWorkArea],
) -> Option<WindowRect> {
    if monitors.is_empty() || !saved.is_valid_normal() {
        return None;
    }

    let valid_monitors: Vec<(usize, MonitorWorkArea)> = monitors
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, m)| m.work.width > 0 && m.work.height > 0)
        .collect();
    if valid_monitors.is_empty() {
        return None;
    }

    let target = select_target_monitor(saved, &valid_monitors);
    let work = target.work;

    let min_w = work.width.min(MIN_CLAMPED_WIDTH);
    let min_h = work.height.min(MIN_CLAMPED_HEIGHT);
    let width = saved.width.clamp(min_w, work.width);
    let height = saved.height.clamp(min_h, work.height);

    let max_x = work.right().saturating_sub(width);
    let max_y = work.bottom().saturating_sub(height);
    let x = saved.x.clamp(work.x, max_x);
    let y = saved.y.clamp(work.y, max_y);

    Some(WindowRect {
        x,
        y,
        width,
        height,
    })
}

fn select_target_monitor(
    saved: WindowRect,
    monitors: &[(usize, MonitorWorkArea)],
) -> MonitorWorkArea {
    // 1. Prefer the monitor with the largest overlap area (tie-break: primary, then index).
    let best_overlap = monitors
        .iter()
        .copied()
        .filter_map(|(idx, monitor)| {
            let area = intersection_area(saved, monitor.work);
            (area > 0).then_some((area, monitor.is_primary, std::cmp::Reverse(idx), monitor))
        })
        .max_by_key(|(area, is_primary, rev_idx, _)| (*area, *is_primary, *rev_idx));
    if let Some((_, _, _, monitor)) = best_overlap {
        return monitor;
    }

    // 2. When completely off-screen, fall back to the nearest monitor (tie-break: primary, then index).
    let center_x = i64::from(saved.x) + i64::from(saved.width) / 2;
    let center_y = i64::from(saved.y) + i64::from(saved.height) / 2;
    monitors
        .iter()
        .copied()
        .min_by_key(|(idx, monitor)| {
            let dist = squared_distance_to_rect(center_x, center_y, monitor.work);
            (dist, !monitor.is_primary, *idx)
        })
        .expect("monitors is non-empty")
        .1
}

fn intersection_area(a: WindowRect, b: WindowRect) -> i64 {
    let left = i64::from(a.x).max(i64::from(b.x));
    let top = i64::from(a.y).max(i64::from(b.y));
    let right = (i64::from(a.x) + i64::from(a.width)).min(i64::from(b.x) + i64::from(b.width));
    let bottom = (i64::from(a.y) + i64::from(a.height)).min(i64::from(b.y) + i64::from(b.height));
    let w = (right - left).max(0);
    let h = (bottom - top).max(0);
    w * h
}

fn squared_distance_to_rect(px: i64, py: i64, rect: WindowRect) -> i128 {
    let left = i64::from(rect.x);
    let top = i64::from(rect.y);
    let right = left + i64::from(rect.width);
    let bottom = top + i64::from(rect.height);
    let dx = i128::from(px - px.clamp(left, right));
    let dy = i128::from(py - py.clamp(top, bottom));
    dx * dx + dy * dy
}

/// Interprets Win32 placement fields while excluding minimized state and sentinel coordinates.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn resolve_captured_state(
    show_cmd: u32,
    flags: u32,
    normal_screen_rect: Option<WindowRect>,
    current_rect: Option<WindowRect>,
    last_normal_bounds: Option<WindowRect>,
) -> Option<PersistedWindowState> {
    let valid_normal = last_normal_bounds.filter(|r| r.is_valid_normal());
    let valid_placement = normal_screen_rect.filter(|r| r.is_valid_normal());
    let valid_current = current_rect.filter(|r| r.is_valid_normal());

    let (maximized, bounds) = match show_cmd {
        SHOW_MAXIMIZED => (true, valid_normal.or(valid_placement)),
        SHOW_MINIMIZED => (
            (flags & RESTORE_TO_MAXIMIZED_FLAG) != 0,
            valid_normal.or(valid_placement),
        ),
        _ => (false, valid_current.or(valid_normal).or(valid_placement)),
    };

    bounds.map(|bounds| PersistedWindowState { bounds, maximized })
}

fn serialize_window_state(state: PersistedWindowState) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"version\": {STATE_SCHEMA_VERSION},");
    let _ = writeln!(out, "  \"x\": {},", state.bounds.x);
    let _ = writeln!(out, "  \"y\": {},", state.bounds.y);
    let _ = writeln!(out, "  \"width\": {},", state.bounds.width);
    let _ = writeln!(out, "  \"height\": {},", state.bounds.height);
    let _ = writeln!(out, "  \"maximized\": {}", state.maximized);
    let _ = writeln!(out, "}}");
    out
}

fn parse_window_state(source: &str) -> Result<PersistedWindowState> {
    let root = parse_json(source)?;
    let fields = match root {
        JsonValue::Object(fields) => fields,
        _ => bail!("root JSON value must be an object"),
    };

    let version = find_field(&fields, "version")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| anyhow!("missing or invalid integer 'version'"))?;
    if version != STATE_SCHEMA_VERSION {
        bail!("unsupported window-state schema version {version}");
    }

    let x = find_field(&fields, "x")
        .and_then(JsonValue::as_i32)
        .ok_or_else(|| anyhow!("missing or invalid integer 'x'"))?;
    let y = find_field(&fields, "y")
        .and_then(JsonValue::as_i32)
        .ok_or_else(|| anyhow!("missing or invalid integer 'y'"))?;
    let width = find_field(&fields, "width")
        .and_then(JsonValue::as_i32)
        .ok_or_else(|| anyhow!("missing or invalid integer 'width'"))?;
    let height = find_field(&fields, "height")
        .and_then(JsonValue::as_i32)
        .ok_or_else(|| anyhow!("missing or invalid integer 'height'"))?;
    let maximized = find_field(&fields, "maximized")
        .and_then(JsonValue::as_bool)
        .ok_or_else(|| anyhow!("missing or invalid boolean 'maximized'"))?;

    let bounds = WindowRect {
        x,
        y,
        width,
        height,
    };
    if !bounds.is_valid_normal() {
        bail!("invalid window bounds: {bounds:?}");
    }

    Ok(PersistedWindowState { bounds, maximized })
}

fn find_field<'a>(fields: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

const MAX_JSON_DEPTH: usize = 8;

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    Int(i128),
    OtherNumber,
    String,
    Array,
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Int(n) => i32::try_from(*n).ok(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

fn parse_json(source: &str) -> Result<JsonValue> {
    let mut parser = JsonParser {
        bytes: source.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        bail!("unexpected trailing data at byte {}", parser.pos);
    }
    Ok(value)
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(other) => bail!("expected '{}', found '{}'", expected as char, other as char),
            None => bail!("unexpected EOF looking for '{}'", expected as char),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue> {
        let Some(b) = self.peek() else {
            bail!("unexpected EOF in JSON value");
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(|_| JsonValue::String),
            b't' => self.parse_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.parse_literal(b"false", JsonValue::Bool(false)),
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => bail!("unexpected JSON token '{}'", other as char),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            bail!("invalid JSON literal at byte {}", self.pos);
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos).copied() {
            Some(b'0') => {
                self.pos += 1;
                if self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    bail!("leading zeros not allowed in JSON integer");
                }
            }
            Some(b'1'..=b'9') => {
                while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
            }
            _ => bail!("invalid JSON number at byte {}", self.pos),
        }
        let mut is_int = true;
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_int = false;
            self.pos += 1;
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                bail!("invalid JSON fraction at byte {}", self.pos);
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            is_int = false;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                bail!("invalid JSON exponent at byte {}", self.pos);
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if !is_int {
            return Ok(JsonValue::OtherNumber);
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .context("invalid UTF-8 in JSON integer")?;
        match text.parse::<i128>() {
            Ok(n) => Ok(JsonValue::Int(n)),
            Err(_) => Ok(JsonValue::OtherNumber),
        }
    }

    fn parse_string(&mut self) -> Result<String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(&esc) = self.bytes.get(self.pos) else {
                        bail!("unterminated escape sequence");
                    };
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = self
                                .bytes
                                .get(self.pos..self.pos + 4)
                                .ok_or_else(|| anyhow!("incomplete unicode escape"))?;
                            let hex_str =
                                std::str::from_utf8(hex).context("invalid unicode escape bytes")?;
                            let code = u32::from_str_radix(hex_str, 16)
                                .context("invalid unicode escape hex")?;
                            self.pos += 4;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            } else {
                                bail!("unsupported unicode escape \\u{hex_str}");
                            }
                        }
                        other => bail!("invalid escape '\\{}'", other as char),
                    }
                }
                0..=0x1f => bail!("unescaped control byte in JSON string"),
                _ => {
                    let ch_bytes = &self.bytes[self.pos - 1..];
                    let s = std::str::from_utf8(ch_bytes).context("invalid UTF-8 in string")?;
                    let ch = s.chars().next().expect("non-empty UTF-8 slice");
                    out.push(ch);
                    self.pos += ch.len_utf8() - 1;
                }
            }
        }
        bail!("unterminated JSON string")
    }

    fn parse_array(&mut self) -> Result<JsonValue> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            bail!("JSON nesting too deep");
        }
        self.expect_byte(b'[')?;
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array);
        }
        loop {
            let _ = self.parse_value()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array);
                }
                Some(other) => bail!("expected ',' or ']', found '{}'", other as char),
                None => bail!("unterminated JSON array"),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            bail!("JSON nesting too deep");
        }
        self.expect_byte(b'{')?;
        let mut fields = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(fields));
        }
        loop {
            let key = self.parse_string()?;
            self.expect_byte(b':')?;
            let value = self.parse_value()?;
            fields.push((key, value));
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(fields));
                }
                Some(other) => bail!("expected ',' or '}}', found '{}'", other as char),
                None => bail!("unterminated JSON object"),
            }
        }
    }
}

/// Enumerates connected monitor work areas in virtual-screen physical pixels.
#[cfg(target_os = "windows")]
pub(crate) fn enumerate_monitor_work_areas() -> Vec<MonitorWorkArea> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    use windows_core::BOOL;

    unsafe extern "system" fn callback(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let monitors = unsafe { &mut *(data.0 as *mut Vec<MonitorWorkArea>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmonitor, &mut info).as_bool() } {
            let r = info.rcWork;
            let work = WindowRect {
                x: r.left,
                y: r.top,
                width: r.right.saturating_sub(r.left),
                height: r.bottom.saturating_sub(r.top),
            };
            let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY) != 0;
            monitors.push(MonitorWorkArea { work, is_primary });
        }
        BOOL(1)
    }

    let mut monitors = Vec::new();
    let ptr = (&mut monitors as *mut Vec<MonitorWorkArea>) as isize;
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(callback), LPARAM(ptr));
    }
    monitors
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn enumerate_monitor_work_areas() -> Vec<MonitorWorkArea> {
    Vec::new()
}

/// Returns the outer window rect when the window is currently in its normal (non-min/max) state.
#[cfg(target_os = "windows")]
pub(crate) fn capture_normal_window_rect(window: &Window) -> Option<WindowRect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, GetWindowRect, WINDOWPLACEMENT,
    };

    let hwnd = HWND(crate::chrome::win32_hwnd(window)? as *mut std::ffi::c_void);
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement).ok()? };
    if matches!(placement.showCmd, SHOW_MINIMIZED | SHOW_MAXIMIZED) {
        return None;
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
    let bounds = WindowRect {
        x: rect.left,
        y: rect.top,
        width: rect.right.saturating_sub(rect.left),
        height: rect.bottom.saturating_sub(rect.top),
    };
    bounds.is_valid_normal().then_some(bounds)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn capture_normal_window_rect(_window: &Window) -> Option<WindowRect> {
    None
}

/// Captures normal bounds and maximized state from Win32 placement, excluding minimized state.
#[cfg(target_os = "windows")]
pub(crate) fn capture_window_state(
    window: &Window,
    last_normal_bounds: Option<WindowRect>,
) -> Option<PersistedWindowState> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, GetWindowRect, WINDOWPLACEMENT,
    };

    let hwnd = HWND(crate::chrome::win32_hwnd(window)? as *mut std::ffi::c_void);
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement).ok()? };

    // `WINDOWPLACEMENT.rcNormalPosition` uses workspace coordinates (relative to the primary
    // monitor's work-area origin), whereas `GetWindowRect` and `MONITORINFO.rcWork` use
    // virtual-screen coordinates. Shift by the primary monitor work-area origin to align them.
    let (work_origin_x, work_origin_y) = enumerate_monitor_work_areas()
        .into_iter()
        .find(|m| m.is_primary)
        .map(|m| (m.work.x, m.work.y))
        .unwrap_or((0, 0));

    let np = placement.rcNormalPosition;
    let normal_screen_rect = Some(WindowRect {
        x: np.left.saturating_add(work_origin_x),
        y: np.top.saturating_add(work_origin_y),
        width: np.right.saturating_sub(np.left),
        height: np.bottom.saturating_sub(np.top),
    });

    let current_rect = if !matches!(placement.showCmd, SHOW_MINIMIZED | SHOW_MAXIMIZED) {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect).ok() }.map(|_| WindowRect {
            x: rect.left,
            y: rect.top,
            width: rect.right.saturating_sub(rect.left),
            height: rect.bottom.saturating_sub(rect.top),
        })
    } else {
        None
    };

    resolve_captured_state(
        placement.showCmd,
        placement.flags.0,
        normal_screen_rect,
        current_rect,
        last_normal_bounds,
    )
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn capture_window_state(
    _window: &Window,
    _last_normal_bounds: Option<WindowRect>,
) -> Option<PersistedWindowState> {
    None
}

/// Applies normal outer window bounds while hidden without activating or reordering.
#[cfg(target_os = "windows")]
pub(crate) fn apply_normal_window_bounds(window: &Window, bounds: WindowRect) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

    if !bounds.is_valid_normal() {
        return;
    }
    let Some(raw_hwnd) = crate::chrome::win32_hwnd(window) else {
        return;
    };
    let hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);
    if let Err(err) = unsafe {
        SetWindowPos(
            hwnd,
            None,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    } {
        tracing::warn!(%err, ?bounds, "failed to restore window bounds before first present");
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn apply_normal_window_bounds(_window: &Window, _bounds: WindowRect) {}

/// Shows the window on first present in either normal or maximized state and focuses it.
#[cfg(target_os = "windows")]
pub(crate) fn show_window_with_state(window: &Window, maximized: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWMAXIMIZED, ShowWindow};

    if maximized && let Some(raw_hwnd) = crate::chrome::win32_hwnd(window) {
        let hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        }
        window.focus_window();
        return;
    }
    window.set_visible(true);
    window.focus_window();
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn show_window_with_state(window: &Window, maximized: bool) {
    window.set_visible(true);
    if maximized {
        window.set_maximized(true);
    }
    window.focus_window();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary(x: i32, y: i32, width: i32, height: i32) -> MonitorWorkArea {
        MonitorWorkArea {
            work: WindowRect {
                x,
                y,
                width,
                height,
            },
            is_primary: true,
        }
    }

    fn secondary(x: i32, y: i32, width: i32, height: i32) -> MonitorWorkArea {
        MonitorWorkArea {
            work: WindowRect {
                x,
                y,
                width,
                height,
            },
            is_primary: false,
        }
    }

    #[test]
    fn json_round_trips_normal_negative_and_maximized_states() {
        let cases = [
            PersistedWindowState {
                bounds: WindowRect {
                    x: 120,
                    y: 80,
                    width: 1280,
                    height: 720,
                },
                maximized: false,
            },
            PersistedWindowState {
                bounds: WindowRect {
                    x: -1600,
                    y: -120,
                    width: 1400,
                    height: 900,
                },
                maximized: true,
            },
        ];

        for expected in cases {
            let json = serialize_window_state(expected);
            let parsed = parse_window_state(&json).expect("valid serialized window state");
            assert_eq!(parsed, expected);
        }
    }

    #[test]
    fn parser_rejects_malformed_wrong_version_zero_size_and_minimized_sentinels() {
        let invalid = [
            "",
            "[]",
            "{not json",
            r#"{"version":2,"x":10,"y":10,"width":800,"height":600,"maximized":false}"#,
            r#"{"version":1,"x":10,"y":10,"width":0,"height":600,"maximized":false}"#,
            r#"{"version":1,"x":10,"y":10,"width":800,"height":-5,"maximized":false}"#,
            r#"{"version":1,"x":-32000,"y":-32000,"width":800,"height":600,"maximized":false}"#,
            r#"{"version":1,"x":10,"y":-30000,"width":800,"height":600,"maximized":false}"#,
            r#"{"version":1,"x":10.5,"y":10,"width":800,"height":600,"maximized":false}"#,
            r#"{"version":1,"x":10,"y":10,"width":800,"height":600}"#,
            r#"{"version":1,"x":10,"y":10,"width":800,"height":600,"maximized":"true"}"#,
        ];

        for payload in invalid {
            assert!(
                parse_window_state(payload).is_err(),
                "expected invalid payload to be rejected: {payload}"
            );
        }
    }

    #[test]
    fn save_and_load_round_trip_and_missing_or_corrupt_files_return_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir
            .path()
            .join("instances")
            .join("dev")
            .join("window-state.json");

        // Missing file returns None silently.
        assert_eq!(load_window_state(&path), None);

        let expected = PersistedWindowState {
            bounds: WindowRect {
                x: -1000,
                y: 40,
                width: 1100,
                height: 700,
            },
            maximized: true,
        };
        save_window_state(&path, expected).expect("atomic save succeeds");
        assert_eq!(load_window_state(&path), Some(expected));

        // Corrupt file returns None cleanly without panicking.
        fs::write(&path, "{broken").expect("write corrupt file");
        assert_eq!(load_window_state(&path), None);

        // Minimized sentinel bounds are refused on save.
        let invalid = PersistedWindowState {
            bounds: WindowRect {
                x: -32000,
                y: -32000,
                width: 800,
                height: 600,
            },
            maximized: false,
        };
        assert!(save_window_state(&path, invalid).is_err());
    }

    #[test]
    fn clamps_in_bounds_and_partially_off_screen_on_all_four_edges() {
        let monitors = [primary(0, 0, 1920, 1040)];

        let inside = WindowRect {
            x: 100,
            y: 120,
            width: 1200,
            height: 600,
        };
        assert_eq!(validate_and_clamp_bounds(inside, &monitors), Some(inside));

        let off_left_top = WindowRect {
            x: -200,
            y: -50,
            width: 800,
            height: 500,
        };
        assert_eq!(
            validate_and_clamp_bounds(off_left_top, &monitors),
            Some(WindowRect {
                x: 0,
                y: 0,
                width: 800,
                height: 500,
            })
        );

        let off_right_bottom = WindowRect {
            x: 1500,
            y: 800,
            width: 800,
            height: 500,
        };
        assert_eq!(
            validate_and_clamp_bounds(off_right_bottom, &monitors),
            Some(WindowRect {
                x: 1120,
                y: 540,
                width: 800,
                height: 500,
            })
        );
    }

    #[test]
    fn selects_largest_overlap_handles_negative_coords_and_falls_back_when_disconnected() {
        let monitors = [secondary(-1920, 0, 1920, 1040), primary(0, 0, 2560, 1400)];

        // Spans both monitors with more area on the negative secondary monitor.
        let mostly_left = WindowRect {
            x: -1000,
            y: 100,
            width: 1200,
            height: 700,
        };
        assert_eq!(
            validate_and_clamp_bounds(mostly_left, &monitors),
            Some(WindowRect {
                x: -1200,
                y: 100,
                width: 1200,
                height: 700,
            })
        );

        // Saved on a disconnected monitor far to the right -> nearest monitor is primary.
        let disconnected = WindowRect {
            x: 4000,
            y: 200,
            width: 1000,
            height: 700,
        };
        assert_eq!(
            validate_and_clamp_bounds(disconnected, &monitors),
            Some(WindowRect {
                x: 1560,
                y: 200,
                width: 1000,
                height: 700,
            })
        );

        // Empty monitor list returns None.
        assert_eq!(validate_and_clamp_bounds(disconnected, &[]), None);
    }

    #[test]
    fn shrinks_oversized_bounds_to_target_work_area_across_dpi_changes() {
        // Saved on a 4K 100% display, restored onto a smaller 1280x680 effective work area.
        let small = [primary(0, 0, 1280, 680)];
        let oversized = WindowRect {
            x: 200,
            y: 150,
            width: 2400,
            height: 1500,
        };
        assert_eq!(
            validate_and_clamp_bounds(oversized, &small),
            Some(WindowRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 680,
            })
        );

        // Mixed-DPI setup: secondary high-DPI monitor has smaller physical work area.
        let mixed = [primary(0, 0, 1920, 1040), secondary(1920, 0, 1024, 720)];
        let on_secondary = WindowRect {
            x: 1950,
            y: 20,
            width: 1400,
            height: 900,
        };
        assert_eq!(
            validate_and_clamp_bounds(on_secondary, &mixed),
            Some(WindowRect {
                x: 1920,
                y: 0,
                width: 1024,
                height: 720,
            })
        );
    }

    #[test]
    fn resolve_captured_state_handles_normal_maximized_and_minimized() {
        let normal = WindowRect {
            x: 80,
            y: 60,
            width: 1200,
            height: 700,
        };
        let moved = WindowRect {
            x: 200,
            y: 100,
            width: 1000,
            height: 650,
        };
        let sentinel = WindowRect {
            x: -32000,
            y: -32000,
            width: 160,
            height: 28,
        };

        // Normal prefers current outer rect.
        assert_eq!(
            resolve_captured_state(1, 0, Some(normal), Some(moved), Some(normal)),
            Some(PersistedWindowState {
                bounds: moved,
                maximized: false,
            })
        );

        // Maximized preserves last normal bounds and flags maximized.
        assert_eq!(
            resolve_captured_state(SHOW_MAXIMIZED, 0, Some(moved), Some(sentinel), Some(normal)),
            Some(PersistedWindowState {
                bounds: normal,
                maximized: true,
            })
        );

        // Minimized from normal saves pre-minimize bounds with maximized=false.
        assert_eq!(
            resolve_captured_state(SHOW_MINIMIZED, 0, Some(moved), Some(sentinel), Some(normal)),
            Some(PersistedWindowState {
                bounds: normal,
                maximized: false,
            })
        );

        // Minimized from maximized preserves restore-to-maximized flag.
        assert_eq!(
            resolve_captured_state(
                SHOW_MINIMIZED,
                RESTORE_TO_MAXIMIZED_FLAG,
                Some(normal),
                Some(sentinel),
                None,
            ),
            Some(PersistedWindowState {
                bounds: normal,
                maximized: true,
            })
        );

        // If only sentinel coordinates are available, refuse to persist.
        assert_eq!(
            resolve_captured_state(SHOW_MINIMIZED, 0, Some(sentinel), Some(sentinel), None),
            None
        );
    }
}
