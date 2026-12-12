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
mod clipboard;
mod configuration_watch;
mod diagnostics;
mod dialog;
mod effects;
mod event;
#[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
mod hot_reload;
mod hyperlink;
mod profile_launch;
mod profile_save;
mod shell;
mod split_launch;
mod tab_coordinator;
mod telemetry;

use anyhow::{Context as _, Result};
use event::AppEvent;
use shell::Shell;
use winit::event_loop::EventLoop;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Creates the event loop and starts the application.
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

    if let Err(error) = run_app() {
        tracing::error!(error = %format_args!("{error:#}"), "fatal startup or runtime error");
        diagnostics::report_fatal("startup", &format!("{error:#}"), &format!("{error:?}"));
        return Err(error);
    }

    Ok(())
}

fn run_app() -> Result<()> {
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .context("create event loop")?;
    let mut shell = Shell::new(event_loop.create_proxy()).context("create application shell")?;
    event_loop.run_app(&mut shell).context("run event loop")?;
    Ok(())
}
