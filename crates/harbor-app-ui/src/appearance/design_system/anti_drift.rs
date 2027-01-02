//! Static source-hygiene anti-drift guardrail for `crates/harbor-app-ui/src/`.
//!
//! Scans non-test production code outside `appearance/` for raw colors, magic `.scale(...)`
//! literals, raw corner-radius literals, and ad-hoc spacing literals (`.gap(...)` /
//! `Insets::*`). Justified exceptions may carry an inline comment:
//! `// design-system: allow(<non-empty reason>)`.

use std::path::{Path, PathBuf};

/// Temporary migration exemptions for downstream modules owned by T0002–T0004.
/// Every listed file must exist and currently contain at least one violation so
/// exemptions cannot go stale silently.
const TEMPORARY_MIGRATION_EXEMPTIONS: &[&str] = &[
    // T0002: Docked chrome
    "tab_rail/items.rs",
    "tab_rail/overlays.rs",
    // T0003: Floating overlays & HUDs
    "palette.rs",
    "scratchpad.rs",
    "workspace/pane_overlays.rs",
    // T0004: Modals & popups
    "confirmation/preview.rs",
    "disconnect.rs",
    "group_popup.rs",
    "pane_modal.rs",
    "quick_save.rs",
    "resume_overlay.rs",
    "tab_popup.rs",
];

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
            if trimmed.starts_with('{')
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
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("#[cfg(test)]") {
            break;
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

    // Token references and #[cfg(test)] tails are ignored.
    let clean = "Column::new().gap(design::FIELD_GAP)\n#[cfg(test)]\nlet x = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };";
    assert!(scan_source("sample.rs", clean).is_empty());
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
