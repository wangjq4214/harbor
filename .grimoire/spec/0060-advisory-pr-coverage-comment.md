# Advisory PR Test Coverage Comparison Comment

**Spec ID:** 0060
**Status:** Testing
**Date:** 2026-12-12
**Sources:**
- User refinement session (2026-12-12): same-run base vs candidate coverage delta, default `--workspace` test scope, independent advisory sticky PR comment, Spec-only endpoint
- [ADR 0104](../adr/0104-advisory-performance-report-in-a-single-pr-comment.md) (Advisory performance report in a single PR comment)
- [PR performance workflow](../../.github/workflows/pr-performance.yml) and [PR performance comment workflow](../../.github/workflows/pr-performance-comment.yml)
- [Performance report](../../scripts/ci/performance_report.py) and [Performance comment publisher](../../scripts/ci/publish_performance_comment.py)
- [Windows quality gates](../../.github/workflows/windows-quality-gates.yml)

## Requirements

### R1 — Same-Run Base vs Candidate Coverage Delta

- Trigger on `pull_request` targeting `main`.
- Measure both the exact PR base revision (`github.event.pull_request.base.sha`) and the PR candidate merge commit in the same `windows-latest` workflow run.
- Compute exact workspace-total and per-crate test coverage percentages and exact deltas (`candidate - base`) without relying on cross-run `main` baseline caches or external coverage services.

### R2 — Default Workspace Test Scope

- Execute only Harbor's default `--workspace` test suite with pinned ConPTY runtime staged beside Cargo test executables (excluding `#[ignore]` `gpu::`, `pty::`, `native::`, and `perf::` suites) so runs remain deterministic and within GitHub runner budgets.
- State the measured scope explicitly in the rendered PR comment so readers do not conflate default-suite coverage with offscreen GPU, ConPTY, or native-desktop coverage.

### R3 — Two-Workflow Untrusted / Trusted Security Boundary

- Mirror the security separation established in [ADR 0104](../adr/0104-advisory-performance-report-in-a-single-pr-comment.md):
  1. **Measurement workflow (`.github/workflows/pr-coverage.yml`):** runs on `pull_request` with `permissions: contents: read` only; builds and tests `baseline` and `candidate`, validates numeric bounds, and uploads a bounded structured JSON artifact (`pr-coverage-data-<attempt>` containing `report.json`, `retention-days: 1`). PR code never receives comment-write permissions.
  2. **Publisher workflow (`.github/workflows/pr-coverage-comment.yml`):** runs on `workflow_run` for `PR coverage` (`runs-on: ubuntu-latest`, `permissions: contents: read, actions: read, pull-requests: write`), checks out `default_branch` only, never executes PR scripts or renders raw PR-supplied Markdown, validates the bounded JSON schema, PR association, commit SHAs, and run/attempt identity against the GitHub REST API, and rejects stale SHAs, stale attempts, or oversized/malformed artifacts.

### R4 — Independent Advisory Sticky PR Comment

- Maintain one independent sticky PR comment per pull request identified by `<!-- harbor-coverage:v1 run=<run_id> number=<run_number> attempt=<attempt> -->` (distinct from `<!-- harbor-performance:v1 ... -->`).
- Create the comment when absent and update it in place on subsequent pushes or reruns.
- Keep coverage reporting strictly informational (advisory): coverage drops, build failures, or comment publication failures must never enforce a numeric threshold or block the required `Windows quality gates` check.

### R5 — Failure Transparency and Bounded Data

- If `baseline` or `candidate` fails to build or collect coverage, emit explicit typed failure states in `report.json` (never raw compiler/test stdout or arbitrary Markdown) so the trusted publisher renders a clear unavailable/failed status in the sticky comment without exposing untrusted text.

## Solution

Add a pair of Windows measurement and trusted comment-publisher workflows mirroring `pr-performance.yml` and `pr-performance-comment.yml`:

- **Measurement script (`scripts/ci/coverage_report.py`):** Stages pinned ConPTY runtimes for both `baseline` and `candidate` checkouts, runs instrumented `--workspace` default tests (reversible assumption: `cargo-llvm-cov` with `llvm-tools-preview` emitting structured JSON summaries), aggregates workspace total and per-crate metrics, validates finite bounded numbers/SHAs, and writes `target/pr-coverage/report.json`.
- **Publisher script (`scripts/ci/publish_coverage_comment.py`):** Mirrors `scripts/ci/publish_performance_comment.py` with HTTPS-only redirect validation, a bounded artifact archive size limit (`256 KiB`), strict schema and SHA/run/attempt checks against the GitHub API, serialized per-branch concurrency (`cancel-in-progress: false`), and trusted Markdown rendering for the `<!-- harbor-coverage:v1 ... -->` sticky comment.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Measurement orchestration | `.github/workflows/pr-coverage.yml` → `scripts/ci/coverage_report.py` | Checked-out `baseline` and `candidate` trees, PR base/head/merge SHAs, staged ConPTY | Bounded structured `report.json` with per-crate & total metrics or typed failure status |
| Untrusted-to-trusted handoff | `pr-coverage.yml` → `pr-coverage-comment.yml` | 1-day `pr-coverage-data-<attempt>` zip artifact (`report.json` only, `<= 256 KiB`) | Isolated boundary with zero PR code execution on the privileged runner |
| Sticky comment publisher | `scripts/ci/publish_coverage_comment.py` → GitHub REST API | `default_branch` checkout, verified PR/run/SHA identity, validated `report.json` | Single created/updated `<!-- harbor-coverage:v1 ... -->` PR comment |
| Advisory isolation | `pr-coverage.yml` ⟂ `windows-quality-gates.yml` | Separate workflow definitions | Informational reporting independent of required merge gates |

