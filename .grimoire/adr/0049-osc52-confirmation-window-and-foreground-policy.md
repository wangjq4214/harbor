# OSC 52 Foreground Policy, Write Subset, and Request Delivery

**Status:** Active
**Date:** 2026-09-30
**Applies to:** `crates/harbor-terminal/src/parser/osc52.rs`, `src/remote_session/commands.rs`, `src/remote_session/admission.rs`, `crates/harbor-app/src/confirmation.rs`
**Enforced by:** `crates/harbor-terminal/tests/osc52_contract.rs`, `crates/harbor-app-ui/src/workspace/tests/popups.rs`
**Revisit when:** OSC 52 reads become permitted or host foreground/single-pending confirmation rules change.
**Superseded in part by:** [ADR 0111](./0111-in-window-liquid-glass-confirmation-overlay.md) (replaced the independent OS confirmation window and its secondary-window focus exception with an in-window liquid-glass overlay under strict main-window-only foreground eligibility).
**Note (2026-12-30):** Command admission (`admit_action`) moved from `src/remote_session/commands.rs` into `src/remote_session/admission.rs`; confirmation dispatch remains in `src/remote_session/commands.rs`.

## Context

OSC 52 lets terminal applications write to the host clipboard. Harbor needs explicit host authorization, a strictly bounded protocol subset, and bounded pending-request delivery so background sessions, malformed payloads, or bursts cannot silently overwrite the clipboard or open unbounded dialogs.

## Decision

- **Authorization & host ownership:** Terminal parsing emits typed clipboard-write requests without performing clipboard I/O; the host revalidates the originating live session identity and foreground eligibility before writing. Default policy is foreground-allow (`allow` / `deny` / `confirm` configurable); inactive tabs, stale sessions, and background/minimized windows cannot write. OSC 52 reads remain denied.
- **Supported write subset:** Accept only `c` or empty selection, standard base64 (with or without valid padding), and valid UTF-8 without embedded NUL (within [ADR 0048](./0048-bounded-osc52-specific-clipboard-capacity.md)'s 4 MiB decoded cap). Empty decoded content clears the clipboard under identical authorization; fragmented BEL/ST framing is supported. Reject whole invalid/unsupported/over-limit requests without truncation or silent fallback to system clipboard.
- **Bounded request delivery:** In `allow` mode, retain only the latest unexecuted valid write per originating session (coalescing rather than accumulating a FIFO). In `confirm` mode, retain at most one exact pending request with bounded preview and reject additional requests rather than replacing the previewed payload; cancel on session close, tab switch, or loss of main-window focus.
- **Failure UX:** Denials and failures emit content-free diagnostics only—no extra popup windows, terminal text injection, or PTY error replies.

## Consequences

- Background tabs, non-foreground windows, and read queries cannot access or exfiltrate clipboard contents.
- Confirmation always reflects the exact admitted request and never silently swaps payloads under user review.
