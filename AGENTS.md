<!-- CODEGRAPH_START -->
## CodeGraph

In repositories indexed by CodeGraph (a `.codegraph/` directory exists at the repo root), reach for it BEFORE grep/find or reading files when you need to understand or locate code:

- **MCP tool** (when available): `codegraph_explore` answers most code questions in one call — the relevant symbols' verbatim source plus the call paths between them, including dynamic-dispatch hops grep can't follow. Name a file or symbol in the query to read its current line-numbered source. If it's listed but deferred, load it by name via tool search.
- **Shell** (always works): `codegraph explore "<symbol names or question>"` prints the same output.

If there is no `.codegraph/` directory, skip CodeGraph entirely — indexing is the user's decision.
<!-- CODEGRAPH_END -->

<!-- GRIMOIRE:START -->
## Grimoire

This project maintains shared knowledge at `.grimoire/`:

- `CONTEXT.md` — project glossary and non-obvious domain constraints (may split into `CONTEXT-[domain].md`)
- `adr/` — active architecture decision records (scan `adr/INDEX.md` first)
- `spec/` — living capability/domain specifications

Consult `adr/INDEX.md` and relevant grimoire files before making design decisions that affect project concepts, architecture, or requirements.

Explicit workflows (user-invoked only; do not auto-start):

| Need | User-invoked workflow |
| --- | --- |
| Fuzzy requirements, spec, or tickets | `grimoire-refine` |
| Coordinated implementation, QA gates, or checkpoints | `grimoire-loop` |
| Subsystem or repo-wide structural refactor | `grimoire-refactor` |
| Periodic cleanup of stale tracked `.grimoire/` docs | `grimoire-tidy` |
| Routine bounded task or direct Q&A | Plain request (no orchestrator) |
<!-- GRIMOIRE:END -->

## UI Composition

Multi-layer or conditional/looped UI trees in `harbor-app-ui` and `harbor-app` should prefer `harbor_widget::view!` (with narrow exceptions for single-node/thin `impl Component` helpers and recoverable `ChildConstructionError` handling). See `.grimoire/adr/0116-prefer-view-macro-for-application-ui-composition.md`.

## Local Verification

Before finishing code, doc, or CI changes, run the fast local gate:
- `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (runs `cargo fmt --all -- --check`, `check_docs.py`, `check_layout.py`, and version/fixture lockfile checks)

Also run scope-matched CI checks when relevant:
- Public API or README example changes: `python scripts/docs/check_examples.py --include-readmes`
- UI / renderer / theme changes: `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- Terminal / reflow / PTY changes: `./scripts/dev/test_pty.ps1`
- Debugging a CI failure: run the remaining local steps of the failing CI job, not only the first failing command.