## End-to-End Tests

### E1 — Initial PR Run Creates Independent Coverage Sticky Comment
- **Given:** A pull request targeting `main` with no prior `<!-- harbor-coverage:v1 ... -->` comment (with or without an existing `PR performance` comment).
- **When:** `PR coverage` completes on `windows-latest` and triggers `PR coverage comment` on `ubuntu-latest`.
- **Then:** Exactly one advisory coverage comment is created showing base/candidate workspace totals, per-crate coverage percentages, exact deltas, measured `--workspace` default scope, and commit SHAs, without altering any `PR performance` comment.

### E2 — Subsequent Push / Rerun Updates In Place and Rejects Stale Runs
- **Given:** An existing `<!-- harbor-coverage:v1 ... -->` comment on a PR.
- **When:** A newer commit pushes (or an older run/attempt finishes late).
- **Then:** Newer runs update the existing comment in place; stale SHAs or lower run/attempt numbers are rejected without overwriting newer published results.

### E3 — Fork PR Security Boundary and Payload Validation
- **Given:** A pull request from a fork where PR workflow code is untrusted.
- **When:** `PR coverage` produces an oversized archive, unexpected archive entries, non-schema fields, or raw Markdown/HTML in failure strings.
- **Then:** `PR coverage` holds only `contents: read`; `PR coverage comment` executes only `default_branch` scripts and rejects the invalid artifact without posting injected Markdown or failing `Windows quality gates`.

### E4 — Partial or Build Failure Transparency
- **Given:** A PR where `baseline` or `candidate` instrumented tests fail to compile or fail during execution.
- **When:** `coverage_report.py` finishes and uploads `report.json`.
- **Then:** Typed unavailable/failed status is rendered in the `<!-- harbor-coverage:v1 ... -->` comment cleanly, and `Windows quality gates` remains unaffected.

## Decisions

- **Same-run base vs candidate exact delta:** Confirmed by user (2026-12-12); prioritizes exact per-PR comparison over single-run speed, matching `pr-performance.yml`.
- **Default `--workspace` test suite scope:** Confirmed by user (2026-12-12); excludes `#[ignore]` `gpu::`, `pty::`, `native::`, and `perf::` suites for deterministic runner duration.
- **Independent advisory sticky comment with two-workflow security model:** Confirmed by user (2026-12-12); reuses [ADR 0104](../adr/0104-advisory-performance-report-in-a-single-pr-comment.md) `pull_request` + `workflow_run` isolation with no numeric coverage threshold or merge gate.

### Explicit Reversible Implementation Assumptions

- **Coverage tooling:** Use `cargo-llvm-cov` with the Rust `llvm-tools-preview` component on `windows-latest` to generate JSON coverage summaries (`lines` as the primary displayed percentage, optionally accompanied by `regions`/`functions`), with `CARGO_SHARE_WORKSPACE_UNITS=0` if needed alongside `scripts/dev/conpty_staging.ps1`.
- **Artifact bound:** Retain a `256 KiB` archive cap (`MAX_BYTES`) and 1-day retention matching `scripts/ci/publish_performance_comment.py`.

## Test Plan

- **Python unit tests (`python -B -m unittest discover -s scripts/tests -v`):**
  - `scripts/tests/test_coverage_report.py`: JSON parsing/aggregation, delta math, typed failure status, and bounded schema validation.
  - `scripts/tests/test_publish_coverage_comment.py`: sticky comment create vs update, `<!-- harbor-coverage:v1 ... -->` marker independence from `harbor-performance:v1`, stale SHA/run/attempt rejection, and oversized/malformed artifact rejection.
- **Documentation & layout checks:** `python scripts/docs/check_docs.py` and `python scripts/ci/check_layout.py`.
- **Live GitHub Actions check (post-merge to default branch):** Confirm `pr-coverage.yml` + `pr-coverage-comment.yml` end-to-end execution on a real PR (cannot be inferred from local unit tests alone).

## Out of Scope

- Minimum coverage thresholds, regression-blocking merge gates, or modifying `windows-quality-gates.yml`.
- Instrumenting `#[ignore]` `gpu::`, `pty::`, `native::`, or `perf::` test suites in the automatic PR coverage job.
- Cross-run `main` baseline cache/artifact storage or third-party coverage services (e.g., Codecov, Coveralls).
- Merging coverage tables into the `PR performance` comment.

## Future Evolution

- If running instrumented `--workspace` tests twice per PR approaches runner timeout limits, switch to caching `main`-branch baseline summaries on push and comparing PR runs against the cached `main` baseline.
- If `harbor-pty` or GPU renderer coverage tracking is needed later, add an opt-in or separate scheduled coverage job.
