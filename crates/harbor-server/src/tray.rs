//! Resident Windows system tray icon and context menu hosted by `harbor-server.exe`.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use harbor_ipc::protocol::{SessionIdDto, UpdateChannelDto};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, CheckMenuRadioItem, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
    GetWindowLongPtrW, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW, LoadImageW,
    MF_BYCOMMAND, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PM_NOREMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetMenuDefaultItem, SetWindowLongPtrW,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
    UnregisterClassW, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCCREATE, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::PCWSTR;

use crate::runtime::ServerControl;
use crate::workspace::TrayNotification;

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_SHUTDOWN: u32 = WM_APP + 2;
const WM_TRAY_NOTIFY: u32 = WM_APP + 3;
const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const TRAY_ICON_ID: u32 = 1;

pub const IDM_OPEN_FOCUS: u32 = 1001;
pub const IDM_NEW_TAB: u32 = 1002;
pub const IDM_QUIT_HARBOR: u32 = 1003;
pub const IDM_CHECK_UPDATES: u32 = 1004;
pub const IDM_SWITCH_STABLE: u32 = 1005;
pub const IDM_SWITCH_NIGHTLY: u32 = 1006;

/// High-level actions triggered by tray interactions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayAction {
    OpenOrFocus,
    NewTab,
    CheckForUpdates,
    SelectStable,
    SelectNightly,
    Quit,
}

impl TrayAction {
    pub fn from_menu_id(id: u32) -> Option<Self> {
        match id {
            IDM_OPEN_FOCUS => Some(Self::OpenOrFocus),
            IDM_NEW_TAB => Some(Self::NewTab),
            IDM_CHECK_UPDATES => Some(Self::CheckForUpdates),
            IDM_SWITCH_STABLE => Some(Self::SelectStable),
            IDM_SWITCH_NIGHTLY => Some(Self::SelectNightly),
            IDM_QUIT_HARBOR => Some(Self::Quit),
            _ => None,
        }
    }
}

fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

const CHANNEL_STABLE: u8 = 1;
const CHANNEL_NIGHTLY: u8 = 2;

const PREFERRED_APP_MODE_ALLOW_DARK: i32 = 1;
const UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE: usize = 135;
const UXTHEME_ORDINAL_FLUSH_MENU_THEMES: usize = 136;

type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
type FlushMenuThemesFn = unsafe extern "system" fn();

#[derive(Clone, Copy)]
struct UxThemeFns {
    set_preferred_app_mode: Option<SetPreferredAppModeFn>,
    flush_menu_themes: Option<FlushMenuThemesFn>,
}

fn encode_channel(channel: UpdateChannelDto) -> u8 {
    match channel {
        UpdateChannelDto::Stable => CHANNEL_STABLE,
        UpdateChannelDto::Nightly => CHANNEL_NIGHTLY,
    }
}

fn decode_channel(raw: u8) -> UpdateChannelDto {
    match raw {
        CHANNEL_NIGHTLY => UpdateChannelDto::Nightly,
        _ => UpdateChannelDto::Stable,
    }
}

/// Formats the read-only header label displayed at the top of the system tray context menu.
pub fn format_tray_header(
    tooltip: &str,
    version: &str,
    build_channel: Option<UpdateChannelDto>,
) -> String {
    match build_channel {
        Some(UpdateChannelDto::Stable) => format!("{tooltip} v{version} (Stable)"),
        Some(UpdateChannelDto::Nightly) => format!("{tooltip} v{version} (Nightly)"),
        None => format!("{tooltip} v{version}"),
    }
}

