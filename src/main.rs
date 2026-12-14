#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(test)]
#[path = "../tests/support/gpu.rs"]
mod test_gpu;

#[cfg(all(test, windows))]
#[path = "../tests/support/launch_probe.rs"]
mod test_launch_probe;

mod backdrop;
mod chrome;
#[allow(dead_code)]
mod clipboard;
#[allow(dead_code)]
mod configuration_watch;
mod diagnostics;
#[allow(dead_code)]
mod dialog;
mod effects;
mod event;
#[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
mod hot_reload;
mod hyperlink;
mod ipc_client;
#[allow(dead_code)]
mod profile_launch;
#[allow(dead_code)]
mod profile_save;
mod remote_session;
mod shell;
#[allow(dead_code)]
mod split_launch;
#[allow(dead_code)]
mod tab_coordinator;
mod telemetry;
mod window_helpers;

use anyhow::{Context as _, Result};
use event::AppEvent;
use harbor_ipc::endpoint::PipeEndpoint;
use ipc_client::{ConnectOutcome, PendingIpcConnection};
use shell::Shell;
use winit::event_loop::EventLoop;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Creates the event loop and starts the thin frontend client.
fn main() -> Result<()> {
    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();

    match diagnostics::parse_cli_args(std::env::args_os().skip(1)) {
        Ok(diagnostics::CliAction::ExportDiagnostics { output }) => {
            let input = diagnostics::DiagnosticBundleInput::headless(output);
            match diagnostics::export_diagnostic_bundle(&input) {
                Ok(bundle_dir) => {
                    println!("{}", bundle_dir.display());
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("harbor --diagnostics failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        Ok(diagnostics::CliAction::RunApp) => {}
        Err(error) => {
            eprintln!("harbor: {error}");
            std::process::exit(2);
        }
    }

    let _guard = diagnostics::init_tracing();
    diagnostics::install_panic_hook();
    tracing::trace!("starting harbor");

    let endpoint = harbor_ipc::endpoint::resolve_pipe_name();
    let pending = match ipc_client::connect_or_start_server(&endpoint) {
        Ok(ConnectOutcome::FocusedExisting) => {
            tracing::info!("focused existing attached harbor window");
            return Ok(());
        }
        Ok(ConnectOutcome::Connected(pending)) => *pending,
        Err(error) => {
            tracing::error!(error = %format_args!("{error:#}"), "failed to connect to harbor-server");
            diagnostics::report_fatal("startup", &format!("{error:#}"), &format!("{error:?}"));
            return Err(error);
        }
    };

    if let Err(error) = run_app(pending, endpoint) {
        tracing::error!(error = %format_args!("{error:#}"), "fatal startup or runtime error");
        diagnostics::report_fatal("startup", &format!("{error:#}"), &format!("{error:?}"));
        return Err(error);
    }

    Ok(())
}

fn run_app(pending: PendingIpcConnection, endpoint: PipeEndpoint) -> Result<()> {
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .context("create event loop")?;
    let mut shell = Shell::new(event_loop.create_proxy(), pending, endpoint)
        .context("create application shell")?;
    event_loop.run_app(&mut shell).context("run event loop")?;
    Ok(())
}
