use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExpectedError {
    line: usize,
    code: Option<String>,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActualError {
    line: Option<usize>,
    code: Option<String>,
    message: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct CaseMismatch {
    missing: Vec<ExpectedError>,
    unexpected: Vec<ActualError>,
}

impl CaseMismatch {
    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.unexpected.is_empty()
    }
}

fn parse_expected_errors(source: &str, file_label: &str) -> Vec<ExpectedError> {
    let mut expected = Vec::new();
    let mut last_target_line: Option<usize> = None;

    for (index, line_text) in source.lines().enumerate() {
        let line_num = index + 1;
        let Some(marker_pos) = line_text.find("//~") else {
            continue;
        };
        let mut rest = &line_text[marker_pos + 3..];

        let target_line = if let Some(after_pipe) = rest.strip_prefix('|') {
            rest = after_pipe;
            last_target_line.unwrap_or_else(|| {
                panic!("{file_label}:{line_num}: `//~|` annotation has no preceding annotation")
            })
        } else {
            let carets = rest.bytes().take_while(|&b| b == b'^').count();
            rest = &rest[carets..];
            line_num
                .checked_sub(carets)
                .filter(|&l| l >= 1)
                .unwrap_or_else(|| {
                    panic!("{file_label}:{line_num}: caret offset {carets} underflows line 1")
                })
        };

        let rest = rest.trim_start();
        let rest = rest.strip_prefix("ERROR").unwrap_or_else(|| {
            panic!("{file_label}:{line_num}: expected `ERROR` after `//~`, got `{rest}`")
        });

        let (code, rest) = if let Some(after_open) = rest.strip_prefix('[') {
            let close = after_open.find(']').unwrap_or_else(|| {
                panic!("{file_label}:{line_num}: unterminated `[` in error code annotation")
            });
            let code_text = after_open[..close].trim();
            if code_text.is_empty() {
                panic!("{file_label}:{line_num}: empty error code `[]` in annotation");
            }
            (Some(code_text.to_owned()), &after_open[close + 1..])
        } else {
            (None, rest)
        };

        let message = rest.trim();
        if message.is_empty() {
            panic!("{file_label}:{line_num}: `//~ ERROR` annotation requires a message substring");
        }

        last_target_line = Some(target_line);
        expected.push(ExpectedError {
            line: target_line,
            code,
            message: message.to_owned(),
        });
    }

    expected
}

fn verify_case_errors(expected: &[ExpectedError], actual: &[ActualError]) -> CaseMismatch {
    let mut matched_actual = vec![false; actual.len()];
    let mut missing = Vec::new();

    for exp in expected {
        let found = actual.iter().enumerate().position(|(idx, act)| {
            !matched_actual[idx]
                && act.line == Some(exp.line)
                && act.code == exp.code
                && act.message.contains(&exp.message)
        });
        if let Some(idx) = found {
            matched_actual[idx] = true;
        } else {
            missing.push(exp.clone());
        }
    }

    let unexpected = actual
        .iter()
        .enumerate()
        .filter(|(idx, _)| !matched_actual[*idx])
        .map(|(_, act)| act.clone())
        .collect();

    CaseMismatch {
        missing,
        unexpected,
    }
}

fn toml_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    assert!(
        !normalized.contains('\''),
        "path contains single quote and cannot be emitted as a TOML literal string: {normalized}"
    );
    format!("'{normalized}'")
}

fn discover_fail_cases(fail_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut cases = Vec::new();
    for entry in fs::read_dir(fail_dir)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fail_dir.display()))
    {
        let path = entry.expect("failed to read dir entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("UI test filename must be valid UTF-8")
            .to_owned();
        cases.push((stem, path));
    }
    cases.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !cases.is_empty(),
        "no UI fail tests found in {}",
        fail_dir.display()
    );
    cases
}

fn build_harness_manifest(widget_dir: &Path, cases: &[(String, PathBuf)]) -> String {
    let mut manifest = String::new();
    manifest.push_str("[package]\n");
    manifest.push_str("name = \"harbor-widget-macros-ui-tests\"\n");
    manifest.push_str("version = \"0.0.0\"\n");
    manifest.push_str("edition = \"2024\"\n");
    manifest.push_str("publish = false\n\n");
    manifest.push_str("[workspace]\n\n");
    manifest.push_str("[dependencies]\n");
    manifest.push_str(&format!(
        "harbor-widget = {{ path = {} }}\n",
        toml_path(widget_dir)
    ));
    for (stem, path) in cases {
        manifest.push('\n');
        manifest.push_str("[[bin]]\n");
        manifest.push_str(&format!("name = \"{stem}\"\n"));
        manifest.push_str(&format!("path = {}\n", toml_path(path)));
    }
    manifest
}

