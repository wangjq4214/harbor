# Shell-Integration Workflows

**Spec ID:** 0059
**Status:** Draft
**Date:** 2026-12-15
**Sources:** GitHub Issue #160 (parent #151), [ADR 0119](../adr/0119-shell-integration-command-anchors-and-workflows.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md), [ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md), [ADR 0094](../adr/0094-mutation-revisions-and-incremental-terminal-updates.md), [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md), [ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), and conversation refinement decisions.

## Requirements

1. **Primary-buffer bounded OSC 133 command-anchor model**
   - Build on Harbor's existing OSC 7 (`WorkingDirectoryMetadata`) and OSC 133 (`ShellIntegrationMarker::{PromptStart, PromptEnd, CommandExecuted, CommandFinished}`) parser actions without reimplementing parsing.
   - Track structured command records on the **Primary screen buffer** only (`PromptStart`/`A`, `PromptEnd`/`B`, `CommandExecuted`/`C`, `CommandFinished(Option<i32>)`/`D`), bounded to a fixed per-session ceiling of `256` records (oldest-first eviction) and remaining buildable/testable under `harbor-terminal --no-default-features` ([ADR 0045](../adr/0045-gpu-independent-terminal-core-boundary.md)).
   - Bind prompt, input, and output boundaries to `ContentAnchor` ([ADR 0042](../adr/0042-content-anchors-and-buffer-specific-resize.md)) so width resize/reflow updates logical-to-physical projections accurately and scrollback capacity eviction or `RIS` (`ESC c`) cleanly invalidates/reclaims stale command anchors.
   - Isolate alternate-screen buffers per [ADR 0102](../adr/0102-buffer-local-alternate-screen-ownership.md): full-screen TUI sessions (`vim`, `less`, `yazi`, etc.) must not mutate or pollute primary command history.

2. **Prompt and command boundary navigation**
   - Provide `PreviousPrompt` and `NextPrompt` navigation over retained primary-buffer command anchors, scrolling the viewport cleanly to reveal the target prompt/command and tracking the currently navigated command focus per session.
   - Keep navigation bounded and deterministic (clamping or wrapping/no-op cleanly at bounds without error); when a shell emits no OSC 133 markers or all anchors have been evicted, navigation degrades to a safe no-op without errors or spurious scrolling.

3. **Select and copy one command's output**
   - Provide a `CopyCommandOutput` workflow resolving its target in priority order:
     1. the command currently focused by prompt navigation or intersecting the active selection/cursor, else
     2. the most recent command (completed or currently outputting).
   - Synchronously select/highlight the resolved command's output range in the terminal viewport and copy its normalized text (reconstructing soft-wrapped/reflowed lines without injecting artificial line breaks) to the system clipboard.
   - When OSC 133 markers are absent, the targeted command produced empty/no output, or its output anchors were evicted from scrollback, fail/degrade gracefully (no-op or quiet notice) without copying stale or corrupted content.

4. **Command completion and exit status exposure**
   - Expose latest command execution/completion status (`running` after `C`, `succeeded` on `D;0`, `failed(code)` on non-zero `D;<code>`) strictly in the **tab rail or a subtle corner status badge** inside `harbor-app-ui`, composed with `harbor_widget::view!` ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md)).
   - Do **not** modify terminal-row `wgpu` rendering or add per-line terminal gutter decorations.
   - Keep the status indicator completely hidden when a session has emitted no OSC 133 metadata so unsupported shells (`cmd.exe`, unconfigured shells) remain visually clean and free of misleading indicators.

5. **Safe OSC 7 working directory inheritance for `SplitPane`**
   - Apply OSC 7 working directory inheritance for default-shell launches strictly on **`SplitPane`** (splitting an existing pane). Ordinary **`NewTab`** (`Ctrl+T`) retains the configured default directory; named session profiles retain [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) precedence (`explicit launch dir -> configured profile dir -> usable local OSC 7 -> Harbor inherited process dir`).
   - For default-shell `SplitPane`, precedence is: explicit `[shell].directory` → validated local OSC 7 directory from the source pane's session → default process directory fallback.
   - Treat shell-reported OSC 7 metadata as **untrusted**: reuse strict host-side local validation (`native_local_path` + `inspect_local_directory` semantics: reject non-local hosts/remote authorities, UNC/device paths, backslashes, control characters, `.`/`..` traversal, trailing dots/spaces, and non-existent/inaccessible paths). Metadata must never trigger command execution or arbitrary file access; missing, remote, or invalid URIs fall back cleanly without failing the split.

