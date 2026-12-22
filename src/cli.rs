//! Frontend command-line argument parser (`--instance`, `--pipe`, `--diagnostics`, `--quit-server`).

use std::ffi::OsString;
use std::path::PathBuf;

use harbor_ipc::endpoint::{PipeEndpoint, resolve_pipe_name_with_overrides};

/// Optional CLI endpoint overrides passed to `harbor.exe` (`--instance` / `--pipe`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CliEndpointArgs {
    pub(crate) instance: Option<String>,
    pub(crate) pipe: Option<String>,
}

impl CliEndpointArgs {
    /// Resolves the Named Pipe endpoint using these CLI overrides over environment variables.
    pub(crate) fn resolve(&self) -> PipeEndpoint {
        resolve_pipe_name_with_overrides(self.instance.as_deref(), self.pipe.as_deref())
    }
}

/// Parsed CLI intent for Harbor's main entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CliAction {
    RunApp {
        endpoint: CliEndpointArgs,
    },
    ExportDiagnostics {
        output: Option<PathBuf>,
        endpoint: CliEndpointArgs,
    },
    QuitServer {
        endpoint: CliEndpointArgs,
    },
}

fn parse_non_empty_cli_value(flag: &str, value: Option<OsString>) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("{flag} requires a value"))?;
    let text = value.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    Ok(trimmed.to_owned())
}

/// Parses command-line arguments prior to creating a GUI window, GPU, or PTY.
pub(crate) fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut diagnostics = false;
    let mut quit_server = false;
    let mut output: Option<PathBuf> = None;
    let mut endpoint = CliEndpointArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--diagnostics" => diagnostics = true,
            "--quit-server" => quit_server = true,
            "--output" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--output requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--output requires a non-empty directory path".to_owned());
                }
                output = Some(PathBuf::from(value));
            }
            "--instance" => {
                endpoint.instance = Some(parse_non_empty_cli_value("--instance", iter.next())?);
            }
            "--pipe" => {
                endpoint.pipe = Some(parse_non_empty_cli_value("--pipe", iter.next())?);
            }
            other if other.starts_with("--output=") => {
                let value = &other["--output=".len()..];
                if value.is_empty() {
                    return Err("--output requires a non-empty directory path".to_owned());
                }
                output = Some(PathBuf::from(value));
            }
            other if other.starts_with("--instance=") => {
                let value = &other["--instance=".len()..];
                endpoint.instance = Some(parse_non_empty_cli_value(
                    "--instance",
                    Some(OsString::from(value)),
                )?);
            }
            other if other.starts_with("--pipe=") => {
                let value = &other["--pipe=".len()..];
                endpoint.pipe = Some(parse_non_empty_cli_value(
                    "--pipe",
                    Some(OsString::from(value)),
                )?);
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }
    if output.is_some() && !diagnostics {
        return Err("--output can only be used together with --diagnostics".to_owned());
    }
    if diagnostics && quit_server {
        return Err("--diagnostics cannot be combined with --quit-server".to_owned());
    }
    if quit_server {
        Ok(CliAction::QuitServer { endpoint })
    } else if diagnostics {
        Ok(CliAction::ExportDiagnostics { output, endpoint })
    } else {
        Ok(CliAction::RunApp { endpoint })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parser_supports_diagnostics_quit_instance_pipe_and_output() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_cli_args(args(&[])),
            Ok(CliAction::RunApp {
                endpoint: CliEndpointArgs::default()
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--instance", "dev-1", "--pipe=p1"])),
            Ok(CliAction::RunApp {
                endpoint: CliEndpointArgs {
                    instance: Some("dev-1".to_owned()),
                    pipe: Some("p1".to_owned()),
                }
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--quit-server", "--instance=dev-2"])),
            Ok(CliAction::QuitServer {
                endpoint: CliEndpointArgs {
                    instance: Some("dev-2".to_owned()),
                    pipe: None,
                }
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--diagnostics"])),
            Ok(CliAction::ExportDiagnostics {
                output: None,
                endpoint: CliEndpointArgs::default(),
            })
        );
        assert_eq!(
            parse_cli_args(args(&[
                "--diagnostics",
                "--output",
                "C:\\temp\\diag",
                "--instance",
                "wt-a"
            ])),
            Ok(CliAction::ExportDiagnostics {
                output: Some(PathBuf::from("C:\\temp\\diag")),
                endpoint: CliEndpointArgs {
                    instance: Some("wt-a".to_owned()),
                    pipe: None,
                },
            })
        );
        assert_eq!(
            parse_cli_args(args(&["--diagnostics", "--output=/tmp/diag"])),
            Ok(CliAction::ExportDiagnostics {
                output: Some(PathBuf::from("/tmp/diag")),
                endpoint: CliEndpointArgs::default(),
            })
        );

        assert!(parse_cli_args(args(&["--output", "C:\\temp"])).is_err());
        assert!(parse_cli_args(args(&["--diagnostics", "--output"])).is_err());
        assert!(parse_cli_args(args(&["--diagnostics", "--quit-server"])).is_err());
        assert!(parse_cli_args(args(&["--instance"])).is_err());
        assert!(parse_cli_args(args(&["--instance=   "])).is_err());
        assert!(parse_cli_args(args(&["--pipe"])).is_err());
        assert!(parse_cli_args(args(&["--pipe="])).is_err());
        assert!(parse_cli_args(args(&["--unknown-flag"])).is_err());
    }
}
