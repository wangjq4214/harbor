//! Windows taskbar `ITaskbarList3` progress synchronization for the active pane.

use harbor_terminal::events::ProgressState;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
    TaskbarList,
};

/// Mirrors the active pane's `OSC 9;4` progress state onto the window's taskbar button.
///
/// If taskbar COM initialization fails, updates silently degrade to no-ops.
pub(crate) struct TaskbarProgress {
    list: Option<ITaskbarList3>,
    last_state: ProgressState,
}

impl TaskbarProgress {
    pub(crate) fn new() -> Self {
        let list = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                .ok()
                .and_then(|tb| tb.HrInit().ok().map(|()| tb))
        };
        if list.is_none() {
            tracing::debug!("ITaskbarList3 unavailable; taskbar progress sync disabled");
        }
        Self {
            list,
            last_state: ProgressState::Hidden,
        }
    }

    pub(crate) fn sync(&mut self, hwnd: HWND, state: ProgressState) {
        if self.last_state == state {
            return;
        }
        self.last_state = state;
        let Some(list) = self.list.as_ref() else {
            return;
        };
        let (flags, percent) = match state {
            ProgressState::Hidden => (TBPF_NOPROGRESS, None),
            ProgressState::Normal(pct) => (TBPF_NORMAL, pct),
            ProgressState::Error(pct) => (TBPF_ERROR, pct),
            ProgressState::Indeterminate => (TBPF_INDETERMINATE, None),
            ProgressState::Paused(pct) => (TBPF_PAUSED, pct),
        };
        // SAFETY: `list` is an initialized `ITaskbarList3` on the UI thread owning `hwnd`.
        unsafe {
            let _ = list.SetProgressState(hwnd, flags);
            if let Some(value) = percent {
                let _ = list.SetProgressValue(hwnd, u64::from(value.min(100)), 100);
            }
        }
    }

    pub(crate) fn clear(&mut self, hwnd: HWND) {
        self.sync(hwnd, ProgressState::Hidden);
    }
}
