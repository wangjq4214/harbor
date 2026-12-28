# Bilingual External Documentation Architecture

**Status:** Active
**Date:** 2026-12-17
**Applies to:** `docs/`, `README.md`, `README.zh-CN.md`, `scripts/docs/check_docs.py`, `scripts/docs/check_examples.py`
**Enforced by:** `scripts/docs/check_docs.py`, `scripts/docs/check_examples.py`, `scripts/tests/test_check_docs.py`
**Revisit when:** Public documentation adds another locale, adopts a static site generator layout, or drops 1:1 zh-CN parity.

## Context

Harbor is preparing its first public Windows release (`v0.1.0`). Today, [README.md](../../README.md) and [docs/app/README.md](../../docs/app/README.md) mix internal engineering details (such as `huacnlee/cargo` shared-cache wrappers, WASDK metadata regeneration, and draft design-system documentation) with user-facing guidance, while omitting recently delivered capabilities including the client-server and resident Windows tray architecture ([ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md)), transport-gated Kitty keyboard and static graphics protocols ([ADR 0117](./0117-transport-gated-kitty-keyboard-protocol.md), [ADR 0118](./0118-transport-gated-static-kitty-graphics.md)), shell-integration workflows ([ADR 0119](./0119-shell-integration-command-anchors-and-workflows.md)), and diagnostics export ([ADR 0113](./0113-diagnostics-crash-reporting-and-release-readiness.md)).

At the same time, [check_docs.py](../../scripts/docs/check_docs.py) currently rejects all CJK/Han characters across the entire repository, and [ADR 0112](./0112-standardized-repository-file-layout.md) (enforced by [check_layout.py](../../scripts/ci/check_layout.py)) restricts top-level directories and permits only `README.md` directly under `docs/`.

Alternatives considered:

1. **English-only documentation:** Minimizes translation overhead, but excludes Chinese-speaking external users and contributors.
2. **Co-located suffix mirroring (`*.zh-CN.md` beside English files):** Doubles file clutter inside every documentation directory and maps awkwardly to locale-prefixed static site routing.
3. **Immediate static documentation site (mdBook/VitePress + GitHub Pages):** Adds site-generator dependencies, build pipelines, and hosting configuration ahead of the first product release.
4. **Subdirectory locale mirroring in GitHub-native Markdown (Chosen):** Keeps all documentation directly readable on GitHub while providing clean locale separation and an easy migration path to a static site generator later.

## Decision

- **Audience and language boundary:** External-facing public documentation (`README.md`, `docs/README.md`, `docs/app/`, `docs/widget/`, `docs/terminal/`) is maintained in **bilingual English (`en`) and Simplified Chinese (`zh-CN`)**. Internal contributor and engineering records (`docs/developer/`, `.grimoire/`, `third_party/`) and Cargo crate READMEs (`crates/*/README.md`, which link into the public guides) remain **English-only**.
- **1:1 subdirectory mirror layout:** English public documentation retains its canonical paths (`README.md`, `docs/README.md`, `docs/app/*.md`, `docs/widget/*.md`, `docs/terminal/*.md`). Simplified Chinese counterparts live at `README.zh-CN.md` and `docs/zh-CN/` (`docs/zh-CN/README.md`, `docs/zh-CN/app/*.md`, `docs/zh-CN/widget/*.md`, `docs/zh-CN/terminal/*.md`) with identical relative paths and filenames. Shared visual assets live under `docs/assets/`. This layout satisfies [ADR 0112](./0112-standardized-repository-file-layout.md) without weakening top-level directory allowlists or the `docs/` root-`README.md`-only rule.
- **Docs-site-compatible Markdown:** Write GitHub-native Markdown with clean relative links, consistent hierarchical navigation, and top-of-page language switcher links (using ASCII-safe labels such as `English | Chinese (zh-CN)` on English pages so English-only files contain zero Han characters, and Simplified Chinese labels on `zh-CN` pages) so the tree can later be mounted in VitePress, Docusaurus, or mdBook with minimal churn.
- **Automated validation policy:**
  - [check_docs.py](../../scripts/docs/check_docs.py) permits Han characters exclusively in `README.zh-CN.md` and `docs/zh-CN/**/*.md`, continues enforcing English-only Markdown everywhere else, validates local links and heading anchors across both locales, and enforces 1:1 file parity between public English docs and their `zh-CN` mirrors.
  - [check_examples.py](../../scripts/docs/check_examples.py) compiles and tests Rust code fences across both English and `zh-CN` `widget/` and `terminal/` documentation trees (plus crate READMEs when `--include-readmes` is passed).

## Consequences

- Provides a welcoming, consistent bilingual experience for both terminal end users and Rust library embedders while preserving existing English URLs and [ADR 0112](./0112-standardized-repository-file-layout.md) layout invariants.
- Requires keeping English and `zh-CN` public documentation synchronized on every documentation update, mechanically enforced for file parity by `check_docs.py` and for Rust example parity by `check_examples.py`.
- Separates external user guides from internal engineering material: draft design docs (such as `docs/app/design-system.md`) and developer-only workflows (`huacnlee/cargo` shared-cache wrappers, WASDK binding regeneration) belong in `docs/developer/`, not in external user surfaces.