fn extract_primary_line(message: &Value, stem: &str) -> Option<usize> {
    let spans = message.get("spans")?.as_array()?;
    let suffix = format!("{stem}.rs");
    let chosen = spans
        .iter()
        .find(|span| {
            span.get("is_primary").and_then(Value::as_bool) == Some(true)
                && span
                    .get("file_name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.replace('\\', "/").ends_with(&suffix))
        })
        .or_else(|| {
            spans
                .iter()
                .find(|span| span.get("is_primary").and_then(Value::as_bool) == Some(true))
        })?;
    chosen
        .get("line_start")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
}

fn parse_compiler_errors(
    stdout: &[u8],
    known_cases: &BTreeSet<String>,
) -> BTreeMap<String, Vec<ActualError>> {
    let mut errors_by_case: BTreeMap<String, Vec<ActualError>> = BTreeMap::new();
    let stdout_text = String::from_utf8_lossy(stdout);

    for line in stdout_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let record: Value = serde_json::from_str(trimmed)
            .unwrap_or_else(|err| panic!("invalid JSON line from cargo check: {err}\n{trimmed}"));
        if record.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(message) = record.get("message") else {
            continue;
        };
        if message.get("level").and_then(Value::as_str) != Some("error") {
            continue;
        }

        let code = message
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let spans_empty = message
            .get("spans")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty);
        // Skip summary diagnostics like "aborting due to N previous errors".
        if code.is_none() && spans_empty {
            continue;
        }

        let target_name = record
            .get("target")
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("<unknown>");
        if !known_cases.contains(target_name) {
            let rendered = message
                .get("rendered")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    message
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("<no message>")
                });
            panic!(
                "non-UI target `{target_name}` failed to compile while running UI tests:\n{rendered}"
            );
        }

        let line_start = extract_primary_line(message, target_name);
        let msg_text = message
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        errors_by_case
            .entry(target_name.to_owned())
            .or_default()
            .push(ActualError {
                line: line_start,
                code,
                message: msg_text,
            });
    }

    errors_by_case
}

fn format_expected(err: &ExpectedError) -> String {
    match &err.code {
        Some(code) => format!("line {}: [{code}] contains {:?}", err.line, err.message),
        None => format!("line {}: (no code) contains {:?}", err.line, err.message),
    }
}

fn format_actual(err: &ActualError) -> String {
    let line = err
        .line
        .map_or_else(|| "<none>".to_owned(), |l| l.to_string());
    match &err.code {
        Some(code) => format!("line {line}: [{code}] {:?}", err.message),
        None => format!("line {line}: (no code) {:?}", err.message),
    }
}

