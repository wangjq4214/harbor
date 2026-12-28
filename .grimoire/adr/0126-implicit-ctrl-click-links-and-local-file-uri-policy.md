# Implicit Ctrl+Click URLs and Local File URI Policy

**Status:** Active
**Date:** 2026-12-20
**Applies to:** `crates/harbor-terminal/src/implicit_link.rs`, `src/hyperlink.rs`
**Enforced by:** `crates/harbor-terminal/src/implicit_link.rs`, `src/hyperlink.rs`
**Revisit when:** Implicit URLs drop the Ctrl modifier requirement, scan off-screen scrollback, or core adds path:line[:col] parsing.

## Context

GitHub Issue #268 asks Harbor to let users click bare `http://`/`https://` URLs without requiring explicit OSC 8 markup, while enforcing the host's URI/path security policy and avoiding unbounded full-history link scanning. Compiler/stack-trace `path:line[:col]` detection and editor jump-to-line depend on editor integration and custom matching rules; that scope is excluded from core and deferred to the JS plugin system (GitHub Issue #283).

Existing behavior establishes two constraints:
- [ADR 0034](./0034-direct-click-host-activation-for-osc8-hyperlinks.md) activates explicit OSC 8 hyperlinks on direct primary-button click without Ctrl and leaves target opening to the host (`src/hyperlink.rs`).
- The host URI allowlist (`http`, `https`, `mailto`, `file`) does not yet reject remote `file://remotehost/...` URIs or UNC paths (`\\server\share`).

Harbor needs a durable boundary for implicit URL gestures, viewport scanning, and local-only `file:` URI enforcement that preserves ADR 0034 and keeps core minimal.

## Decision

- **Ctrl+hover and Ctrl+Click for implicit URLs; preserve ADR 0034 for OSC 8:** Implicit `http://`/`https://` URLs display a hover underline highlight and `CursorShape::Pointer` only during Ctrl+hover, and activate only on Ctrl+Click. Explicit OSC 8 hyperlinks retain direct primary-button activation without Ctrl, show `CursorShape::Pointer` on hover, and take precedence over implicit URL matches on the same cell.
- **Visible-viewport-only scanning:** Implicit URL extraction scans only the currently visible viewport (including visible soft-wrapped logical lines via `TerminalSnapshot.wrapped`). Unbounded full-history link scanning is forbidden.
- **Local-only `file:` URI and UNC security policy:** Host authorization retains the ASCII scheme allowlist (`http`, `https`, `mailto`, `file`) and rejects remote `file://remotehost/...` URIs and UNC paths (`\\server\share`) before invoking `ShellExecuteW`.
- **Exclude `path:line[:col]` from core:** Compiler/stack-trace `path:line[:col]` detection, OSC 7 relative path resolution, and editor jump-to-line are excluded from core and deferred to GitHub Issue #283 (JS plugin system).

## Consequences

- Ordinary hovering, plain clicking, drag selection, and VT mouse reporting cannot accidentally highlight or open implicit URLs, while explicit OSC 8 links keep direct-click usability.
- Remote `file:` URIs and UNC paths are blocked before invoking the OS launcher, closing the host-policy gap referenced by Issue #268.
- Scanning cost remains bounded by the visible viewport even when scrollback is large.
- Core avoids filesystem probing, OSC 7 relative-path coupling, and editor configuration templates; `path:line[:col]` workflows move to the future JS plugin API (#283).
