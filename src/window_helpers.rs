//! Live frontend window/action helpers shared by `Shell` and `RemoteSessionCoordinator`.

use harbor_widget::effects::ControlFlowEffect;
use winit::window::Window;

pub(crate) fn format_window_title(title: &str) -> String {
    format!("{title} — Harbor")
}

/// Application-visible result of draining one FIFO tab action batch.
#[derive(Debug, Default)]
pub(crate) struct TabDrainOutcome {
    pub(crate) wait: Option<ControlFlowEffect>,
    pub(crate) close_window: bool,
}

/// One step in the Host's drained FIFO. This is admission policy, not an effect bus:
/// the Shell still executes commands and owns all native focus/window/clipboard effects.
pub(crate) enum AppActionAdmission {
    Execute {
        request: harbor_app::command::AppCommandRequest,
        clear_palette_focus: bool,
        profile: Option<harbor_app::profiles::ProfileLaunchIntent>,
    },
    Rejected {
        request: harbor_app::command::AppCommandRequest,
        reason: &'static str,
        restore_terminal_focus: bool,
    },
}

pub(crate) fn logical_window_width(window: &Window) -> f64 {
    logical_width_from_physical(window.inner_size().width, window.scale_factor())
}

pub(crate) fn logical_width_from_physical(width: u32, scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        f64::from(width) / scale
    } else {
        0.0
    }
}
