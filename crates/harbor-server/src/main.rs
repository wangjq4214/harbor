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
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let options = parse_args(std::env::args().skip(1));
    run_server(options)
}