#[test]
fn view_macro_ui() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crate must live under workspace/crates/");
    let widget_dir = workspace_root.join("crates/harbor-widget");
    let fail_dir = manifest_dir.join("tests/ui/fail");
    let harness_dir = workspace_root.join("target/tests/ui-check");
    let harness_manifest = harness_dir.join("Cargo.toml");
    let harness_target_dir = harness_dir.join("target");

    let cases = discover_fail_cases(&fail_dir);
    let known_cases: BTreeSet<String> = cases.iter().map(|(stem, _)| stem.clone()).collect();

    let mut expected_by_case: BTreeMap<String, Vec<ExpectedError>> = BTreeMap::new();
    for (stem, path) in &cases {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let expected = parse_expected_errors(&source, &format!("tests/ui/fail/{stem}.rs"));
        assert!(
            !expected.is_empty(),
            "tests/ui/fail/{stem}.rs has no `//~ ERROR` annotations"
        );
        expected_by_case.insert(stem.clone(), expected);
    }

    fs::create_dir_all(&harness_dir)
        .unwrap_or_else(|err| panic!("failed to create {}: {err}", harness_dir.display()));
    let manifest_content = build_harness_manifest(&widget_dir, &cases);
    let needs_write =
        fs::read_to_string(&harness_manifest).ok().as_deref() != Some(manifest_content.as_str());
    if needs_write {
        fs::write(&harness_manifest, &manifest_content)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", harness_manifest.display()));
    }

    let output = Command::new(env!("CARGO"))
        .args(["check", "--bins", "--keep-going", "--message-format=json"])
        .arg("--manifest-path")
        .arg(&harness_manifest)
        .env("CARGO_TARGET_DIR", &harness_target_dir)
        .env("CARGO_SHARE_WORKSPACE_UNITS", "0")
        .output()
        .expect("failed to invoke cargo check for UI tests");

    assert!(
        !output.status.success(),
        "expected UI fail suite to fail compilation, but cargo check succeeded"
    );

    let actual_by_case = parse_compiler_errors(&output.stdout, &known_cases);
    let mut failures = Vec::new();

    for (stem, _) in &cases {
        let expected = &expected_by_case[stem];
        let actual = actual_by_case.get(stem).map(Vec::as_slice).unwrap_or(&[]);
        let mismatch = verify_case_errors(expected, actual);
        if !mismatch.is_empty() {
            let mut report = format!("FAIL tests/ui/fail/{stem}.rs:\n");
            for err in &mismatch.missing {
                report.push_str(&format!("  missing:    {}\n", format_expected(err)));
            }
            for err in &mismatch.unexpected {
                report.push_str(&format!("  unexpected: {}\n", format_actual(err)));
            }
            failures.push(report);
        }
    }

    if !failures.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "{} of {} UI fail test(s) did not match expected diagnostics:\n\n{}\ncargo stderr:\n{stderr}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_caret_pipe_and_codeless_annotations() {
        let source = "\
fn main() {
    foo(); //~ ERROR[E0308] mismatched types
    //~^ ERROR[E0277] trait bound
    //~| ERROR custom macro failure
    bar();
    //~^ ERROR[E0599] no method named `bar`
}
";
        let expected = parse_expected_errors(source, "sample.rs");
        assert_eq!(
            expected,
            vec![
                ExpectedError {
                    line: 2,
                    code: Some("E0308".to_owned()),
                    message: "mismatched types".to_owned(),
                },
                ExpectedError {
                    line: 2,
                    code: Some("E0277".to_owned()),
                    message: "trait bound".to_owned(),
                },
                ExpectedError {
                    line: 2,
                    code: None,
                    message: "custom macro failure".to_owned(),
                },
                ExpectedError {
                    line: 5,
                    code: Some("E0599".to_owned()),
                    message: "no method named `bar`".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn verify_accepts_exact_match_and_rejects_drift() {
        let expected = vec![ExpectedError {
            line: 5,
            code: Some("E0308".to_owned()),
            message: "expected `A`, found `B`".to_owned(),
        }];
        let matching = vec![ActualError {
            line: Some(5),
            code: Some("E0308".to_owned()),
            message: "mismatched types: expected `A`, found `B`".to_owned(),
        }];
        assert!(verify_case_errors(&expected, &matching).is_empty());

        let missing = verify_case_errors(&expected, &[]);
        assert_eq!(missing.missing.len(), 1);
        assert!(missing.unexpected.is_empty());

        let extra = vec![
            matching[0].clone(),
            ActualError {
                line: Some(6),
                code: Some("E0425".to_owned()),
                message: "cannot find value".to_owned(),
            },
        ];
        let extra_mismatch = verify_case_errors(&expected, &extra);
        assert!(extra_mismatch.missing.is_empty());
        assert_eq!(extra_mismatch.unexpected.len(), 1);

        let wrong_code = vec![ActualError {
            line: Some(5),
            code: Some("E0277".to_owned()),
            message: "expected `A`, found `B`".to_owned(),
        }];
        let code_mismatch = verify_case_errors(&expected, &wrong_code);
        assert_eq!(code_mismatch.missing.len(), 1);
        assert_eq!(code_mismatch.unexpected.len(), 1);

        let wrong_line = vec![ActualError {
            line: Some(6),
            code: Some("E0308".to_owned()),
            message: "expected `A`, found `B`".to_owned(),
        }];
        let line_mismatch = verify_case_errors(&expected, &wrong_line);
        assert_eq!(line_mismatch.missing.len(), 1);
        assert_eq!(line_mismatch.unexpected.len(), 1);
    }
}
