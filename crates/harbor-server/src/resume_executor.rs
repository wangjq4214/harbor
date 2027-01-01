//! Safe interactive PowerShell 7.3+ executor for verified OSC 7577 resume records.
use std::path::{Path, PathBuf};

use anyhow::{Result, bail, ensure};
use harbor_pty::{ExecutablePolicy, ShellCommand};

use crate::resume_state::PersistedResumeRecord;

/// Resolves the working directory for a resume record per OSC 7577 v0.6 precedence:
/// 1. `report_cwd` — if present and missing/inaccessible, MUST abort (never fall back).
/// 2. `os_cwd` — captured from the owning process at report acceptance time.
/// 3. `fallback_dir` — Harbor's default launch directory.
pub fn resolve_resume_cwd(record: &PersistedResumeRecord, fallback_dir: &Path) -> Result<PathBuf> {
    if let Some(ref reported) = record.report_cwd {
        let dir = PathBuf::from(reported);
        if !dir.is_dir() {
            bail!("reported resume working directory is unavailable: {reported}");
        }
        return Ok(dir);
    }
    if let Some(ref os_cwd) = record.os_cwd {
        let dir = PathBuf::from(os_cwd);
        if dir.is_dir() {
            return Ok(dir);
        }
    }
    ensure!(
        fallback_dir.is_dir(),
        "default resume launch directory is unavailable"
    );
    Ok(fallback_dir.to_path_buf())
}

/// Builds an interactive `pwsh` 7.3+ `ShellCommand` executing `record.argv` verbatim
/// with `$PSNativeCommandArgumentPassing = 'Standard'`, zero shell interpolation, and
/// refusing `.cmd`/`.bat` shims that cannot preserve `argv`.
pub fn build_resume_shell_command(
    record: &PersistedResumeRecord,
    fallback_dir: &Path,
) -> Result<ShellCommand> {
    ensure!(
        !record.argv.is_empty() && !record.argv[0].is_empty(),
        "resume record has empty argv"
    );
    let cwd = resolve_resume_cwd(record, fallback_dir)?;
    let cwd_text = cwd
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("resume working directory is not valid UTF-8"))?;

    let program = &record.argv[0];
    let args = &record.argv[1..];
    let script = build_pwsh_resume_script(cwd_text, program, args);

    Ok(ShellCommand {
        executable_policy: ExecutablePolicy::Strict,
        program: Some("pwsh.exe".to_owned()),
        args: vec![
            "-NoLogo".to_owned(),
            "-NoExit".to_owned(),
            "-Command".to_owned(),
            script,
        ],
        environment: Default::default(),
        directory: Some(cwd),
        inject_osc7577_token: false, // caller sets policy-gated token flag
        pane_id: None,
        shell_integration_dir: None,
    })
}

/// Generates the PowerShell 7.3+ script using strictly single-quoted literal strings.
pub(crate) fn build_pwsh_resume_script(cwd: &str, program: &str, args: &[String]) -> String {
    let quoted_cwd = pwsh_quote(cwd);
    let quoted_program = pwsh_quote(program);
    let quoted_args = args
        .iter()
        .map(|arg| pwsh_quote(arg))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "$ErrorActionPreference='Stop'; \
         if ($PSVersionTable.PSVersion -lt [version]'7.3') {{ throw 'OSC 7577 resume requires PowerShell 7.3+' }}; \
         $PSNativeCommandArgumentPassing='Standard'; \
         Set-Location -LiteralPath {quoted_cwd}; \
         $p=Get-Command -Name {quoted_program} -CommandType Application,ExternalScript -ErrorAction Stop | Select-Object -First 1; \
         if ($p.Extension -in @('.cmd','.bat')) {{ throw 'Refusing batch shim (.cmd/.bat): cannot preserve argv verbatim' }}; \
         $a=@({quoted_args}); \
         $ErrorActionPreference='Continue'; \
         & $p @a"
    )
}

