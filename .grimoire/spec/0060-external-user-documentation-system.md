# External User Documentation System and README Rewrite

**Spec ID:** 0060
**Status:** Implemented
**Date:** 2026-12-17
**Sources:** User request via `/grimoire-refine` (2026-12-17), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0112](../adr/0112-standardized-repository-file-layout.md), [ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0117](../adr/0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0118](../adr/0118-transport-gated-static-kitty-graphics.md), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)

## Requirements

1. **Release-Ready Bilingual Root README (`README.md` and `README.zh-CN.md`):**
   - Provide a welcoming, release-ready front page in both English ([README.md](../../README.md)) and Simplified Chinese (`README.zh-CN.md`) with top-of-page language switcher links (`English | Chinese (zh-CN)` on English pages; Simplified Chinese switcher label on `zh-CN` pages).
   - Include a clear product summary, download/installation section covering Windows x64 MSI and Portable ZIP packages (including explicit unsigned-binary / SmartScreen notice, GitHub Releases link, and [release guide](../../docs/app/releases.md) reference), visual showcase referencing `docs/assets/` per the screenshot manifest below, accurate capability highlights covering all delivered features, concise Quick Start & Configuration summary, concise Build from Source instructions (`./scripts/setup/fetch_conpty.ps1` and `cargo run`), Library Crates overview (`harbor-widget`, `harbor-terminal`), and Documentation links.
   - Reflect current delivered capabilities accurately: GPU-accelerated rendering (`wgpu` + DirectWrite), bundled Windows ConPTY, client-server architecture with resident Windows system tray ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)), tabbed independent pane workspaces, named profiles and Quick Save, Command Palette, bounded literal search, live TOML configuration reload, bounded OSC 133 shell workflows and split-only OSC 7 CWD inheritance ([ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md)), transport-gated Kitty keyboard protocol and static Kitty graphics ([ADR 0117](../adr/0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0118](../adr/0118-transport-gated-static-kitty-graphics.md)), and bounded diagnostics export / rolling crash logs ([ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md)).
   - Remove stale claims (specifically the outdated statement that Kitty protocols are unimplemented) and relocate developer-internal workflows (`huacnlee/cargo` shared-cache wrapper, WASDK metadata regeneration) into [the developer guide](../../docs/developer/README.md) or [testing guide](../../docs/developer/testing.md).

2. **Audience-Clean External Documentation Tree (`docs/` and `docs/zh-CN/`):**
   - Structure [docs/README.md](../../docs/README.md) and its Simplified Chinese mirror `docs/zh-CN/README.md` around two clear external audiences—**End Users** (`docs/app/`) and **Rust Library Embedders** (`docs/widget/`, `docs/terminal/`)—while keeping contributor/internal guides (`docs/developer/`) clearly separated as an English-only internal section.
   - Maintain GitHub-native Markdown with clean relative links and predictable navigation hierarchy so the tree can later be mounted in a static documentation site (such as VitePress, Docusaurus, or mdBook) with minimal restructuring.
   - **Application User Guides (`docs/app/` and `docs/zh-CN/app/`):** Rewrite and align [docs/app/README.md](../../docs/app/README.md), [getting-started.md](../../docs/app/getting-started.md), [configuration.md](../../docs/app/configuration.md), [commands.md](../../docs/app/commands.md), [panes.md](../../docs/app/panes.md), [releases.md](../../docs/app/releases.md), and [troubleshooting.md](../../docs/app/troubleshooting.md) with an external-user, task-oriented tone. Remove internal acceptance/verification-matrix prose where it distracts end users, update `releases.md` Windows Preview scope and exclusions to match delivered Kitty and shell-integration capabilities, document the resident tray / client-server lifecycle, shell workflows, and `harbor --diagnostics` / Command Palette diagnostic export, and relocate the internal draft [design-system.md](../../docs/developer/design-system.md) to `docs/developer/design-system.md` (updating any inbound links).
   - **Rust Library Guides (`docs/widget/`, `docs/terminal/`, and `docs/zh-CN/{widget,terminal}/`):** Unify external-facing navigation across [docs/widget/README.md](../../docs/widget/README.md) and [docs/terminal/README.md](../../docs/terminal/README.md) (Overview -> Getting Started / Concepts -> Guides -> Reference), align protocol/API descriptions with current behavior (including [vt.md](../../docs/terminal/vt.md) and [compatibility.md](../../docs/terminal/compatibility.md)), preserve compiling Rust code fences across both locales, and deliver complete 1:1 `zh-CN` mirrors. Keep [crates/harbor-widget/README.md](../../crates/harbor-widget/README.md) and [crates/harbor-terminal/README.md](../../crates/harbor-terminal/README.md) English-only with clean links to the bilingual public guides.

