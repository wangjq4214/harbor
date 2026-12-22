# `[resume]` Config, Trust Policy, Display Escaping, and State Paths

**Ticket ID:** T0002
**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Status:** Done

## Goal

Add `[resume]` TOML configuration (`policy`, `trusted_programs`, `allow_elevated`), deterministic trust evaluation integrated with `suspected_credentials`, misleading-Unicode display escaping, and isolated `resume-records.json` path helpers in `harbor-config`.

## Affected Surfaces

- `crates/harbor-config/src/lib.rs` (expose `ResumeSettings`, `ResumePolicy`, `TrustedProgramRule`, and add `resume` field to `Settings`)
- `crates/harbor-config/src/parse.rs` (parse `[resume]` with startup field-level recovery and atomic live reload rejection; warn on unknown ordinary keys; never mutate `config.toml`)
- `crates/harbor-config/src/paths.rs` (`RESUME_RECORDS_FILENAME = "resume-records.json"` and `resume_records_path_in_dir` / default helpers mirroring `tab_groups_path_in_dir`)
- `crates/harbor-config/src/project.rs` / new `crates/harbor-config/src/resume.rs` (reuse `suspected_credentials`, allowlist matcher, and misleading-Unicode display escaper)
- `crates/harbor-config/src/tests.rs` (unit tests for parsing, recovery, trust policy, credential blocking, escaping, and path isolation)

## Approach

- Define `ResumePolicy`: `Confirm` (default), `Allowlist`, `Deny`.
- Define `allow_elevated: bool` (default `false`).
- Define `trusted_programs` entries supporting explicit matching of program name/path and optional allowed argument constraints; never ship a hardcoded built-in auto-resume list.
- Always run `suspected_credentials(&argv)` before granting automatic allowlist approval: credential-bearing commands must return a warning/require confirmation even if the program matches `trusted_programs`.
- Provide a pure `escape_resume_display(&str) -> String` helper that visibly escapes bidi override/isolate controls (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E..=U+200F`), zero-width/format chars, and any residual control characters before UI presentation.
- Follow `tab_groups_path_in_dir` conventions so `resume-records.json` lives at:
  - Installed: `~/.harbor/resume-records.json`
  - Portable: `<exe-dir>/resume-records.json`
  - Debug-dev / named instance: `~/.harbor/instances/<instance-key>/resume-records.json`

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0003` (server needs `[resume]` policy, trust evaluator, and isolated `resume-records.json` path).
- **Coordination risks:** Independent of `T0001`; can run in parallel.

## Acceptance

- [ ] Default `[resume]` settings are `policy = "confirm"`, `allow_elevated = false`, `trusted_programs = []`.
- [ ] Startup recovers invalid recognized `[resume]` fields independently with diagnostics; manual/watched reload rejects the entire invalid candidate atomically without mutating `config.toml`.
- [ ] Allowlist evaluation returns auto-resume only when `policy = "allowlist"`, elevation policy permits, the command matches an explicit `trusted_programs` rule, and `suspected_credentials` is false.
- [ ] `escape_resume_display` escapes RLO/bidi overrides, zero-width/format chars, and controls deterministically while leaving ordinary ASCII/Unicode command text readable.
- [ ] `resume-records.json` path helpers isolate Installed, Portable, debug-dev, and named-instance modes identically to `tab-groups.json`.
- [ ] Unit tests in `crates/harbor-config` cover all parsing, reload, allowlist, credential-guard, escaping, and path-isolation cases.

## Out of Scope

- OSC 7577 wire parsing or token generation (`T0001`).
- Persisting or reading `resume-records.json` on disk, DACL/SID checks, or spawning `pwsh` (`T0003`).
- IPC v15 messages or confirmation UI (`T0004`).
- Automatic `config.toml` migration or hardcoded auto-resume defaults.