/// Enables Per-Monitor V2 DPI awareness for the `harbor-server` process.
///
/// Harmlessly ignores errors when an embedded application manifest has already locked
/// the process DPI awareness context.
pub fn enable_process_dpi_awareness() {
    // SAFETY: Standard Win32 DPI awareness API; safe to invoke with the constant V2 context.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn uxtheme_fns() -> UxThemeFns {
    static FNS: OnceLock<UxThemeFns> = OnceLock::new();
    *FNS.get_or_init(|| {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
            fn LoadLibraryW(lib_file_name: *const u16) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *mut c_void;
        }
        let lib_name = to_wide_null("uxtheme.dll");
        // SAFETY: Loading system `uxtheme.dll` and resolving documented-by-convention dark-mode
        // ordinals 135/136. Missing module or ordinals degrade silently to default theme.
        unsafe {
            let mut module = GetModuleHandleW(lib_name.as_ptr());
            if module.is_null() {
                module = LoadLibraryW(lib_name.as_ptr());
            }
            if module.is_null() {
                return UxThemeFns {
                    set_preferred_app_mode: None,
                    flush_menu_themes: None,
                };
            }
            let set_ptr =
                GetProcAddress(module, UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE as *const u8);
            let flush_ptr = GetProcAddress(module, UXTHEME_ORDINAL_FLUSH_MENU_THEMES as *const u8);
            UxThemeFns {
                set_preferred_app_mode: (!set_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, SetPreferredAppModeFn>(set_ptr)),
                flush_menu_themes: (!flush_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, FlushMenuThemesFn>(flush_ptr)),
            }
        }
    })
}

fn enable_tray_dark_mode() {
    let fns = uxtheme_fns();
    if let Some(set_mode) = fns.set_preferred_app_mode {
        // SAFETY: `SetPreferredAppMode(AllowDark = 1)` matches Windows 10 1903+ / 11 uxtheme ABI.
        unsafe {
            let _ = set_mode(PREFERRED_APP_MODE_ALLOW_DARK);
        }
    }
    if let Some(flush) = fns.flush_menu_themes {
        // SAFETY: `FlushMenuThemes()` takes no arguments and refreshes cached popup menu themes.
        unsafe {
            flush();
        }
    }
}

fn flush_menu_themes() {
    if let Some(flush) = uxtheme_fns().flush_menu_themes {
        // SAFETY: `FlushMenuThemes()` takes no arguments and refreshes cached popup menu themes.
        unsafe {
            flush();
        }
    }
}

fn is_immersive_color_set_change(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    const MAX_LEN: usize = 64;
    let ptr = lparam.0 as *const u16;
    let mut len = 0usize;
    // SAFETY: `WM_SETTINGCHANGE` delivers a NUL-terminated UTF-16 setting name in `lparam`.
    // Reading stops at NUL or `MAX_LEN` to avoid unbounded scans.
    unsafe {
        while len < MAX_LEN && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        String::from_utf16_lossy(slice).eq_ignore_ascii_case("ImmersiveColorSet")
    }
}

fn current_hinstance() -> windows::Win32::Foundation::HINSTANCE {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    }
    // SAFETY: Passing null returns the current module's HINSTANCE.
    let ptr = unsafe { GetModuleHandleW(std::ptr::null()) };
    windows::Win32::Foundation::HINSTANCE(ptr)
}

