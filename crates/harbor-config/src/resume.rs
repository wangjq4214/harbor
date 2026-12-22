//! `[resume]` trust policy, allowlist matching, and misleading-Unicode display escaping.

use crate::project::suspected_credentials;

/// Policy controlling how verified OSC 7577 program resume records are handled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ResumePolicy {
    #[default]
    Confirm,
    Allowlist,
    Deny,
}

/// An explicit `[resume].trusted_programs` entry eligible for automatic resumption
/// when `[resume].policy = "allowlist"`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrustedProgramRule {
    pub program: String,
    pub allowed_args: Option<Vec<String>>,
}

impl TrustedProgramRule {
    /// Returns whether `argv` matches this rule's program and optional argument constraints.
    ///
    /// Note: callers must still evaluate `suspected_credentials` and elevation policy via
    /// [`evaluate_resume_trust`] before permitting automatic resumption.
    pub fn matches(&self, argv: &[String]) -> bool {
        let Some((program, args)) = argv.split_first() else {
            return false;
        };
        if self.program.is_empty() || program.is_empty() {
            return false;
        }
        if !program_matches(&self.program, program) {
            return false;
        }
        match &self.allowed_args {
            None => true,
            Some(allowed) => args.iter().all(|arg| {
                allowed.iter().any(|entry| {
                    if entry.ends_with('=') {
                        arg.starts_with(entry)
                    } else {
                        arg == entry
                    }
                })
            }),
        }
    }
}

/// Startup and live-reloadable `[resume]` configuration.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ResumeSettings {
    pub policy: ResumePolicy,
    pub allow_elevated: bool,
    pub trusted_programs: Vec<TrustedProgramRule>,
}

/// Outcome of evaluating a verified resume command against `[resume]` trust policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResumeTrustDecision {
    AutoResume,
    Confirm { suspected_credentials: bool },
    Denied { reason: &'static str },
}

/// Evaluates whether a verified command may auto-resume, requires confirmation, or is denied.
pub fn evaluate_resume_trust(
    settings: &ResumeSettings,
    argv: &[String],
    is_elevated: bool,
) -> ResumeTrustDecision {
    if settings.policy == ResumePolicy::Deny {
        return ResumeTrustDecision::Denied {
            reason: "program resume is disabled by [resume].policy = \"deny\"",
        };
    }
    if is_elevated && !settings.allow_elevated {
        return ResumeTrustDecision::Denied {
            reason: "program resume is disabled while running elevated",
        };
    }
    let suspected_credentials = suspected_credentials(argv);
    if settings.policy == ResumePolicy::Allowlist
        && !suspected_credentials
        && settings
            .trusted_programs
            .iter()
            .any(|rule| rule.matches(argv))
    {
        return ResumeTrustDecision::AutoResume;
    }
    ResumeTrustDecision::Confirm {
        suspected_credentials,
    }
}

