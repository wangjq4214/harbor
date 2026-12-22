# IPC v15 Resume Confirmation UI and Quick Save Integration

**Ticket ID:** T0004
**Source:** [Spec 0076](../../spec/0076-osc7577-program-resume-protocol.md), [ADR 0133](../../adr/0133-osc7577-program-resume-protocol-and-trust-policy.md), [ADR 0110](../../adr/0110-last-recognized-agent-launch-with-original-arguments.md), [ADR 0111](../../adr/0111-in-window-liquid-glass-confirmation-overlay.md), GitHub Issue [#292](https://github.com/wangjq4214/harbor/issues/292)
**Status:** Done

## Goal

Expose pending OSC 7577 resume records and user actions across `harbor-ipc` v15, register `app.resume-sessions` in the Command Palette, present startup and on-demand review in the existing `In-Window Confirmation Overlay` (`PopupSlot` + `Confirmation Input Gate`), and optionally prefill `Quick Save` drafts from verified local OSC 7577 records.

## Affected Surfaces

- `crates/harbor-ipc/src/lib.rs` (bump `PROTOCOL_VERSION` from `14` to `15`)
- `crates/harbor-ipc/src/protocol.rs` (token-free pending resume record DTOs with escaped preview, `argv` count, `cwd`, timestamp, credential warning, skip reason; client actions `Resume`, `ResumeAll`, `Discard`, `DiscardAll`)
- `crates/harbor-server/src/runtime.rs`, `workspace/commands.rs`, `profile_save.rs` (serve pending resume list/actions over IPC v15; optional `Quick Save` prefill from active session's verified local OSC 7577 record while preserving `ADR 0110` review/credential rules)
- `crates/harbor-app/` & `crates/harbor-app-ui/` & `src/` (`app.resume-sessions` command registration, `In-Window Confirmation Overlay` view using `harbor_widget::view!` per ADR 0116, startup prompt when pending records exist, `Confirmation Input Gate` blocking PTY input/shortcuts while active)

## Approach

- Never send `OSC7577_TOKEN` (or raw unescaped display strings) over `harbor-ipc` for UI preview; compute `escape_resume_display` on command text before rendering.
- Reuse `PopupSlot` single-slot exclusivity and `Confirmation Input Gate` (`FocusScope::modal(true)`) per `ADR 0111` — no secondary OS window.
- Surface explicit `suspected_credentials` warnings and missing-`cwd` / non-retry skip reasons clearly inside the overlay.
- On client attach/startup, trigger the confirmation overlay when pending records exist (and are not already auto-resumed by `allowlist`); allow opening/re-opening via `app.resume-sessions` in the Command Palette (`Ctrl+Shift+P`).
- Support both per-record (`Resume` / `Discard`) and bulk (`ResumeAll` / `DiscardAll`) actions.
- In `profile_save.rs`, allow a verified local OSC 7577 record on the active session to optionally prefill a `Quick Save` draft, continuing to enforce `ADR 0110` explicit review, conflict-safe write, and credential handling (never silently persisting credentials).
- Prefer `harbor_widget::view!` for multi-layer/conditional overlay UI in `harbor-app-ui` and `harbor-app` (ADR 0116).

## Dependencies and Coordination

- **Blocked by:** `T0003` (server record store, lifecycle state, and resume executor).
- **Blocks:** `T0005` (E2E tests, live `pi` verification, and final docs depend on IPC v15 and confirmation UI).
- **Coordination risks:** Bumping `PROTOCOL_VERSION` `14 -> 15` requires synchronized updates to client, server, and IPC tests.

## Acceptance

- [ ] `harbor-ipc::PROTOCOL_VERSION` is `15`, and no DTO or wire message contains `OSC7577_TOKEN`.
- [ ] On startup/attach with pending resume records (or when invoking `app.resume-sessions`), the `In-Window Confirmation Overlay` opens inside `PopupSlot` behind `Confirmation Input Gate`, displaying escaped command preview, `cwd`, timestamp, and any `suspected_credentials` warning.
- [ ] Per-record and bulk `Resume` / `Discard` actions execute cleanly, removing resumed/discarded records from pending state and `resume-records.json`.
- [ ] `Quick Save` can optionally prefill from an active session's verified local OSC 7577 record while preserving all `ADR 0110` review, comment-preserving write, and credential rules.
- [ ] Unit/codec tests cover IPC v15 round-trip serialization, token non-disclosure, and `Quick Save` prefill credential handling.

## Out of Scope

- Changing `tab-groups.json` persistence or adding `#250` layout restoration.
- Spawning secondary OS confirmation windows.
- Silent/automatic persistence of `Quick Save` presets without user confirmation.
