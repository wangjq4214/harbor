# Windows lifecycle verification, docs, and quality gates

**Ticket ID:** T0004
**Source:** [Spec 0076](../../spec/0076-workspace-layout-and-session-restoration.md), [ADR 0132](../../adr/0132-opt-in-workspace-layout-and-session-restoration.md), GitHub Issue #250
**Status:** Done

## Goal

Capture Windows lifecycle verification evidence for workspace layout persistence and session restoration under `docs/verification/`, update user documentation strictly for implemented and evidenced behavior, and pass all required repository quality gates.

## Affected Surfaces

- `docs/verification/` (new focused verification record for Issue #250)
- `docs/app/configuration.md` and relevant workspace docs (e.g., `docs/app/panes.md` if applicable, respecting bilingual doc conventions per ADR 0120)

## Approach

- Exercise real Windows `harbor.exe` / `harbor-server.exe` lifecycle scenarios in an isolated instance (`--instance` / temp portable dir) so daily-driver state is untouched:
  - Default opt-out (`restore_session = false`) clean-slate startup.
  - Hot reattach (close window to tray → reopen) vs. cold restoration (tray Quit / `--quit-server` → relaunch) with tabs, tab groups, splits/ratios, active focus, profile launch, and validated local CWD.
  - Unexpected server termination recovering the latest debounced snapshot, and closing all tabs yielding a fresh default tab on next cold start.
  - Safe fallback when a saved directory is removed or a saved `profile_id` is removed from `config.toml` (confirm non-blocking notice).
  - Portable and Dev/NamedInstance `workspace-state.json` isolation.
- Record concrete commands, environment, observed outcomes, and any unverified boundaries under `docs/verification/`.
- Update user documentation (`docs/app/configuration.md` and related workspace docs) covering `[workspace].restore_session`, `workspace-state.json` path isolation, hot reattach vs. cold restore, and safe fallback/security invariants (no env/secrets/history replay, `broadcast_input` reset, #292 OSC 7577 not yet enabled).
- Run all repository verification gates listed in Issue #250 and `AGENTS.md`.

## Dependencies and Coordination

- **Blocked by:** `T0003` (requires full capture and cold-start restoration implementation).
- **Blocks:** none.
- **Coordination risks:** Respect ADR 0120 bilingual documentation conventions and run `scripts/dev/check_quick.ps1` (includes `check_docs.py` and `check_layout.py`).

## Acceptance

- [x] Verification record under `docs/verification/` documents Windows hot reattach vs. cold restart, debounced recovery, empty-snapshot restart, missing CWD/profile fallback, and Portable/Dev-NamedInstance isolation.
- [x] User docs accurately describe implemented and evidenced behavior only, without claiming OSC 7577 (#292) is active.
- [x] `pwsh -NoProfile -File scripts/dev/check_quick.ps1` passes (covers `cargo fmt --all -- --check`, `check_docs.py`, `check_layout.py`, lockfile checks).
- [x] `cargo clippy --all-targets --all-features -- -D warnings` passes.
- [x] `cargo test --workspace` passes.

## Out of Scope

- Implementing OSC 7577 (#292) or editing unrelated documentation.
- Updating `docs/` for unimplemented future features.
