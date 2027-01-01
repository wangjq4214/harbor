#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use anyhow::{Context as _, Result};
use harbor_server::{ServerOptions, run_server};

fn parse_non_empty_value(flag: &str, value: Option<String>) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("{flag} requires a value"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    Ok(trimmed.to_owned())
}

fn extract_daemonize_args(args: impl Iterator<Item = String>) -> Option<Vec<String>> {
    let mut daemonize = false;
    let mut forwarded = Vec::new();
    for arg in args {
        if arg == "--daemonize" {
            daemonize = true;
        } else {
            forwarded.push(arg);
        }
    }
    daemonize.then_some(forwarded)
}

fn spawn_daemonized_self(forwarded_args: &[String]) -> Result<()> {
    let current_exe = std::env::current_exe().context("resolve current harbor-server.exe path")?;
    let mut cmd = std::process::Command::new(&current_exe);
    cmd.args(forwarded_args);
    #[cfg(windows)]
    {
        harbor_ipc::process::spawn_detached_with_breakaway_fallback(&mut cmd)
            .with_context(|| format!("spawn detached {}", current_exe.display()))?;
    }
    #[cfg(not(windows))]
    {
        use std::process::Stdio;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()
            .with_context(|| format!("spawn detached {}", current_exe.display()))?;
    }
    Ok(())
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<ServerOptions, String> {
    let mut options = ServerOptions::default();
    let mut iter = args;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--pipe" => {
                options.pipe_override = Some(parse_non_empty_value("--pipe", iter.next())?);
            }
            "--instance" => {
                options.instance_override = Some(parse_non_empty_value("--instance", iter.next())?);
            }
            "--no-tray" => {
                options.enable_tray = false;
            }
            other => {
                if let Some(pipe) = other.strip_prefix("--pipe=") {
                    options.pipe_override =
                        Some(parse_non_empty_value("--pipe", Some(pipe.to_owned()))?);
                } else if let Some(instance) = other.strip_prefix("--instance=") {
                    options.instance_override = Some(parse_non_empty_value(
                        "--instance",
                        Some(instance.to_owned()),
                    )?);
                } else {
                    return Err(format!("unknown argument: {other}"));
                }
            }
        }
    }
    Ok(options)
}

fn main() -> Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, plan_path] = raw_args.as_slice()
        && flag == "--apply-update"
    {
        if let Err(err) = harbor_server::run_apply_update_plan(std::path::Path::new(plan_path)) {
            eprintln!("harbor-server --apply-update failed: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(forwarded_args) = extract_daemonize_args(raw_args.iter().cloned()) {
        if let Err(error) = parse_args(forwarded_args.iter().cloned()) {
            eprintln!("harbor-server: {error}");
            std::process::exit(2);
        }
        return spawn_daemonized_self(&forwarded_args);
    }

    #[cfg(windows)]
    harbor_server::enable_tray_dpi_awareness();

    let _log_guard = harbor_server::init_tracing();
    harbor_server::install_panic_hook();

    let options = match parse_args(raw_args.into_iter()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("harbor-server: {error}");
            std::process::exit(2);
        }
    };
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
        let opts = parse_args(args).expect("parse valid args");
        assert_eq!(opts.instance_override.as_deref(), Some("dev-debug-1"));
        assert_eq!(opts.pipe_override.as_deref(), Some("custom-pipe"));
        assert!(!opts.enable_tray);

        let eq_args = ["--instance=worktree-a", "--pipe", r"\\.\pipe\p"]
            .into_iter()
            .map(str::to_owned);
        let eq_opts = parse_args(eq_args).expect("parse eq args");
        assert_eq!(eq_opts.instance_override.as_deref(), Some("worktree-a"));
        assert_eq!(eq_opts.pipe_override.as_deref(), Some(r"\\.\pipe\p"));

        assert!(parse_args(["--pipe"].into_iter().map(str::to_owned)).is_err());
        assert!(parse_args(["--pipe="].into_iter().map(str::to_owned)).is_err());
        assert!(parse_args(["--instance"].into_iter().map(str::to_owned)).is_err());
        assert!(parse_args(["--instance=  "].into_iter().map(str::to_owned)).is_err());
        assert!(parse_args(["--unknown"].into_iter().map(str::to_owned)).is_err());
    }

    #[test]
    fn extract_daemonize_args_strips_flag_and_preserves_other_args() {
        assert_eq!(
            extract_daemonize_args(["--pipe", "p", "--no-tray"].into_iter().map(str::to_owned)),
            None
        );

        let forwarded = extract_daemonize_args(
            [
                "--daemonize",
                "--instance",
                "dev-1",
                "--daemonize",
                "--pipe=custom",
                "--no-tray",
            ]
            .into_iter()
            .map(str::to_owned),
        )
        .expect("should detect --daemonize");
        assert_eq!(
            forwarded,
            vec!["--instance", "dev-1", "--pipe=custom", "--no-tray"]
        );
        let opts = parse_args(forwarded.into_iter()).expect("forwarded args valid");
        assert_eq!(opts.instance_override.as_deref(), Some("dev-1"));
        assert_eq!(opts.pipe_override.as_deref(), Some("custom"));
        assert!(!opts.enable_tray);

        let unknown =
            extract_daemonize_args(["--daemonize", "--bogus"].into_iter().map(str::to_owned))
                .expect("should detect --daemonize with unknown arg");
        assert!(parse_args(unknown.into_iter()).is_err());
    }
}
