//! Headless Harbor background daemon owning PTYs, terminal engines, workspaces, and config reload.

mod config_watch;
mod diagnostics;
mod group_state;
mod notification_rate_limit;
mod profile_save;
mod project_recognition;
mod resume_executor;
mod resume_state;
mod runtime;
mod shell_integration;
#[cfg(windows)]
mod tray;
mod updater;
mod workspace;
mod workspace_state;

pub use diagnostics::{init_tracing, install_panic_hook};
pub use runtime::{ServerHandle, ServerOptions, run_server, spawn_server_in_process};
#[cfg(windows)]
pub use tray::enable_process_dpi_awareness as enable_tray_dpi_awareness;
pub use updater::applier::run_apply_update_plan;