fn load_tray_icon(hinstance: windows::Win32::Foundation::HINSTANCE, dpi: Option<u32>) -> HICON {
    // Resource ID 1 is embedded by `build.rs` via `winresource` (`MAKEINTRESOURCEW(1)`).
    #[allow(clippy::manual_dangling_ptr)]
    let icon_id = PCWSTR(1usize as *const u16);
    // SAFETY: `MAKEINTRESOURCEW(1)` is a valid Win32 integer resource identifier.
    // Icons loaded with `LR_SHARED` are owned by Windows and must not be destroyed.
    unsafe {
        let resolved_dpi = dpi.unwrap_or_else(|| GetDpiForSystem());
        let effective_dpi = if resolved_dpi == 0 { 96 } else { resolved_dpi };
        let cx = GetSystemMetricsForDpi(SM_CXSMICON, effective_dpi);
        let cy = GetSystemMetricsForDpi(SM_CYSMICON, effective_dpi);
        let width = if cx > 0 { cx } else { 16 };
        let height = if cy > 0 { cy } else { 16 };
        if let Ok(handle) = LoadImageW(
            Some(hinstance),
            icon_id,
            IMAGE_ICON,
            width,
            height,
            LR_SHARED,
        ) {
            return HICON(handle.0);
        }
        LoadIconW(Some(hinstance), icon_id)
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

fn build_notify_icon_data(hwnd: HWND, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: icon,
        ..Default::default()
    };
    copy_utf16_truncated(&mut nid.szTip, tooltip);
    nid
}

fn copy_utf16_truncated(dst: &mut [u16], text: &str) {
    let limit = dst.len().saturating_sub(1);
    let mut len = 0;
    for unit in text.encode_utf16() {
        if len >= limit {
            break;
        }
        dst[len] = unit;
        len += 1;
    }
    if len < dst.len() {
        dst[len] = 0;
    }
}

/// Builds the redesigned tray popup menu (read-only header, primary actions, `Updates` submenu, quit).
///
/// # Safety
/// Must be called on a thread with an active Win32 message/GUI state. The caller owns the
/// returned `HMENU` and must destroy it with `DestroyMenu` (which also destroys attached submenus).
unsafe fn build_tray_popup_menu(
    header_label: &str,
    active_channel: UpdateChannelDto,
) -> windows::core::Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        let header_w = to_wide_null(header_label);
        let open_w = to_wide_null("Open / Focus Window");
        let new_tab_w = to_wide_null("New Tab");
        let updates_w = to_wide_null("Updates");
        let check_updates_w = to_wide_null("Check for Updates...");
        let stable_w = to_wide_null("Stable");
        let nightly_w = to_wide_null("Nightly");
        let quit_w = to_wide_null("Quit Harbor");

        let _ = AppendMenuW(
            menu,
            MF_STRING | MF_GRAYED | MF_DISABLED,
            0,
            PCWSTR(header_w.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_OPEN_FOCUS as usize,
            PCWSTR(open_w.as_ptr()),
        );
        let _ = SetMenuDefaultItem(menu, IDM_OPEN_FOCUS, 0);
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_NEW_TAB as usize,
            PCWSTR(new_tab_w.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let updates_menu = match CreatePopupMenu() {
            Ok(sub) => sub,
            Err(err) => {
                let _ = DestroyMenu(menu);
                return Err(err);
            }
        };
        let _ = AppendMenuW(
            updates_menu,
            MF_STRING,
            IDM_CHECK_UPDATES as usize,
            PCWSTR(check_updates_w.as_ptr()),
        );
        let _ = AppendMenuW(updates_menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            updates_menu,
            MF_STRING,
            IDM_SWITCH_STABLE as usize,
            PCWSTR(stable_w.as_ptr()),
        );
        let _ = AppendMenuW(
            updates_menu,
            MF_STRING,
            IDM_SWITCH_NIGHTLY as usize,
            PCWSTR(nightly_w.as_ptr()),
        );
        let active_id = match active_channel {
            UpdateChannelDto::Stable => IDM_SWITCH_STABLE,
            UpdateChannelDto::Nightly => IDM_SWITCH_NIGHTLY,
        };
        let _ = CheckMenuRadioItem(
            updates_menu,
            IDM_SWITCH_STABLE,
            IDM_SWITCH_NIGHTLY,
            active_id,
            MF_BYCOMMAND.0,
        );

        if let Err(err) = AppendMenuW(
            menu,
            MF_POPUP,
            updates_menu.0 as usize,
            PCWSTR(updates_w.as_ptr()),
        ) {
            let _ = DestroyMenu(updates_menu);
            let _ = DestroyMenu(menu);
            return Err(err);
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_QUIT_HARBOR as usize,
            PCWSTR(quit_w.as_ptr()),
        );
        Ok(menu)
    }
}

struct TrayWindowState {
    control_tx: mpsc::Sender<ServerControl>,
    taskbar_created_msg: u32,
    icon: HICON,
    tooltip: String,
    header_label: String,
    active_channel: Arc<AtomicU8>,
    icon_registered: bool,
    notifications: Arc<Mutex<VecDeque<TrayNotification>>>,
    last_notified_session: Option<SessionIdDto>,
}

impl TrayWindowState {
    fn ensure_icon_registered(&mut self, hwnd: HWND) {
        let nid = build_notify_icon_data(hwnd, self.icon, &self.tooltip);
        // Delete any stale entry first so `TaskbarCreated` never duplicates the icon.
        // SAFETY: `nid` is fully initialized with valid `hwnd` and `cbSize`.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            self.icon_registered = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
    }

    fn show_pending_notifications(&mut self, hwnd: HWND) {
        let pending = {
            let mut guard = self
                .notifications
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            guard.drain(..).collect::<Vec<_>>()
        };
        if pending.is_empty() || !self.icon_registered {
            return;
        }
        // Windows displays one balloon at a time; present the latest in the batch and remember its session.
        if let Some(notif) = pending.into_iter().last() {
            let mut nid = build_notify_icon_data(hwnd, self.icon, &self.tooltip);
            nid.uFlags |= NIF_INFO;
            nid.dwInfoFlags = NIIF_INFO;
            copy_utf16_truncated(&mut nid.szInfoTitle, &notif.title);
            copy_utf16_truncated(&mut nid.szInfo, &notif.body);
            self.last_notified_session = Some(notif.session_id);
            // SAFETY: `nid` is fully initialized with valid `hwnd`, `cbSize`, and NUL-terminated UTF-16 buffers.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    fn remove_icon(&mut self, hwnd: HWND) {
        if self.icon_registered {
            let nid = build_notify_icon_data(hwnd, self.icon, &self.tooltip);
            // SAFETY: `nid` matches the icon registered for `hwnd`.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.icon_registered = false;
        }
    }

    fn dispatch(&self, action: TrayAction) {
        let msg = match action {
            TrayAction::OpenOrFocus => ServerControl::TrayOpenOrFocus,
            TrayAction::NewTab => ServerControl::TrayNewTab,
            TrayAction::CheckForUpdates => ServerControl::TrayCheckForUpdates,
            TrayAction::SelectStable => {
                ServerControl::TraySelectChannel(harbor_ipc::protocol::UpdateChannelDto::Stable)
            }
            TrayAction::SelectNightly => {
                ServerControl::TraySelectChannel(harbor_ipc::protocol::UpdateChannelDto::Nightly)
            }
            TrayAction::Quit => ServerControl::TrayQuit,
        };
        let _ = self.control_tx.send(msg);
    }

    fn show_context_menu(&self, hwnd: HWND) {
        let active_channel = decode_channel(self.active_channel.load(Ordering::Acquire));
        // SAFETY: Standard Win32 popup menu sequence on the tray thread owning `hwnd`.
        unsafe {
            let Ok(menu) = build_tray_popup_menu(&self.header_label, active_channel) else {
                return;
            };

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            if cmd.as_bool()
                && let Some(action) = TrayAction::from_menu_id(cmd.0 as u32)
            {
                self.dispatch(action);
            }
        }
    }

    fn reload_icon_for_dpi(&mut self, hwnd: HWND, dpi: u32) {
        self.icon = load_tray_icon(current_hinstance(), Some(dpi));
        if self.icon_registered {
            let nid = build_notify_icon_data(hwnd, self.icon, &self.tooltip);
            // SAFETY: `nid` matches the icon registered for `hwnd` with the updated DPI-scaled `HICON`.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
        let createstruct = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, createstruct.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayWindowState;

    if !ptr.is_null() {
        // SAFETY: `ptr` points to boxed `TrayWindowState` valid until `WM_DESTROY`.
        let state = unsafe { &mut *ptr };
        if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
            state.ensure_icon_registered(hwnd);
            return LRESULT(0);
        }

        match msg {
            WM_TRAY_CALLBACK => {
                let mouse_msg = (lparam.0 as u32) & 0xFFFF;
                match mouse_msg {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        state.dispatch(TrayAction::OpenOrFocus);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        state.show_context_menu(hwnd);
                    }
                    NIN_BALLOONUSERCLICK => {
                        if let Some(session_id) = state.last_notified_session.take() {
                            let _ = state
                                .control_tx
                                .send(ServerControl::TrayFocusSession(session_id));
                        } else {
                            state.dispatch(TrayAction::OpenOrFocus);
                        }
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                if is_immersive_color_set_change(lparam) {
                    flush_menu_themes();
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if new_dpi != 0 {
                    state.reload_icon_for_dpi(hwnd, new_dpi);
                }
                return LRESULT(0);
            }
            WM_TRAY_NOTIFY => {
                state.show_pending_notifications(hwnd);
                return LRESULT(0);
            }
            WM_TRAY_SHUTDOWN => {
                state.remove_icon(hwnd);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                state.remove_icon(hwnd);
                state.dispatch(TrayAction::Quit);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_QUERYENDSESSION => {
                return LRESULT(1);
            }
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    state.remove_icon(hwnd);
                    state.dispatch(TrayAction::Quit);
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                state.remove_icon(hwnd);
                unsafe {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Owned handle for the background Windows system tray UI thread.
pub struct TrayHandle {
    hwnd_raw: isize,
    shutting_down: Arc<AtomicBool>,
    active_channel: Arc<AtomicU8>,
    notifications: Arc<Mutex<VecDeque<TrayNotification>>>,
    join_handle: Option<JoinHandle<()>>,
}

impl TrayHandle {
    /// Starts the hidden top-level tray window and registers the notification area icon.
    pub fn start(
        control_tx: mpsc::Sender<ServerControl>,
        tooltip: impl Into<String>,
        header_label: impl Into<String>,
        initial_channel: UpdateChannelDto,
    ) -> anyhow::Result<Self> {
        let tooltip = tooltip.into();
        let header_label = header_label.into();
        let (ready_tx, ready_rx) = mpsc::channel::<anyhow::Result<isize>>();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let thread_shutting_down = Arc::clone(&shutting_down);
        let active_channel = Arc::new(AtomicU8::new(encode_channel(initial_channel)));
        let thread_active_channel = Arc::clone(&active_channel);
        let notifications = Arc::new(Mutex::new(VecDeque::new()));
        let thread_notifications = Arc::clone(&notifications);

        let join_handle = thread::Builder::new()
            .name("harbor-server-tray".into())
            .spawn(move || {
                run_tray_thread(
                    control_tx,
                    tooltip,
                    header_label,
                    thread_active_channel,
                    thread_shutting_down,
                    thread_notifications,
                    ready_tx,
                );
            })?;

        let hwnd_raw = ready_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("tray thread exited before initialization"))??;

        Ok(Self {
            hwnd_raw,
            shutting_down,
            active_channel,
            notifications,
            join_handle: Some(join_handle),
        })
    }

    /// Updates the currently active update channel reflected by the `Updates` radio checkmark.
    pub fn set_active_channel(&self, channel: UpdateChannelDto) {
        self.active_channel
            .store(encode_channel(channel), Ordering::Release);
    }

    /// Queues a `Shell_NotifyIconW` (`NIF_INFO`) balloon notification for the tray thread.
    pub fn show_notification(&self, notification: TrayNotification) {
        if self.shutting_down.load(Ordering::Acquire) || self.hwnd_raw == 0 {
            return;
        }
        {
            let mut guard = self
                .notifications
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if guard.len() >= 16 {
                guard.pop_front();
            }
            guard.push_back(notification);
        }
        let hwnd = HWND(self.hwnd_raw as *mut c_void);
        // SAFETY: Posting `WM_TRAY_NOTIFY` wakes the tray thread to call `Shell_NotifyIconW(NIM_MODIFY, ...)`.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_TRAY_NOTIFY, WPARAM(0), LPARAM(0));
        }
    }

    /// Removes the tray icon (`NIM_DELETE`), closes the hidden window, and joins the thread.
    pub fn shutdown(&mut self) {
        if !self.shutting_down.swap(true, Ordering::AcqRel) && self.hwnd_raw != 0 {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            // SAFETY: Posting `WM_TRAY_SHUTDOWN` wakes the tray thread's `GetMessageW` loop.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_TRAY_SHUTDOWN, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_tray_thread(
    control_tx: mpsc::Sender<ServerControl>,
    tooltip: String,
    header_label: String,
    active_channel: Arc<AtomicU8>,
    shutting_down: Arc<AtomicBool>,
    notifications: Arc<Mutex<VecDeque<TrayNotification>>>,
    ready_tx: mpsc::Sender<anyhow::Result<isize>>,
) {
    // SAFETY: Set thread DPI awareness and dark-mode preference before creating any Win32 window.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    enable_tray_dark_mode();

    let hinstance = current_hinstance();
    let class_name = to_wide_null(&format!(
        "HarborServerTrayWindow_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let wnd_class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `wnd_class` contains valid pointers for the duration of registration.
    let atom = unsafe { RegisterClassExW(&wnd_class) };
    if atom == 0 {
        let _ = ready_tx.send(Err(anyhow::anyhow!(
            "RegisterClassExW failed: {}",
            std::io::Error::last_os_error()
        )));
        return;
    }

    let taskbar_msg_name = to_wide_null("TaskbarCreated");
    // SAFETY: Null-terminated UTF-16 message name.
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(taskbar_msg_name.as_ptr())) };
    let icon = load_tray_icon(hinstance, None);
    let mut state = Box::new(TrayWindowState {
        control_tx,
        taskbar_created_msg,
        icon,
        tooltip,
        header_label,
        active_channel,
        icon_registered: false,
        notifications,
        last_notified_session: None,
    });
    let state_ptr = (&mut *state) as *mut TrayWindowState;

    // Use a hidden top-level `WS_OVERLAPPED` window (never `HWND_MESSAGE`) so Windows
    // delivers broadcast `TaskbarCreated` notifications after Explorer restarts.
    let title = to_wide_null("Harbor Server Tray");
    // SAFETY: `state_ptr` remains valid on this thread until the message loop exits.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(hinstance),
            Some(state_ptr.cast::<c_void>()),
        )
    };

    let Ok(hwnd) = hwnd else {
        let err = std::io::Error::last_os_error();
        unsafe {
            let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(hinstance));
        }
        let _ = ready_tx.send(Err(anyhow::anyhow!("CreateWindowExW failed: {err}")));
        return;
    };

    // Ensure the thread message queue exists before signaling readiness so `PostMessageW` succeeds.
    let mut dummy = MSG::default();
    // SAFETY: Standard queue initialization.
    unsafe {
        let _ = PeekMessageW(&mut dummy, Some(hwnd), 0, 0, PM_NOREMOVE);
    }

    state.ensure_icon_registered(hwnd);
    if shutting_down.load(Ordering::Acquire) {
        state.remove_icon(hwnd);
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(hinstance));
        }
        let _ = ready_tx.send(Ok(0));
        return;
    }

    let _ = ready_tx.send(Ok(hwnd.0 as isize));

    let mut msg = MSG::default();
    // SAFETY: Standard Win32 message pump for `hwnd` on this thread.
    unsafe {
        while windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    state.remove_icon(hwnd);
    unsafe {
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(hinstance));
    }
}

#[cfg(test)]
mod tests;
