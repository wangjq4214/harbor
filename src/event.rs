//! Cross-thread wake events for the winit event loop.
//!
//! Frame scheduling policy lives in `harbor_widget::scheduler`.

/// Events posted back to the winit event loop from background workers.
#[derive(Debug)]
pub(crate) enum AppEvent {
    /// Message pushed by `harbor-server` over the local Named Pipe.
    ServerMessage(Box<harbor_ipc::protocol::ServerMessage>),
    /// Unexpected IPC disconnection from `harbor-server`.
    ServerDisconnected(String),
    /// Device-level work; not terminal invalidation or a redraw.
    GpuWake,
    /// Background diagnostic bundle export finished on a worker thread.
    DiagnosticsExported(Result<std::path::PathBuf, String>),
    /// Windows accessibility or theme preference changed (`WM_SETTINGCHANGE`).
    SystemAppearanceChanged,
    /// Opaque adapter work transported to the owning main-window Host.
    #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
    WidgetHostWork(harbor_widget::winit::WidgetHmrWork),
}

impl From<harbor_widget::winit::GpuWakeEvent> for AppEvent {
    fn from(_: harbor_widget::winit::GpuWakeEvent) -> Self {
        Self::GpuWake
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_wake_converts_to_app_event() {
        assert!(matches!(
            AppEvent::from(harbor_widget::winit::GpuWakeEvent),
            AppEvent::GpuWake
        ));
    }
}
