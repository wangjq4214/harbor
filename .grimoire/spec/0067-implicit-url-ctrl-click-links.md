# Implicit `http`/`https` URL Detection with Ctrl+Click

**Spec ID:** 0067
**Status:** Draft
**Date:** 2026-12-20
**Sources:** GitHub Issue #268 (`Implicit http/https URL detection with Ctrl+Click and local-only file URI policy`), GitHub Issue #283 (JS plugin system owning deferred `path:line[:col]`), [ADR 0034](../adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md), [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md)

## Requirements

- Detect bare `http://` and `https://` URLs inside the currently visible terminal viewport without requiring explicit OSC 8 markup.
- Trim common surrounding/trailing punctuation and unmatched closing delimiters at URL boundaries so adjacent prose punctuation does not corrupt detected targets.
- Scan consecutive visible soft-wrapped rows as one logical line via `TerminalSnapshot.wrapped`. Never perform unbounded full-history link scanning.
- Show an underline hover highlight and `CursorShape::Pointer` (hand cursor) for implicit URLs **only on Ctrl+hover**, and request activation **only on Ctrl+Click** (primary button with Ctrl held).
- Preserve [ADR 0034](../adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md) for explicit OSC 8 hyperlinks: direct primary-button click activates without Ctrl, hover shows `CursorShape::Pointer`, and explicit OSC 8 links take precedence over implicit URL matches on the same cell.
- Do not let implicit URL detection interfere with plain hover, plain click, drag selection, scrollbar interactions, or VT mouse reporting.
- Enforce the host-authorized URI/path security policy before invoking the OS launcher:
  - Retain the ASCII scheme allowlist (`http`, `https`, `mailto`, `file`).
  - Reject remote `file://remotehost/...` URIs and UNC paths (`\\server\share`) before calling `ShellExecuteW("open", ...)`.
- Update user documentation for the delivered implicit Ctrl+Click URL behavior and local-only `file:` URI security boundaries.

## Solution

Keep URL extraction strictly bounded to the visible `TerminalSnapshot` (including visible soft-wrapped logical lines via `wrapped`), track hovered URL spans separately from explicit cell attributes, expose dynamic hover cursor state from `ExternalSurface` to the widget runtime, route activation through the existing `HostEffectDto::OpenHyperlink` host boundary, and tighten `src/hyperlink.rs` to block remote `file:` URIs and UNC paths before calling `ShellExecuteW`.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Visible-viewport URL extraction & hover state | `harbor-terminal` (`crates/harbor-terminal/src/pointer.rs`, `render/decoration.rs`, URL extractor) | Visible `TerminalSnapshot` (with `wrapped`), pointer position, Ctrl modifier, active OSC 8 cell check | Bounded visible-span URL match, hover underline range distinct from persistent OSC 8 underlines, and activation target (OSC 8 prioritized over implicit URL) without altering drag selection or VT mouse reporting |
| Dynamic pointer cursor | `harbor-widget` (`crates/harbor-widget/src/widgets/external_surface.rs`) | Current hover cursor state from the embedded terminal surface | Dynamic `pointer_cursor()` returning `CursorShape::Pointer` when hovering an explicit OSC 8 link or Ctrl-hovering an implicit URL, otherwise default |
| Effect transport | `harbor-ipc` / `harbor-server` / `harbor-app` (`crates/harbor-app/src/terminal_view.rs`, `HostEffectDto::OpenHyperlink`) | Activated URL or OSC 8 target | Delivers activation target to the host via existing `HostEffectDto::OpenHyperlink` |
| Host URI/path authorization & launch | `harbor` host (`src/hyperlink.rs`) | Requested URI | Enforces ASCII scheme allowlist (`http`, `https`, `mailto`, `file`) and rejects remote `file://remotehost/...` URIs and UNC paths (`\\server\share`) before calling `ShellExecuteW("open", ...)` |
| User documentation | `docs/` | Delivered behavior and security limits | Documents Ctrl+hover / Ctrl+Click bare URLs, OSC 8 direct-click precedence, and local-only `file:` URI enforcement |

## End-to-End Tests

### Bare URL Ctrl+hover, boundary trimming, and Ctrl+Click
- **Given:** The visible viewport contains bare `http://` and `https://` URLs adjacent to trailing punctuation or enclosing parentheses (for example, `(https://example.test/a).`).
- **When:** The user moves the pointer over the URL with Ctrl held and performs Ctrl+Click.
- **Then:** Ctrl+hover shows an underline highlight limited to the trimmed URL cells and `CursorShape::Pointer`; Ctrl+Click dispatches the trimmed URL (`https://example.test/a`) through the host hyperlink opener.

