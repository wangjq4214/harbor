//! Headless Harbor background daemon owning PTYs, terminal engines, workspaces, and config reload.

pub mod config_watch;
pub mod diagnostics;
mod group_state;
pub mod notification_rate_limit;
mod profile_save;
pub mod runtime;
#[cfg(windows)]
pub mod tray;
pub mod workspace;
#[cfg_attr(not(test), allow(dead_code))]
mod workspace_state;

pub use runtime::{ServerHandle, ServerOptions, run_server, spawn_server_in_process};
