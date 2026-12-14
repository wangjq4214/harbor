//! GPU-free production-backed live Windows ConPTY trace host for Issue #163 (N12 Kitty graphics).
//!
//! Spawns a real child process over Windows ConPTY attached to `harbor_terminal::Terminal`
//! (the production streaming `harbor-parser`, `KittyGraphicsDecoder`, `ImageStore`,
//! `PlacementModel`, and reply drainer) and records peak/final graphics state and zero-leak checks.

use anyhow::{Context, bail};
use harbor_pty::{PtyEndpoints, ShellCommand};
use harbor_terminal::Terminal;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut timeout_secs = 60u64;
    let mut host_report: Option<PathBuf> = None;
    let mut program = String::new();
    let mut program_args = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--timeout-secs" => {
                timeout_secs = args
                    .next()
                    .context("--timeout-secs needs integer")?
                    .parse()?;
            }
            "--host-report" => {
                host_report = Some(PathBuf::from(
                    args.next().context("--host-report needs path")?,
                ));
            }
            "--" => {
                program = args.next().context("missing PROGRAM after --")?;
                program_args = args.collect();
                break;
            }
            other if !other.starts_with('-') => {
                program = other.to_string();
                program_args = args.collect();
                break;
            }
            other => bail!(
                "unknown flag {other}; usage: kitty_graphics_trace [--timeout-secs N] [--host-report PATH] -- PROGRAM [ARGS...]"
            ),
        }
    }
    if program.is_empty() {
        bail!(
            "missing PROGRAM; usage: kitty_graphics_trace [--timeout-secs N] [--host-report PATH] -- PROGRAM [ARGS...]"
        );
    }

    let command = ShellCommand::new(Some(program), program_args);
    let endpoints = PtyEndpoints::spawn_shell(
        harbor_pty::TerminalSize {
            rows: 40,
            cols: 160,
        },
        &command,
    )?;
    let (tx, wake) = mpsc::channel();
    let mut terminal = Terminal::new_headless(40, 160)
        .start_session_from_endpoints(endpoints, move || tx.send(()).is_ok())?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);

    let mut peak_images = 0usize;
    let mut peak_placements = 0usize;
    let mut leaked_protocol_text = false;

    loop {
        terminal.drain_pty();
        peak_images = peak_images.max(terminal.image_revisions().len());
        let proj = terminal.read_update(Instant::now());
        peak_placements = peak_placements.max(proj.image_placements.len());

        let lines: Vec<String> = (0..terminal.screen().rows())
            .map(|row| terminal.row_text(row))
            .collect();
        for line in &lines {
            if line.contains("a=T,")
                || line.contains("a=q,")
                || line.contains("f=100;")
                || line.contains("ENOTSUP:")
            {
                leaked_protocol_text = true;
            }
        }

        if lines
            .iter()
            .any(|line| line.trim() == "HARBOR_KITTY_GFX_DONE:PASS")
        {
            let final_images = terminal.image_revisions().len();
            let final_placements = terminal.read_update(Instant::now()).image_placements.len();

            if let Some(path) = host_report {
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)?;
                }
                let json = format!(
                    "{{\"peak_images\":{peak_images},\"peak_placements\":{peak_placements},\"final_images\":{final_images},\"final_placements\":{final_placements},\"leaked_protocol_text\":{leaked_protocol_text}}}\n"
                );
                fs::write(path, json.as_bytes())?;
            }

            if leaked_protocol_text {
                bail!("protocol text leaked onto terminal screen");
            }
            if peak_images == 0 || peak_placements == 0 {
                bail!(
                    "expected live graphics state during trace, got peak_images={peak_images}, peak_placements={peak_placements}"
                );
            }
            if final_images != 0 || final_placements != 0 {
                bail!(
                    "expected post-RIS cleanup to zero, got final_images={final_images}, final_placements={final_placements}"
                );
            }
            println!(
                "PASS: production Terminal/Screen Kitty graphics trace completed (peak_images={peak_images}, peak_placements={peak_placements}, final_images={final_images}, final_placements={final_placements})."
            );
            return Ok(());
        }
        if lines
            .iter()
            .any(|line| line.trim() == "HARBOR_KITTY_GFX_DONE:FAIL")
        {
            bail!("child reported HARBOR_KITTY_GFX_DONE:FAIL; inspect the JSON report");
        }

        if terminal.is_session_closed() && terminal.shell_process_exited() {
            let dump = lines
                .into_iter()
                .map(|l| l.trim_end().to_string())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" | ");
            bail!("child exited before completion marker; screen=[{dump}]");
        }

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            bail!("timed out waiting for Kitty graphics trace completion");
        }
        let _ = wake.recv_timeout(rem.min(Duration::from_millis(50)));
    }
}