6. **Commands, keybindings, client-server IPC (`PROTOCOL_VERSION` 4), and verification**
   - Expose `PreviousPrompt`, `NextPrompt`, and `CopyCommandOutput` as centralized `AppCommand` variants ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md)) registered in Command Palette and configurable `[keybindings.*]` overrides, gated by `Confirmation Input Gate` ([ADR 0111](../adr/0111-in-window-liquid-glass-confirmation-overlay.md)).
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `3` to `4` ([ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)) to dispatch prompt navigation and command-output select/copy actions and carry latest command status metadata across `harbor-server` and `harbor`, enforcing exact live `SessionId` gating and preserving latest command status across GUI detach/reattach.
   - Verify with focused unit/integration tests plus real Windows runtime evidence (`docs/verification/0160-shell-integration-workflows.md`) covering an OSC 7/133-enabled shell and an unsupported fallback shell (`cmd.exe`), updating protocol/user/developer docs only for evidenced behavior.

## Solution

Deliver shell-integration workflows across four layers: (1) a GPU-free, bounded `ContentAnchor` command tracker (`CommandTracker`) and output range extractor in `harbor-terminal` primary buffers, (2) host-side OSC 7 validation for `SplitPane` in `harbor-server` plus `harbor-ipc` `PROTOCOL_VERSION` `4` commands and status DTOs, (3) `AppCommand` dispatch, default/configurable keybindings, and Command Palette entries in `harbor-app`, and (4) a `view!`-composed tab-rail or subtle corner exit-status badge in `harbor-app-ui` that stays hidden when OSC 133 metadata is absent.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Primary command tracker | `harbor-terminal::Screen` + `parser` | Validated `ShellIntegrationMarker` events (`A/B/C/D`), `ContentAnchor` lifecycle, reflow/eviction/`RIS` hooks | Bounded (`256`) primary-buffer command records, prompt-jump targets, output `ContentRange`/text extraction, latest status |
| Server split & IPC v4 | `harbor-server::workspace` ↔ `harbor-ipc` (`PROTOCOL_VERSION` 4) ↔ `harbor` | Source session OSC 7 / command actions, exact `SessionId`, `[shell].directory` config | Validated local OSC 7 directory on `SplitPane`, prompt-jump & copy-output execution, latest command status sync & reattach state |
| App command & palette dispatch | `harbor-app::command` + `keybindings` + `palette` | Key events / Command Palette selections gated by `Confirmation Input Gate` | `PreviousPrompt`, `NextPrompt`, `CopyCommandOutput` `AppCommand` dispatch and palette availability |
| Exit-status badge UI | `harbor-app-ui` (`tab_rail` / workspace badge) | `TabSnapshot` / session command status (`None`, `Running`, `Finished(Option<i32>)`) | `view!`-composed subtle tab/corner indicator hidden when OSC 133 metadata is absent |

## End-to-End Tests

### Split-pane OSC 7 inheritance vs. NewTab and untrusted URI safety
- **Given:** An active default-shell pane whose session reported a valid local OSC 7 directory (`file://localhost/C:/Projects/demo`), a remote OSC 7 URI (`file://remote-host/tmp`), or a malformed/traversal URI (`file:///C:/../../Windows`), with `[shell].directory` unset (and separately with `[shell].directory` set).
- **When:** The user invokes `SplitPane` vs. `NewTab` (`Ctrl+T`).
- **Then:** With `[shell].directory` unset and a valid local OSC 7 URI, `SplitPane` opens in `C:\Projects\demo` while `NewTab` opens in the default directory; when `[shell].directory` is set, `SplitPane` prefers `[shell].directory`; remote, traversal, or non-existent URIs never execute commands or touch arbitrary files and fall back cleanly.

### Prompt navigation and command-output select/copy across reflow and eviction
- **Given:** A primary-buffer session emitting multiple `OSC 133;A/B/C/D` command cycles, including soft-wrapped multi-line output, resize reflow, and later scrollback eviction.
- **When:** The user invokes `PreviousPrompt`, `NextPrompt`, and `CopyCommandOutput` (both while navigated to an earlier command and with no active navigation/selection).
- **Then:** Viewport scrolls to the expected prompt anchors after resize; `CopyCommandOutput` selects/highlights the navigated (or else latest) command's output range and copies unwrapped logical lines to the clipboard; evicted commands degrade gracefully without corrupt text, and alternate-screen TUI sessions leave primary command history untouched.

