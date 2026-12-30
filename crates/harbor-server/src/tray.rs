//! Resident Windows system tray icon and context menu hosted by `harbor-server.exe`.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use harbor_ipc::protocol::SessionIdDto;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, HICON,
    IDI_APPLICATION, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
    SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_ENDSESSION, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCCREATE, WM_NULL, WM_QUERYENDSESSION,
    WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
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
    SwitchToStable,
    SwitchToNightly,
    Quit,
}

impl TrayAction {
    pub fn from_menu_id(id: u32) -> Option<Self> {
        match id {
            IDM_OPEN_FOCUS => Some(Self::OpenOrFocus),
            IDM_NEW_TAB => Some(Self::NewTab),
            IDM_CHECK_UPDATES => Some(Self::CheckForUpdates),
            IDM_SWITCH_STABLE => Some(Self::SwitchToStable),
            IDM_SWITCH_NIGHTLY => Some(Self::SwitchToNightly),
            IDM_QUIT_HARBOR => Some(Self::Quit),
            _ => None,
        }
    }
}

fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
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

fn load_tray_icon(hinstance: windows::Win32::Foundation::HINSTANCE) -> HICON {
    // Resource ID 1 is embedded by `build.rs` via `winresource` (`MAKEINTRESOURCEW(1)`).
    #[allow(clippy::manual_dangling_ptr)]
    let icon_id = PCWSTR(1usize as *const u16);
    // SAFETY: `MAKEINTRESOURCEW(1)` is a valid Win32 integer resource identifier; falls back to `IDI_APPLICATION`.
    unsafe {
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

struct TrayWindowState {
    control_tx: mpsc::Sender<ServerControl>,
    taskbar_created_msg: u32,
    icon: HICON,
    tooltip: String,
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
            TrayAction::SwitchToStable => {
                ServerControl::TraySwitchChannel(harbor_ipc::protocol::UpdateChannelDto::Stable)
            }
            TrayAction::SwitchToNightly => {
                ServerControl::TraySwitchChannel(harbor_ipc::protocol::UpdateChannelDto::Nightly)
            }
            TrayAction::Quit => ServerControl::TrayQuit,
        };
        let _ = self.control_tx.send(msg);
    }

    fn show_context_menu(&self, hwnd: HWND) {
        // SAFETY: Standard Win32 popup menu sequence on the tray thread owning `hwnd`.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let open_label = to_wide_null("Open / Focus Window");
            let new_tab_label = to_wide_null("New Tab");
            let check_updates_label = to_wide_null("Check for Updates...");
            let switch_stable_label = to_wide_null("Switch Channel to Stable");
            let switch_nightly_label = to_wide_null("Switch Channel to Nightly");
            let quit_label = to_wide_null("Quit Harbor");

            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_OPEN_FOCUS as usize,
                PCWSTR(open_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_NEW_TAB as usize,
                PCWSTR(new_tab_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_CHECK_UPDATES as usize,
                PCWSTR(check_updates_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_SWITCH_STABLE as usize,
                PCWSTR(switch_stable_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_SWITCH_NIGHTLY as usize,
                PCWSTR(switch_nightly_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_QUIT_HARBOR as usize,
                PCWSTR(quit_label.as_ptr()),
            );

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
    notifications: Arc<Mutex<VecDeque<TrayNotification>>>,
    join_handle: Option<JoinHandle<()>>,
}

impl TrayHandle {
    /// Starts the hidden top-level tray window and registers the notification area icon.
    pub fn start(
        control_tx: mpsc::Sender<ServerControl>,
        tooltip: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let tooltip = tooltip.into();
        let (ready_tx, ready_rx) = mpsc::channel::<anyhow::Result<isize>>();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let thread_shutting_down = Arc::clone(&shutting_down);
        let notifications = Arc::new(Mutex::new(VecDeque::new()));
        let thread_notifications = Arc::clone(&notifications);

        let join_handle = thread::Builder::new()
            .name("harbor-server-tray".into())
            .spawn(move || {
                run_tray_thread(
                    control_tx,
                    tooltip,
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
            notifications,
            join_handle: Some(join_handle),
        })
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
    shutting_down: Arc<AtomicBool>,
    notifications: Arc<Mutex<VecDeque<TrayNotification>>>,
    ready_tx: mpsc::Sender<anyhow::Result<isize>>,
) {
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
    let icon = load_tray_icon(hinstance);
    let mut state = Box::new(TrayWindowState {
        control_tx,
        taskbar_created_msg,
        icon,
        tooltip,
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