/// Visibly escapes control, bidi override/isolate, and zero-width/format characters as
/// `\u{XXXX}` while leaving ordinary printable ASCII and Unicode text unchanged.
pub fn escape_resume_display(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_misleading_display_char(ch) {
            use std::fmt::Write;
            let _ = write!(out, "\\u{{{:04X}}}", ch as u32);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Formats `argv` for human-readable preview with quoting for empty or whitespace/quote-bearing
/// elements and misleading-Unicode escaping applied to every element.
pub fn format_escaped_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            let escaped = escape_resume_display(arg);
            if escaped.is_empty()
                || escaped
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\'')
            {
                let mut quoted = String::with_capacity(escaped.len() + 2);
                quoted.push('"');
                for ch in escaped.chars() {
                    match ch {
                        '"' => quoted.push_str("\\\""),
                        '\\' => quoted.push_str("\\\\"),
                        _ => quoted.push(ch),
                    }
                }
                quoted.push('"');
                quoted
            } else {
                escaped
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_misleading_display_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

pub(crate) fn is_path_like_program(program: &str) -> bool {
    program.contains(['/', '\\', ':'])
}

fn program_matches(rule_program: &str, argv0: &str) -> bool {
    if is_path_like_program(rule_program) {
        let rule_norm = rule_program.replace('\\', "/");
        let arg_norm = argv0.replace('\\', "/");
        eq_ignore_case(&rule_norm, &arg_norm)
    } else {
        let basename = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
        eq_ignore_case(strip_exe_suffix(rule_program), strip_exe_suffix(basename))
    }
}

fn strip_exe_suffix(name: &str) -> &str {
    if name.len() > 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
        let a: Vec<u16> = a.encode_utf16().collect();
        let b: Vec<u16> = b.encode_utf16().collect();
        // SAFETY: Both slices are valid UTF-16 buffers passed with exact lengths.
        unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
    }
    #[cfg(not(windows))]
    {
        a.to_lowercase() == b.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn defaults_are_safe_confirm_non_elevated_empty_allowlist() {
        let settings = ResumeSettings::default();
        assert_eq!(settings.policy, ResumePolicy::Confirm);
        assert!(!settings.allow_elevated);
        assert!(settings.trusted_programs.is_empty());
    }

    #[test]
    fn evaluate_resume_trust_handles_policy_and_elevation_gates() {
        let deny = ResumeSettings {
            policy: ResumePolicy::Deny,
            allow_elevated: true,
            trusted_programs: vec![TrustedProgramRule {
                program: "pi".into(),
                allowed_args: None,
            }],
        };
        assert!(matches!(
            evaluate_resume_trust(&deny, &args(&["pi"]), false),
            ResumeTrustDecision::Denied { .. }
        ));

        let allow = ResumeSettings {
            policy: ResumePolicy::Allowlist,
            allow_elevated: false,
            trusted_programs: vec![TrustedProgramRule {
                program: "pi".into(),
                allowed_args: None,
            }],
        };
        assert!(matches!(
            evaluate_resume_trust(&allow, &args(&["pi"]), true),
            ResumeTrustDecision::Denied { .. }
        ));

        let allow_elevated = ResumeSettings {
            allow_elevated: true,
            ..allow.clone()
        };
        assert_eq!(
            evaluate_resume_trust(&allow_elevated, &args(&["pi"]), true),
            ResumeTrustDecision::AutoResume
        );

        let confirm = ResumeSettings::default();
        assert_eq!(
            evaluate_resume_trust(&confirm, &args(&["pi", "--resume"]), false),
            ResumeTrustDecision::Confirm {
                suspected_credentials: false
            }
        );
        assert_eq!(
            evaluate_resume_trust(&confirm, &args(&["pi", "--token=abc"]), false),
            ResumeTrustDecision::Confirm {
                suspected_credentials: true
            }
        );
    }

    #[test]
    fn allowlist_matches_bare_names_exe_suffix_paths_and_allowed_args() {
        let bare = TrustedProgramRule {
            program: "pi".into(),
            allowed_args: None,
        };
        assert!(bare.matches(&args(&["pi"])));
        assert!(bare.matches(&args(&["PI.EXE"])));
        assert!(bare.matches(&args(&[r"C:\Users\Alice\bin\pi.exe", "--resume"])));
        assert!(bare.matches(&args(&["/tools/pi"])));
        assert!(!bare.matches(&args(&["pi.cmd"])));
        assert!(!bare.matches(&args(&["nvim"])));
        assert!(!bare.matches(&[]));

        let bare_exe = TrustedProgramRule {
            program: "pi.exe".into(),
            allowed_args: None,
        };
        assert!(bare_exe.matches(&args(&["pi"])));
        assert!(bare_exe.matches(&args(&["pi.exe"])));
        assert!(bare_exe.matches(&args(&[r"C:\bin\pi.exe"])));

        let full_path = TrustedProgramRule {
            program: r"C:\Tools\pi.exe".into(),
            allowed_args: None,
        };
        assert!(full_path.matches(&args(&[r"c:/tools/PI.EXE"])));
        assert!(!full_path.matches(&args(&["pi.exe"])));
        assert!(!full_path.matches(&args(&[r"D:\Tools\pi.exe"])));

        let constrained = TrustedProgramRule {
            program: "pi".into(),
            allowed_args: Some(args(&["--continue", "--session="])),
        };
        assert!(constrained.matches(&args(&["pi"])));
        assert!(constrained.matches(&args(&["pi", "--continue"])));
        assert!(constrained.matches(&args(&["pi", "--session=abc-123"])));
        assert!(!constrained.matches(&args(&["pi", "--session"])));
        assert!(!constrained.matches(&args(&["pi", "--danger"])));

        let settings = ResumeSettings {
            policy: ResumePolicy::Allowlist,
            allow_elevated: false,
            trusted_programs: vec![constrained],
        };
        assert_eq!(
            evaluate_resume_trust(&settings, &args(&["pi", "--session=abc"]), false),
            ResumeTrustDecision::AutoResume
        );
        assert_eq!(
            evaluate_resume_trust(&settings, &args(&["pi", "--danger"]), false),
            ResumeTrustDecision::Confirm {
                suspected_credentials: false
            }
        );
        assert_eq!(
            evaluate_resume_trust(&settings, &args(&["pi", "--session=token=xyz"]), false),
            ResumeTrustDecision::Confirm {
                suspected_credentials: true
            }
        );
    }

    #[test]
    fn strip_exe_suffix_does_not_collapse_bare_dot_exe() {
        assert_eq!(strip_exe_suffix(".exe"), ".exe");
        assert_eq!(strip_exe_suffix("pi.exe"), "pi");
        assert_eq!(strip_exe_suffix("pi.EXE"), "pi");
    }

    #[test]
    fn escape_resume_display_escapes_controls_bidi_and_zero_width_chars() {
        assert_eq!(
            escape_resume_display("plain ascii 日本語 🚀"),
            "plain ascii 日本語 🚀"
        );
        assert_eq!(escape_resume_display("a\u{202E}b"), r"a\u{202E}b");
        assert_eq!(
            escape_resume_display("\u{061C}\u{200E}\u{200F}\u{202A}\u{2066}\u{2069}"),
            r"\u{061C}\u{200E}\u{200F}\u{202A}\u{2066}\u{2069}"
        );
        assert_eq!(
            escape_resume_display(
                "\u{00AD}\u{034F}\u{200B}\u{200C}\u{200D}\u{2060}\u{2064}\u{FEFF}"
            ),
            r"\u{00AD}\u{034F}\u{200B}\u{200C}\u{200D}\u{2060}\u{2064}\u{FEFF}"
        );
        assert_eq!(
            escape_resume_display("\0\x07\x1B\n\r\t\x7F\u{0085}\u{009B}"),
            r"\u{0000}\u{0007}\u{001B}\u{000A}\u{000D}\u{0009}\u{007F}\u{0085}\u{009B}"
        );
    }

    #[test]
    fn format_escaped_command_quotes_empty_whitespace_and_quotes() {
        assert_eq!(
            format_escaped_command(&args(&[
                r"C:\bin\pi.exe",
                "--session=abc",
                "",
                "hello world",
                "say \"hi\"",
                "a\u{202E}b",
            ])),
            r#"C:\bin\pi.exe --session=abc "" "hello world" "say \"hi\"" a\u{202E}b"#
        );
    }
}
