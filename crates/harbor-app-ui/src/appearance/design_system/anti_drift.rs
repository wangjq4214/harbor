//! Static source-hygiene anti-drift guardrail for `crates/harbor-app-ui/src/`.
//!
//! Scans non-test production code outside `appearance/` for raw colors, magic `.scale(...)`
//! literals, raw corner-radius literals, and ad-hoc spacing literals (`.gap(...)` /
//! `Insets::*`). Justified exceptions may carry an inline comment:
//! `// design-system: allow(<non-empty reason>)`.

use std::path::{Path, PathBuf};

/// Zero temporary migration exemptions remain across `crates/harbor-app-ui/src/`.
const TEMPORARY_MIGRATION_EXEMPTIONS: &[&str] = &[];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Violation {
    file: String,
    line: usize,
    rule: &'static str,
    snippet: String,
}

fn has_valid_allow_comment(line: &str) -> bool {
    let Some(idx) = line.find("design-system: allow(") else {
        return false;
    };
    let rest = &line[idx + "design-system: allow(".len()..];
    let Some(end) = rest.find(')') else {
        return false;
    };
    !rest[..end].trim().is_empty()
}

fn starts_with_number(s: &str) -> bool {
    let trimmed = s.trim_start();
    trimmed.chars().next().is_some_and(|ch| ch.is_ascii_digit())
}

fn is_ident_boundary(ch: Option<char>) -> bool {
    !ch.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn contains_token_followed_by_number(code: &str, token: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = code[offset..].find(token) {
        let pos = offset + rel;
        let prev = code[..pos].chars().next_back();
        let after = &code[pos + token.len()..];
        if is_ident_boundary(prev) && starts_with_number(after) {
            return true;
        }
        offset = pos + token.len();
    }
    false
}

fn has_raw_color(code: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = code[offset..].find("Color") {
        let pos = offset + rel;
        let prev = code[..pos].chars().next_back();
        let after = &code[pos + "Color".len()..];
        if is_ident_boundary(prev) {
            let trimmed = after.trim_start();
            let is_return_type = code[..pos].trim_end().ends_with("->");
            if (!is_return_type && trimmed.starts_with('{'))
                || after.starts_with("::rgba(")
                || after.starts_with("::rgb(")
            {
                return true;
            }
        }
        offset = pos + "Color".len();
    }
    false
}

fn has_raw_radius(code: &str) -> bool {
    contains_token_followed_by_number(code, "BorderRadius::all(")
        || contains_token_followed_by_number(code, "BorderRadius::only(")
        || contains_token_followed_by_number(code, "BorderRadius::new(")
        || code
            .find(".radius")
            .and_then(|idx| code[idx + ".radius".len()..].trim_start().strip_prefix('='))
            .is_some_and(starts_with_number)
}

fn has_raw_spacing(code: &str) -> bool {
    contains_token_followed_by_number(code, ".gap(")
        || contains_token_followed_by_number(code, "Insets::all(")
        || contains_token_followed_by_number(code, "Insets::symmetric(")
        || contains_token_followed_by_number(code, "Insets::trbl(")
        || contains_token_followed_by_number(code, "Insets::only(")
}

fn scan_source(rel_path: &str, content: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    let mut skipping_test_item = false;
    let mut saw_test_item_brace = false;
    let mut test_brace_depth: usize = 0;

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if skipping_test_item {
            if !saw_test_item_brace && trimmed.starts_with("#[") {
                continue;
            }
            let code = line.split("//").next().unwrap_or("");
            for ch in code.chars() {
                match ch {
                    '{' => {
                        saw_test_item_brace = true;
                        test_brace_depth += 1;
                    }
                    '}' if saw_test_item_brace => {
                        test_brace_depth = test_brace_depth.saturating_sub(1);
                        if test_brace_depth == 0 {
                            skipping_test_item = false;
                            saw_test_item_brace = false;
                        }
                    }
                    ';' if !saw_test_item_brace => {
                        skipping_test_item = false;
                    }
                    _ => {}
                }
            }
            continue;
        }
        if trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[test]") {
            let attr = if trimmed.starts_with("#[cfg(test)]") {
                "#[cfg(test)]"
            } else {
                "#[test]"
            };
            let rest = trimmed[attr.len()..].trim();
            if rest.is_empty() {
                skipping_test_item = true;
                saw_test_item_brace = false;
                test_brace_depth = 0;
            } else {
                // Single-line `#[cfg(test)] ...` item (e.g. `#[cfg(test)] use ...;`).
                let mut depth: usize = 0;
                let mut saw_brace = false;
                let mut ended = false;
                let code = rest.split("//").next().unwrap_or("");
                for ch in code.chars() {
                    match ch {
                        '{' => {
                            saw_brace = true;
                            depth += 1;
                        }
                        '}' if saw_brace => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                ended = true;
                            }
                        }
                        ';' if !saw_brace => {
                            ended = true;
                        }
                        _ => {}
                    }
                }
                if !ended {
                    skipping_test_item = true;
                    saw_test_item_brace = saw_brace;
                    test_brace_depth = depth;
                }
            }
            continue;
        }
        if trimmed.starts_with("//") || has_valid_allow_comment(line) {
            continue;
        }
        let code = line.split("//").next().unwrap_or("");
        let push = |violations: &mut Vec<Violation>, rule: &'static str| {
            violations.push(Violation {
                file: rel_path.to_string(),
                line: idx + 1,
                rule,
                snippet: line.trim().to_string(),
            });
        };
        if has_raw_color(code) {
            push(&mut violations, "raw-color");
        }
        if contains_token_followed_by_number(code, ".scale(") {
            push(&mut violations, "magic-scale");
        }
        if has_raw_radius(code) {
            push(&mut violations, "raw-radius");
        }
        if has_raw_spacing(code) {
            push(&mut violations, "raw-spacing");
        }
    }
    violations
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn is_excluded(rel: &str) -> bool {
    rel == "appearance.rs"
        || rel.starts_with("appearance/")
        || rel == "tests.rs"
        || rel.ends_with("/tests.rs")
        || rel.contains("/tests/")
}