fn pwsh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Returns `true` when `command.program` targets a non-local launcher (`ssh` or `wsl`).
pub(crate) fn is_non_local_launcher(program: Option<&str>) -> bool {
    let Some(program) = program else {
        return false;
    };
    let basename = program
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(program);
    matches!(
        basename.to_ascii_lowercase().as_str(),
        "ssh" | "ssh.exe" | "wsl" | "wsl.exe"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resume_state::ResumeRecordStatus;

    fn sample_record(
        argv: Vec<String>,
        report_cwd: Option<String>,
        os_cwd: Option<String>,
    ) -> PersistedResumeRecord {
        PersistedResumeRecord {
            id: 1,
            session_id: 1,
            pid: 42,
            parent_pid: None,
            process_start_time_100ns: 1,
            report_time: 1,
            argv,
            report_cwd,
            os_cwd,
            exited_at_unix_ms: None,
            status: ResumeRecordStatus::Pending,
        }
    }

    #[test]
    fn cwd_precedence_aborts_on_missing_report_cwd_and_falls_back_otherwise() {
        let fallback = tempfile::tempdir().expect("fallback");
        let os_dir = tempfile::tempdir().expect("os_dir");
        let report_dir = tempfile::tempdir().expect("report_dir");

        let rec = sample_record(
            vec!["pi".into()],
            Some(report_dir.path().to_string_lossy().into_owned()),
            Some(os_dir.path().to_string_lossy().into_owned()),
        );
        assert_eq!(
            resolve_resume_cwd(&rec, fallback.path()).unwrap(),
            report_dir.path()
        );

        let missing = report_dir.path().join("does-not-exist");
        let rec_missing = sample_record(
            vec!["pi".into()],
            Some(missing.to_string_lossy().into_owned()),
            Some(os_dir.path().to_string_lossy().into_owned()),
        );
        assert!(resolve_resume_cwd(&rec_missing, fallback.path()).is_err());

        let rec_os = sample_record(
            vec!["pi".into()],
            None,
            Some(os_dir.path().to_string_lossy().into_owned()),
        );
        assert_eq!(
            resolve_resume_cwd(&rec_os, fallback.path()).unwrap(),
            os_dir.path()
        );

        let rec_fallback = sample_record(vec!["pi".into()], None, None);
        assert_eq!(
            resolve_resume_cwd(&rec_fallback, fallback.path()).unwrap(),
            fallback.path()
        );
    }

    #[test]
    fn script_uses_single_quotes_standard_passing_and_refuses_batch_shims() {
        let script = build_pwsh_resume_script(
            r"C:\my'dir",
            "pi",
            &[
                "$(Write-Host pwn); echo hi".into(),
                "it's".into(),
                "".into(),
            ],
        );
        assert!(script.contains("$PSNativeCommandArgumentPassing='Standard'"));
        assert!(script.contains("Get-Command -Name 'pi' -CommandType Application,ExternalScript"));
        assert!(script.contains("'.cmd','.bat'"));
        assert!(script.contains("Set-Location -LiteralPath 'C:\\my''dir'"));
        assert!(script.contains("'$(Write-Host pwn); echo hi','it''s',''"));
    }

    #[test]
    fn detects_non_local_launchers() {
        assert!(is_non_local_launcher(Some("ssh")));
        assert!(is_non_local_launcher(Some(
            r"C:\Windows\System32\OpenSSH\ssh.exe"
        )));
        assert!(is_non_local_launcher(Some("WSL.EXE")));
        assert!(!is_non_local_launcher(Some("pwsh.exe")));
        assert!(!is_non_local_launcher(None));
    }

    #[cfg(windows)]
    #[test]
    fn pwsh_executor_preserves_verbatim_metacharacters_and_refuses_cmd_shim() {
        use std::process::Command;

        let dir = tempfile::tempdir().expect("tempdir");
        let shim = dir.path().join("bad.cmd");
        std::fs::write(&shim, "@echo off\r\necho shim-ran\r\n").expect("write shim");

        let shim_script = build_pwsh_resume_script(
            &dir.path().to_string_lossy(),
            &shim.to_string_lossy(),
            &["arg".into()],
        );
        let shim_out = Command::new("pwsh.exe")
            .args(["-NoLogo", "-NoProfile", "-Command", &shim_script])
            .output()
            .expect("run pwsh shim test");
        assert!(!shim_out.status.success());
        let stdout = String::from_utf8_lossy(&shim_out.stdout);
        let stderr = String::from_utf8_lossy(&shim_out.stderr);
        assert!(!stdout.contains("shim-ran"));
        assert!(stderr.contains("batch shim"));

        // Verify verbatim argument delivery to PowerShell script with special chars.
        let echo_script = dir.path().join("echo_args.ps1");
        std::fs::write(
            &echo_script,
            "param([Parameter(ValueFromRemainingArguments=$true)][string[]]$Rest)\nfor ($i=0; $i -lt $Rest.Count; $i++) { Write-Output \"$i=<$($Rest[$i])>\" }",
        )
        .expect("write echo script");
        let run_script = build_pwsh_resume_script(
            &dir.path().to_string_lossy(),
            &echo_script.to_string_lossy(),
            &[
                "$(Write-Host pwn); echo hi".into(),
                "it's \"quoted\"".into(),
                "".into(),
            ],
        );
        let out = Command::new("pwsh.exe")
            .args(["-NoLogo", "-NoProfile", "-Command", &run_script])
            .output()
            .expect("run pwsh verbatim test");
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("0=<$(Write-Host pwn); echo hi>"),
            "got: {text}"
        );
        assert!(text.contains("1=<it's \"quoted\">"), "got: {text}");
        assert!(text.contains("2=<>"), "got: {text}");
    }
}