3. **Visual Asset Manifest and Non-Blocking Screenshot Policy:**
   - Standardize external screenshot assets under `docs/assets/` using deterministic lowercase kebab-case PNG filenames:
     - `docs/assets/harbor-hero-panes.png` — Main terminal window with split panes and tab rail (hero showcase for root README).
     - `docs/assets/harbor-command-palette.png` — Command palette or liquid-glass overlay in action.
     - `docs/assets/harbor-search-shell.png` — Current-session search bar / shell prompt workflow indicators.
   - Keep screenshot capture non-blocking for text and CI verification: if live Windows desktop captures are not yet committed at implementation time, omit unpopulated image links (or use clean descriptive text/caption placeholders without broken Markdown image targets) until the corresponding PNGs are added to `docs/assets/`.

4. **Bilingual Validation and Layout Compliance:**
   - Update [check_docs.py](../../scripts/docs/check_docs.py) and its unit tests under `scripts/tests/` to:
     - Allow Han characters exclusively in `README.zh-CN.md` and `docs/zh-CN/**/*.md`.
     - Continue rejecting Han characters in all English documentation, `docs/developer/`, `.grimoire/`, `crates/`, `third_party/`, and `scripts/`.
     - Validate local relative file links and heading anchors across both English and `zh-CN` files.
     - Enforce 1:1 relative-path parity between the external English documentation set (`README.md`, `docs/README.md`, `docs/app/**/*.md`, `docs/widget/**/*.md`, `docs/terminal/**/*.md`) and its `zh-CN` mirror (`README.zh-CN.md`, `docs/zh-CN/README.md`, `docs/zh-CN/app/**/*.md`, `docs/zh-CN/widget/**/*.md`, `docs/zh-CN/terminal/**/*.md`).
   - Update [check_examples.py](../../scripts/docs/check_examples.py) (and its unit tests if present) so Rust examples in `docs/zh-CN/widget/**/*.md` and `docs/zh-CN/terminal/**/*.md` are verified alongside the English trees.
   - Maintain full compliance with [check_layout.py](../../scripts/ci/check_layout.py) ([ADR 0112](../adr/0112-standardized-repository-file-layout.md)) without weakening any repository layout rule.

## Solution

Organize the repository documentation cleanly into three bounded zones:

1. **External Bilingual Documentation (`en` canonical + `zh-CN` 1:1 mirror):**
   - Root landing pages: `README.md` and `README.zh-CN.md`.
   - External documentation hub: `docs/README.md` and `docs/zh-CN/README.md`.
   - End-user guides: `docs/app/` and `docs/zh-CN/app/`.
   - Embedder guides: `docs/widget/`, `docs/terminal/`, `docs/zh-CN/widget/`, and `docs/zh-CN/terminal/`.
   - Shared media: `docs/assets/`.
2. **English-Only Crate Entry Points (`crates/*/README.md`):**
   - Retain English-only Cargo crate READMEs for `harbor-widget` and `harbor-terminal` with direct links to `docs/widget/` and `docs/terminal/`.
3. **English-Only Internal & Contributor Records (`docs/developer/`, `.grimoire/`, `third_party/`):**
   - House internal architecture, profiling, roadmap, progress, developer wrapper scripts (`run_harbor.ps1`, `test_cargo.ps1`, `fetch_wasdk.ps1`), and the relocated `docs/developer/design-system.md` draft here.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Locale mirror contract | External EN docs (`README.md`, `docs/{README,app,widget,terminal}`) <-> `zh-CN` mirror (`README.zh-CN.md`, `docs/zh-CN/...`) | Identical relative paths, synchronized feature coverage, top-of-page switcher links without Han chars in EN files | 1:1 bilingual parity ready for GitHub browsing or static docs-site ingestion |
| Markdown validator | [check_docs.py](../../scripts/docs/check_docs.py) -> CI (`windows-quality-gates.yml`) | Locale-scoped Han policy, local links, heading fragments, and EN/`zh-CN` parity | Deterministic pass/fail verification of language boundaries, links, anchors, and mirror completeness |
| Rust example runner | [check_examples.py](../../scripts/docs/check_examples.py) -> CI (`windows-quality-gates.yml`) | Valid `rust` / `rust,no_run` fences in EN and `zh-CN` `widget/` + `terminal/` trees and crate READMEs | Compilation and execution verification of embedded library examples in both languages |
| Layout guard | [check_layout.py](../../scripts/ci/check_layout.py) -> CI (`windows-quality-gates.yml`) | Top-level allowlist, `docs/` root-`README.md`-only invariant | Zero layout regressions from `README.zh-CN.md`, `docs/zh-CN/**`, `docs/assets/**`, or relocated `design-system.md` |
| Audience boundary | External docs (`README*`, `docs/{app,widget,terminal}`) <-> Internal docs (`docs/developer/`) | User/embedder guides free of internal verification tables, `huacnlee/cargo` dev scripts, and draft specs | Clear separation between product documentation and contributor internals |

