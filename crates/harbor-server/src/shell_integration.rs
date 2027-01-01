//! Embedded shell integration scripts and atomic owner-only materialization.

mod scripts;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use harbor_config::state_json::write_atomic_state_file_with;

use crate::resume_state::apply_owner_only_dacl;

const SCRIPT_FILES: &[(&str, &str)] = &[
    ("harbor.ps1", scripts::HARBOR_PS1),
    ("harbor.bash", scripts::HARBOR_BASH),
    ("zsh/.zshenv", scripts::ZSH_ENV),
    ("zsh/.zprofile", scripts::ZSH_PROFILE),
    ("zsh/.zshrc", scripts::ZSH_RC),
    ("zsh/.zlogin", scripts::ZSH_LOGIN),
    (
        "fish_xdg/fish/vendor_conf.d/harbor.fish",
        scripts::FISH_CONF,
    ),
];

/// Resolves the Harbor-owned runtime directory for shell integration scripts.
pub(crate) fn resolve_dir(
    config_path: Option<&Path>,
    instance_key: Option<&str>,
) -> Option<PathBuf> {
    config_path
        .and_then(Path::parent)
        .map(|dir| harbor_config::shell_integration_dir_in_dir(dir, instance_key))
        .or_else(|| harbor_config::default_shell_integration_dir(instance_key))
}

/// Idempotently and atomically materializes all built-in shell integration scripts into `dir`.
///
/// Applies an owner-only DACL on Windows (0700/0600 on Unix) and skips rewriting files whose
/// contents already match byte-for-byte.
pub(crate) fn materialize_scripts(dir: &Path) -> Result<PathBuf> {
    let owner_sid = harbor_pty::current_user_sid_string().ok();
    ensure_dir_protected(dir, owner_sid.as_deref())?;

    for &(rel_path, contents) in SCRIPT_FILES {
        let target = dir.join(rel_path);
        if let Some(parent) = target.parent() {
            ensure_dir_protected(parent, owner_sid.as_deref())?;
        }
        if fs::read(&target).is_ok_and(|existing| existing == contents.as_bytes()) {
            continue;
        }
        let sid_ref = owner_sid.clone();
        write_atomic_state_file_with(&target, ".shell-integration-", contents, move |staged| {
            if let Some(sid) = sid_ref.as_deref() {
                apply_owner_only_dacl(staged, sid).map_err(std::io::Error::other)?;
            }
            Ok(())
        })
        .with_context(|| format!("failed to materialize {}", target.display()))?;
    }

    Ok(dir.to_path_buf())
}

fn ensure_dir_protected(dir: &Path, owner_sid: Option<&str>) -> Result<()> {
    let existed = dir.is_dir();
    fs::create_dir_all(dir)
        .with_context(|| format!("failed to create shell integration dir {}", dir.display()))?;
    if !existed && let Some(sid) = owner_sid {
        let _ = apply_owner_only_dacl(dir, sid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materializes_all_scripts_idempotently() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("shell-integration");

        let first = materialize_scripts(&target).unwrap();
        assert_eq!(first, target);
        for &(rel_path, expected) in SCRIPT_FILES {
            let path = target.join(rel_path);
            assert!(path.is_file(), "missing {}", path.display());
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }

        // Second call succeeds without errors or content changes.
        let mtime_before = fs::metadata(target.join("harbor.ps1"))
            .unwrap()
            .modified()
            .unwrap();
        materialize_scripts(&target).unwrap();
        let mtime_after = fs::metadata(target.join("harbor.ps1"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(mtime_before, mtime_after);

        // Stale/modified script is repaired atomically.
        fs::write(target.join("harbor.ps1"), "# stale").unwrap();
        materialize_scripts(&target).unwrap();
        assert_eq!(
            fs::read_to_string(target.join("harbor.ps1")).unwrap(),
            scripts::HARBOR_PS1
        );
    }

    #[cfg(windows)]
    mod pty {
        use super::*;

        #[test]
        #[ignore = "pty: run the matching explicit test recipe"]
        fn real_conpty_pwsh_and_cmd_emit_shell_integration_sequences() {
            use std::io::{Read, Write};
            use std::time::{Duration, Instant};

            let temp = tempfile::tempdir().unwrap();
            let integration_dir =
                materialize_scripts(&temp.path().join("shell-integration")).unwrap();

            // 1. PowerShell emits OSC 9;9 and OSC 133 A/B and preserves LaunchProvenance cleanly.
            let pwsh_cmd = harbor_pty::ShellCommand {
                program: Some("pwsh.exe".to_owned()),
                args: vec!["-NoLogo".to_owned()],
                shell_integration_dir: Some(integration_dir.clone()),
                ..Default::default()
            };
            let endpoints = harbor_pty::PtyEndpoints::spawn_shell(
                harbor_pty::TerminalSize {
                    rows: 24,
                    cols: 120,
                },
                &pwsh_cmd,
            )
            .expect("pwsh ConPTY should start");
            assert_eq!(
                endpoints.launch_provenance().args,
                vec!["-NoLogo".to_owned()],
                "LaunchProvenance must stay free of internal bootstrap args"
            );
            let (mut reader, mut writer, control) = endpoints.into_parts();
            let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
            let reader_thread = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            let mut collected = String::new();
            let deadline = Instant::now() + Duration::from_secs(12);
            while Instant::now() < deadline {
                if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(100)) {
                    collected.push_str(&String::from_utf8_lossy(&chunk));
                    if collected.contains("]9;9;")
                        && collected.contains("]133;A")
                        && collected.contains("]133;B")
                    {
                        break;
                    }
                }
            }
            let _ = writer.write_all(b"exit\r");
            let _ = writer.flush();
            control.shutdown(reader_thread, None);
            assert!(
                collected.contains("]9;9;"),
                "expected OSC 9;9 from pwsh, got: {collected:?}"
            );
            assert!(
                collected.contains("]133;A") && collected.contains("]133;B"),
                "expected OSC 133 A/B from pwsh, got: {collected:?}"
            );

            // 2. cmd.exe emits OSC 9;9 when PROMPT is not customized.
            let cmd_cmd = harbor_pty::ShellCommand {
                program: Some("cmd.exe".to_owned()),
                args: Vec::new(),
                shell_integration_dir: Some(integration_dir),
                ..Default::default()
            };
            let endpoints = harbor_pty::PtyEndpoints::spawn_shell(
                harbor_pty::TerminalSize {
                    rows: 24,
                    cols: 120,
                },
                &cmd_cmd,
            )
            .expect("cmd ConPTY should start");
            let (mut reader, mut writer, control) = endpoints.into_parts();
            let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
            let reader_thread = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            let mut collected = String::new();
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(100)) {
                    collected.push_str(&String::from_utf8_lossy(&chunk));
                    if collected.contains("]9;9;") {
                        break;
                    }
                }
            }
            let _ = writer.write_all(b"exit\r");
            let _ = writer.flush();
            control.shutdown(reader_thread, None);
            assert!(
                collected.contains("]9;9;"),
                "expected OSC 9;9 from cmd.exe, got: {collected:?}"
            );
        }
    }
}
