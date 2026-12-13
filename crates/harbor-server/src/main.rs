#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use anyhow::Result;
use harbor_server::{ServerOptions, run_server};

fn parse_args(args: impl Iterator<Item = String>) -> ServerOptions {
    let mut options = ServerOptions::default();
    if std::env::var_os("HARBOR_SERVER_NO_TRAY").is_some() {
        options.enable_tray = false;
    }
    let mut iter = args;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--pipe" => {
                if let Some(pipe) = iter.next() {
                    options.pipe_override = Some(pipe);
                }
            }
            "--no-tray" => {
                options.enable_tray = false;
            }
            _ => {}
        }
    }
    options
}

fn main() -> Result<()> {
    let _log_guard = harbor_server::diagnostics::init_tracing();
    harbor_server::diagnostics::install_panic_hook();

    let options = parse_args(std::env::args().skip(1));
    run_server(options)
}