## End-to-End Tests

### Bilingual parity and locale policy enforcement
- **Given:** The complete external English tree, its 1:1 `zh-CN` mirror, and English-only internal docs.
- **When:** `python scripts/docs/check_docs.py` runs in working-tree and `--staged` modes.
- **Then:** The check passes with exit code `0`; introducing a Han character into `README.md`, `docs/app/*.md`, `docs/developer/*.md`, or `.grimoire/**/*.md`, omitting a `zh-CN` mirror file, adding an orphaned `zh-CN` file, or breaking any local link/anchor causes a non-zero exit with a specific diagnostic.

### Rust documentation examples compile across both locales
- **Given:** `docs/widget/`, `docs/terminal/`, `docs/zh-CN/widget/`, `docs/zh-CN/terminal/`, and crate READMEs containing Rust code fences.
- **When:** `python scripts/docs/check_examples.py --include-readmes` runs.
- **Then:** All Rust examples across both English and `zh-CN` trees plus the crate READMEs compile and run (for non-`no_run` fences) cleanly with exit code `0`.

### Repository layout compliance
- **Given:** `README.zh-CN.md` at the repo root, `docs/zh-CN/...`, `docs/assets/...` (if populated), and `docs/developer/design-system.md` relocated from `docs/app/design-system.md`.
- **When:** `python scripts/ci/check_layout.py` runs.
- **Then:** The layout guard passes with exit code `0` without altering the top-level allowlist or `docs/` root-`README.md`-only rule.

### External user and embedder navigation walkthrough
- **Given:** A new terminal user or Rust embedder landing on either [README.md](../../README.md) or `README.zh-CN.md`.
- **When:** They follow navigation links in their chosen language to installation/releases, getting started, configuration, commands, panes, shell workflows, troubleshooting, `widget/`, and `terminal/` guides.
- **Then:** Every target loads in the selected language within 1-2 clicks, contains no outdated claims (such as missing Kitty protocols) or internal `huacnlee/cargo`/WASDK noise, and provides a working language switcher back to the counterpart locale.

### Visual asset link integrity
- **Given:** Any committed PNG screenshots under `docs/assets/` (or deferred capture when `docs/assets/` is not yet populated).
- **When:** `python scripts/docs/check_docs.py` validates Markdown image links in `README.md`, `README.zh-CN.md`, and `docs/`.
- **Then:** Zero broken image links or non-deliverable local asset paths are reported.

## Decisions

- **Choice:** Use subdirectory locale mirroring (`README.zh-CN.md` and `docs/zh-CN/`) in GitHub-native Markdown rather than suffix mirroring, English-only docs, or an immediate static site generator.
  - **Reason/source:** User selection in `/grimoire-refine` (2026-12-17) and [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md); preserves canonical English URLs, complies with [ADR 0112](../adr/0112-standardized-repository-file-layout.md), and keeps future static-site migration low-cost.
- **Choice:** Rewrite and translate all external user and Rust library guides (`README`, `docs/app/`, `docs/widget/`, `docs/terminal/`) while keeping `docs/developer/`, `.grimoire/`, `third_party/`, and `crates/*/README.md` English-only.
  - **Reason/source:** User selection in `/grimoire-refine` (2026-12-17) and [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md); keeps external audiences focused and avoids unnecessary translation churn on internal engineering records.
- **Choice:** Use ASCII-safe language switcher labels (e.g., `English | Chinese (zh-CN)`) on English pages.
  - **Reason/source:** Allows [check_docs.py](../../scripts/docs/check_docs.py) to retain strict zero-Han enforcement on all English Markdown files without per-line exceptions.
- **Choice:** Define a `docs/assets/` screenshot manifest without blocking text/CI completion on manual Windows desktop captures.
  - **Reason/source:** User selection in `/grimoire-refine` (2026-12-17); decouples documentation restructuring and CI verification from interactive screenshot capture.

## Test Plan

- `python scripts/docs/check_docs.py` (and `python scripts/docs/check_docs.py --staged`)
- `python scripts/ci/check_layout.py`
- `python -B -m unittest discover -s scripts/tests -v`
- `python scripts/docs/check_examples.py --include-readmes`

## Out of Scope

- Deploying a static documentation site (VitePress, Docusaurus, mdBook) or GitHub Pages workflow in this spec.
- Translating `docs/developer/`, `.grimoire/`, `third_party/`, or `crates/*/README.md` into Chinese.
- Building automated screenshot capture harnesses or blocking documentation acceptance on manual Windows desktop screenshots.
- Publishing `harbor-widget` or `harbor-terminal` crates to crates.io.

## Future Evolution

- Mount `docs/` and `docs/zh-CN/` into a static documentation site (such as VitePress or Docusaurus) with localized search and versioned release docs once Harbor moves beyond initial preview releases.
