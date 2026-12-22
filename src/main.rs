#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(test)]
#[path = "../tests/support/gpu.rs"]
mod test_gpu;

mod backdrop;
mod chrome;
mod diagnostics;
mod effects;
mod event;
#[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
mod hot_reload;
mod hyperlink;
mod ipc_client;
mod remote_session;
mod shell;
#[cfg(windows)]
mod taskbar;
mod telemetry;
mod window_helpers;
mod window_state;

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

    let endpoint_args = match diagnostics::parse_cli_args(std::env::args_os().skip(1)) {
        Ok(diagnostics::CliAction::ExportDiagnostics { output, endpoint }) => {
            let resolved = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(
                endpoint.instance.as_deref(),
                endpoint.pipe.as_deref(),
            );
            let input =
                diagnostics::DiagnosticBundleInput::headless_for_endpoint(output, &resolved);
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
        Ok(diagnostics::CliAction::QuitServer { endpoint }) => {
            let resolved = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(
                endpoint.instance.as_deref(),
                endpoint.pipe.as_deref(),
            );
            match ipc_client::quit_server(&resolved, std::time::Duration::from_secs(5)) {
                Ok(_) => return Ok(()),
                Err(error) => {
                    eprintln!("harbor --quit-server failed: {error:#}");
                    std::process::exit(1);
                }
            }
        }
        Ok(diagnostics::CliAction::RunApp { endpoint }) => endpoint,
        Err(error) => {
            eprintln!("harbor: {error}");
            std::process::exit(2);
        }
    };

    let _guard = diagnostics::init_tracing();
    diagnostics::install_panic_hook();
    tracing::trace!("starting harbor");

    let endpoint = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(
        endpoint_args.instance.as_deref(),
        endpoint_args.pipe.as_deref(),
    );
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