### Exit-status badge presentation and unsupported shell fallback
- **Given:** One session running a shell with OSC 133 integration (emitting `C`, `D;0`, `D;2`) and another running `cmd.exe` (no OSC 7 or OSC 133).
- **When:** Commands run and finish, and the user invokes prompt navigation or `CopyCommandOutput` in `cmd.exe`.
- **Then:** The OSC 133 session's tab/corner badge reflects running vs. `0` vs. non-zero exit code without altering terminal-row `wgpu` rendering; `cmd.exe` shows no badge and handles navigation/copy as clean no-ops without errors.

### Client-server detach/reattach and stale-session gating
- **Given:** A `harbor-server` session with completed OSC 133 commands and latest exit status attached to `harbor.exe`.
- **When:** `harbor.exe` detaches and later reattaches, or sends a command referencing a closed `SessionId`.
- **Then:** Reattached UI restores the latest command exit status and prompt navigation continues working over server-retained anchors; stale-session requests are rejected/ignored cleanly.

## Decisions

- **Choice:** Inherit validated local OSC 7 working directory on `SplitPane` only; keep `NewTab` (`Ctrl+T`) on the configured default directory, keep `[shell].directory` higher priority than OSC 7 for default-shell splits, and retain [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md) for named profiles.
  - **Reason/source:** Confirmed in conversation refinement; preserves predictable top-level tab starts while making pane splits context-aware and safe against untrusted shell URIs.
- **Choice:** Expose latest command completion/exit status strictly in the tab rail or a subtle corner status badge (`harbor-app-ui`), hidden when OSC 133 metadata is absent, without modifying terminal-row `wgpu` rendering.
  - **Reason/source:** Confirmed in conversation refinement; keeps the terminal viewport geometry and GPU pipeline unchanged.
- **Choice:** Resolve `CopyCommandOutput` by navigated/selected command first, else latest command, synchronously highlighting the output range and copying reflow-normalized text.
  - **Reason/source:** Confirmed in conversation refinement; gives immediate visual feedback of what was copied and integrates cleanly with prompt navigation.
- **Assumptions (explicitly reversible):**
  - Primary-buffer command history is capped at `256` records per session with oldest-first eviction (`ContentAnchor` tracking).
  - `harbor-ipc` bumps `PROTOCOL_VERSION` `3 -> 4` to synchronize navigation/copy actions and latest command status across client/server.
  - Default keybindings (e.g. `Ctrl+Shift+Up` / `Ctrl+Shift+Down` for prompt jump, configurable in `config.toml`) and exact badge visual placement (tab rail vs. pane corner) are reversible UI/config details.

## Test Plan

- **Model & parser-integration tests (`harbor-terminal --no-default-features`):**
  - `A/B/C/D;exit` state machine transitions (including partial sequences, `D` without exit code, consecutive prompts without output, and `RIS` clearing).
  - `256`-record capacity eviction, scrollback eviction invalidation, width reflow (`ContentAnchor` projection preservation), soft-wrap output copy reconstruction, and alternate-screen isolation.
  - `PreviousPrompt` / `NextPrompt` navigation boundaries and empty/unsupported-shell fallbacks.
- **Server, IPC & Host tests:**
  - Strict local OSC 7 URI validation (`native_local_path` / `inspect_local_directory` rules: remote hosts, UNC/device, traversal, missing dirs) on `SplitPane` vs. `NewTab` and `[shell].directory` precedence.
  - `harbor-ipc` `PROTOCOL_VERSION` 4 codec roundtrip, stale `SessionId` rejection, and detach/reattach latest-status preservation.
- **App & UI tests:**
  - `AppCommand` dispatch, `[keybindings.*]` override support, Command Palette registration/availability, `Confirmation Input Gate` blocking, and `harbor-app-ui` badge visibility (shown on OSC 133, hidden when absent).
- **Windows runtime evidence & quality gates:**
  - Real Windows ConPTY runtime verification (`docs/verification/0160-shell-integration-workflows.md`) with an OSC 7/133 shell and `cmd.exe`, reporting `PASS / FAIL / NOT RUN / BLOCKED` honestly.
  - `cargo fmt --all -- --check`
  - `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
  - `pwsh -NoLogo -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace`
  - `python scripts/docs/check_docs.py`
  - `python scripts/ci/check_layout.py`

## Out of Scope

- Inheriting OSC 7 working directory on ordinary `NewTab` (`Ctrl+T`).
- Per-row terminal gutter indicators or modifying `wgpu` terminal cell rendering for OSC 133 markers.
- Zero-configuration shell profile script injection into user shells (`pwsh`/`bash`/`zsh`).
- Treating remote/SSH OSC 7 URI paths as local Windows directories or triggering command execution / arbitrary file access from metadata.
- Reimplementing OSC 7 or OSC 133 byte-level VT parsing.