### Soft-wrapped URL across visible rows
- **Given:** A bare `https://` URL wraps across consecutive visible rows marked soft-wrapped in `TerminalSnapshot.wrapped`.
- **When:** The user Ctrl+hovers and Ctrl+Clicks either visual segment of the wrapped URL.
- **Then:** The full logical URL span across the visible wrapped rows is underlined, `CursorShape::Pointer` is shown, and Ctrl+Click requests activation of the joined URL.

### Explicit OSC 8 precedence and direct-click preservation
- **Given:** A cell carries an explicit OSC 8 hyperlink whose visible text also matches a bare `http://`/`https://` URL.
- **When:** The user hovers without Ctrl and clicks with the primary button without Ctrl.
- **Then:** Hover shows `CursorShape::Pointer`, and plain primary-button click activates the explicit OSC 8 target directly per [ADR 0034](../adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md) rather than the implicit match.

### Non-interference with plain hover, selection drag, and VT mouse reporting
- **Given:** The visible viewport contains a bare `https://` URL.
- **When:** The user hovers without Ctrl, clicks without Ctrl, drags to select text across the URL, or interacts while VT mouse reporting is active.
- **Then:** Plain hover shows no implicit underline or pointer cursor; plain click, drag selection, and VT mouse-reporting events do not activate the implicit URL.

### Host security policy rejects disallowed schemes and remote/UNC `file:` targets
- **Given:** Activation requests contain a disallowed scheme (e.g., `javascript:...`), a remote `file://remotehost/share/file.txt` URI, or a UNC path (`\\server\share\file.txt`).
- **When:** The host authorization policy evaluates the request before launching.
- **Then:** All disallowed schemes, remote `file:` URIs, and UNC paths are rejected before `ShellExecuteW` is invoked; no OS launcher call occurs.

## Decisions

- **Choice:** Narrow core Issue #268 to bare `http://`/`https://` URLs with Ctrl+hover underline/`CursorShape::Pointer` and Ctrl+Click; preserve direct primary-button click (with pointer cursor on hover) and precedence for explicit OSC 8 links.
  - **Reason/source:** Confirmed by the user during refine; preserves [ADR 0034](../adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md) and recorded in [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md).
- **Choice:** Enforce local-only `file:` URI and UNC rejection in `src/hyperlink.rs` before `ShellExecuteW`.
  - **Reason/source:** Required by Issue #268 and recorded in [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md).
- **Choice:** Restrict URL extraction strictly to the currently visible viewport (including visible soft-wrapped rows).
  - **Reason/source:** Explicit non-goal in Issue #268 ("no unbounded full-history link scanning"); recorded in [ADR 0126](../adr/0126-implicit-ctrl-click-links-and-local-file-uri-policy.md).
- **Choice:** Exclude `path:line[:col]` detection, OSC 7 relative-path resolution, and editor jump-to-line from core; move them to GitHub Issue #283 (JS plugin system).
  - **Reason/source:** Confirmed by the user; standalone terminals typically separate editor integration from core URL detection.

## Test Plan

- **Unit tests:** URL extraction and boundary trimming (`http://`, `https://`, punctuation, parentheses, soft-wrapped rows, OSC 8 precedence, Ctrl vs plain click/hover/drag), plus host security policy tests (scheme allowlist, remote `file://remotehost/...`, UNC `\\server\share`, launcher error propagation).
- **GPU/decoration tests (when hover underline touches rendering):**
  `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
- **Interactive Windows GUI verification evidence:** Manually verify Ctrl+hover underline + hand cursor, Ctrl+Click opening bare `http://`/`https://` URLs, OSC 8 direct click with hand cursor, and non-activation on plain click/drag; record the evidence as required by Issue #268.
- **Quality gates (from Issue #268 & repo baseline):**
  - `cargo fmt --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `python scripts/check_docs.py` (and `pwsh -NoProfile -File scripts/dev/check_quick.ps1`)

## Out of Scope

- `path:line[:col]` local file detection, OSC 7 relative path resolution, and editor jump-to-line (moved to GitHub Issue #283 JS plugin system).
- Unbounded full-history link scanning across scrollback.
- Opening remote `file:` URIs or UNC paths (`\\server\share`) as trusted local files.
- Changing [ADR 0034](../adr/0034-direct-click-host-activation-for-osc8-hyperlinks.md) direct-click semantics for explicit OSC 8 hyperlinks.

## Future Evolution

- Compiler/stack-trace `path:line[:col]` matching and structured editor jump-to-line launching will be designed and delivered via the JS plugin system tracked in GitHub Issue #283.