#[test]
fn anti_drift_detects_all_violation_categories_and_validates_allow_comments() {
    let raw_color = "let c = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };";
    assert_eq!(scan_source("sample.rs", raw_color)[0].rule, "raw-color");
    assert_eq!(
        scan_source("sample.rs", "let c = Color::rgba(1, 2, 3, 4);")[0].rule,
        "raw-color"
    );
    assert_eq!(
        scan_source("sample.rs", "let c = Color::rgb(1, 2, 3);")[0].rule,
        "raw-color"
    );

    assert_eq!(
        scan_source("sample.rs", "TextLabel::new(\"hi\").scale(0.87)")[0].rule,
        "magic-scale"
    );
    assert_eq!(
        scan_source("sample.rs", "BorderRadius::all(14.0).unwrap()")[0].rule,
        "raw-radius"
    );
    assert_eq!(
        scan_source("sample.rs", "style.radius = 7.0;")[0].rule,
        "raw-radius"
    );
    assert_eq!(
        scan_source("sample.rs", "Column::new().gap(6.0)")[0].rule,
        "raw-spacing"
    );
    assert_eq!(
        scan_source("sample.rs", "Insets::symmetric(10.0, 5.0)")[0].rule,
        "raw-spacing"
    );
    assert_eq!(
        scan_source("sample.rs", "Insets::trbl(1.0, 2.0, 3.0, 4.0)")[0].rule,
        "raw-spacing"
    );

    // Valid allow comment with non-empty reason passes.
    let allowed = "BorderRadius::all(999.0) // design-system: allow(ADR 0155 circular swatch)";
    assert!(scan_source("sample.rs", allowed).is_empty());

    // Empty allow reason MUST still fail.
    let empty_allow = "BorderRadius::all(999.0) // design-system: allow(   )";
    assert_eq!(scan_source("sample.rs", empty_allow)[0].rule, "raw-radius");

    // Token references, return types, and #[cfg(test)] blocks are ignored.
    let clean = "fn foo() -> Color {\n    Color::WHITE\n}\nColumn::new().gap(design::FIELD_GAP)\n#[cfg(test)]\nmod tests {\nlet x = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };\n}";
    assert!(scan_source("sample.rs", clean).is_empty());

    // Violations AFTER #[cfg(test)] use ...; or #[cfg(test)] fn ... { ... } must still be detected.
    let after_test_use =
        "#[cfg(test)]\nuse std::time::Duration;\nlet c = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };";
    assert_eq!(scan_source("sample.rs", after_test_use).len(), 1);
    assert_eq!(scan_source("sample.rs", after_test_use)[0].line, 3);

    let after_test_fn = "#[cfg(test)]\nfn helper() {\n    let ok = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };\n}\nlet bad = BorderRadius::all(7.0);";
    let hits = scan_source("sample.rs", after_test_fn);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rule, "raw-radius");
    assert_eq!(hits[0].line, 5);

    // #[test] functions are skipped cleanly even in standalone test-only modules.
    let test_fn = "#[test]\nfn my_test() {\n    let c = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };\n}\nlet bad = Color::rgb(1, 2, 3);";
    let hits = scan_source("sample.rs", test_fn);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rule, "raw-color");
    assert_eq!(hits[0].line, 5);
}

#[test]
fn harbor_app_ui_sources_have_no_unexempted_design_token_drift() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs_files(&root, &mut files);
    files.sort();

    let mut unexempted = Vec::new();
    let mut seen_exempt_hits = std::collections::BTreeSet::new();

    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if is_excluded(&rel) {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read source file");
        let hits = scan_source(&rel, &content);
        if TEMPORARY_MIGRATION_EXEMPTIONS.contains(&rel.as_str()) {
            if !hits.is_empty() {
                seen_exempt_hits.insert(rel);
            }
        } else {
            unexempted.extend(hits);
        }
    }

    assert!(
        unexempted.is_empty(),
        "unexempted design-system drift detected:\n{}",
        unexempted
            .iter()
            .map(|v| format!("  {}:{} [{}] {}", v.file, v.line, v.rule, v.snippet))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let stale: Vec<_> = TEMPORARY_MIGRATION_EXEMPTIONS
        .iter()
        .copied()
        .filter(|rel| !seen_exempt_hits.contains(*rel))
        .collect();
    assert!(
        stale.is_empty(),
        "stale TEMPORARY_MIGRATION_EXEMPTIONS (remove migrated files): {stale:?}"
    );
}
