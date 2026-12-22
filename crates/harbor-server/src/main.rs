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
            "--instance" => {
                if let Some(instance) = iter.next() {
                    options.instance_override = Some(instance);
                }
            }
            "--no-tray" => {
                options.enable_tray = false;
            }
            other => {
                if let Some(pipe) = other.strip_prefix("--pipe=") {
                    if !pipe.is_empty() {
                        options.pipe_override = Some(pipe.to_owned());
                    }
                } else if let Some(instance) = other.strip_prefix("--instance=")
                    && !instance.is_empty()
                {
                    options.instance_override = Some(instance.to_owned());
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_supports_instance_pipe_and_no_tray() {
        let args = [
            "--instance",
            "dev-debug-1",
            "--pipe=custom-pipe",
            "--no-tray",
        ]
        .into_iter()
        .map(str::to_owned);
        let opts = parse_args(args);
        assert_eq!(opts.instance_override.as_deref(), Some("dev-debug-1"));
        assert_eq!(opts.pipe_override.as_deref(), Some("custom-pipe"));
        assert!(!opts.enable_tray);

        let eq_args = ["--instance=worktree-a", "--pipe", r"\\.\pipe\p"]
            .into_iter()
            .map(str::to_owned);
        let eq_opts = parse_args(eq_args);
        assert_eq!(eq_opts.instance_override.as_deref(), Some("worktree-a"));
        assert_eq!(eq_opts.pipe_override.as_deref(), Some(r"\\.\pipe\p"));
    }
}
