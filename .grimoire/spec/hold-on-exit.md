# Configurable Hold-on-Exit Pane State and One-Key Restart

**Updated:** 2027-01-01
**Sources:** [Issue #321](https://github.com/wangjq4214/harbor/issues/321) (Parent: [Issue #272](https://github.com/wangjq4214/harbor/issues/272)), User clarification conversation (2027-01-01, A1–A4), User UI refinement conversation (2027-01-01, A1–A3), [lib.rs](../../crates/harbor-config/src/lib.rs), [shell.rs](../../crates/harbor-config/src/parse/shell.rs), [profiles.rs](../../crates/harbor-config/src/profiles.rs), [lib.rs](../../crates/harbor-pty/src/lib.rs), [session.rs](../../crates/harbor-terminal/src/terminal/session.rs), [lib.rs](../../crates/harbor-ipc/src/lib.rs), [topology.rs](../../crates/harbor-ipc/src/protocol/topology.rs), [session.rs](../../crates/harbor-ipc/src/protocol/session.rs), [dispatch.rs](../../crates/harbor-server/src/runtime/dispatch.rs), [workspace.rs](../../crates/harbor-server/src/workspace.rs), [session.rs](../../crates/harbor-server/src/workspace/session.rs), [panes.rs](../../crates/harbor-server/src/workspace/panes.rs), [control.rs](../../crates/harbor-server/src/workspace/control.rs), [command.rs](../../crates/harbor-app/src/command.rs), [registry.rs](../../crates/harbor-app/src/command/registry.rs), [appearance.rs](../../crates/harbor-app-ui/src/appearance.rs), [workspace.rs](../../crates/harbor-app-ui/src/workspace.rs), [pane_overlays.rs](../../crates/harbor-app-ui/src/workspace/pane_overlays.rs)
**ADRs:** [ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md), [ADR 0106](../adr/0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md), [ADR 0136](../adr/0136-split-pane-source-shell-inheritance-and-wsl-git-bash-paths.md), [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md), [ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md), [ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md), [ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)

## Requirements

1. **Configurable exit behavior (`harbor-config`):**
   - Add `ExitBehavior` with values `"close"`, `"hold"`, and `"hold_on_error"` (default `"close"`) on `[shell].exit_behavior`.
   - Allow optional per-profile override on `[profiles.<id>].exit_behavior` (matching the existing `Option<bool>` inheritance pattern on `integration` in [profiles.rs](../../crates/harbor-config/src/profiles.rs)); when omitted, inherit `[shell].exit_behavior`.
   - Default `"close"` preserves existing close-on-exit behavior with zero behavioral change unless explicitly configured.
   - Invalid values follow existing startup fallback and strict atomic live-reload validation rules ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)).
   - Live reload of `exit_behavior` applies to subsequent process exits only; it never retroactively closes or alters panes that are already held in an exited state.

2. **Server-owned held-exited pane lifecycle (`harbor-server`):**
   - In `handle_pty_exited` ([dispatch.rs](../../crates/harbor-server/src/runtime/dispatch.rs)), drain any remaining buffered PTY output first, read `Terminal::shell_exit_code()` (`Option<u32>`, backed by `PtyControl::process_exit_code()`), and evaluate the session's effective `ExitBehavior`:
     - `close`: remove the pane via existing `remove_session_pane` behavior.
     - `hold`: transition the pane/session into a held-exited state recording `Option<u32>` exit code instead of removing the pane.
     - `hold_on_error`: remove the pane when the exit code is `Some(0)`; transition into the held-exited state when the exit code is nonzero (`Some(code)` where `code != 0`) or unknown (`None`).
   - Retain the session's terminal buffer (scrollback, viewport, selection, and OSC 133 command anchors) in read-only inspectable state while retiring active PTY I/O cleanly (no further PTY writes and no pending resize-retry loops).
   - Retain the session's launch configuration snapshot (`ShellCommand`, `profile_id`, and `is_resumed_session` / project recipe provenance) on `ServerSession` so the pane can be restarted in place without losing its launch intent.
   - Preserve split layout stability: held-exited panes remain in the tab's `PaneTree` at their exact position and split ratio until restarted or explicitly closed.

3. **In-place one-key restart and CWD semantics (`harbor-server` / `harbor-app` / `harbor-app-ui`):**
   - Restarting a held-exited pane preserves its `pane_id`, `PaneTree` position, and split ratio, and replaces its backing `session_id` with a newly spawned `ServerSession` carrying a fresh, clean terminal buffer.
   - Reuse the session's original launch configuration snapshot (`ShellCommand`, `profile_id`, and provenance).
   - Resolve the restart working directory by preferring the session's last known validated local CWD (`OSC 9;9` / `OSC 7`, per [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md) and [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md)) and falling back to the initial launch directory when no usable local CWD is known.
   - If restart spawning fails (for example, missing executable or invalid directory), keep the pane in the held-exited state with its previous output intact and surface a visible error notice without destroying the pane.
   - Keyboard and command triggers:
     - When a held-exited pane is focused and no modal popup (`PopupSlot`), search bar, or Vi Copy Mode is active, pressing `Enter` restarts the pane in a single keystroke; ordinary typing does not accidentally close the pane or write to the dead PTY.
     - Register a palette-visible `pane.restart` command (`AppCommand::Pane(PaneCommand::Restart)` targeting the focused pane, plus parameterized `PaneCommand::RestartPane(PaneBinding)` for floating pill clicks), enabled only when the target pane is in the held-exited state ([ADR 0040](../adr/0040-application-command-dispatch-and-keybinding-precedence.md), [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md)).
     - Closing a held-exited pane uses the standard `pane.close` command/keybinding or the floating pill's **Close** icon button.

4. **Exited pane floating Liquid Glass pill and read-only inspection (`harbor-app-ui`):**
   - Render a **bottom-center floating Liquid Glass pill** (`Align::BOTTOM_CENTER`, inset from the bottom edge inside the pane's overlay `Stack`) rather than a full-width docked bottom bar, keeping the terminal surface full-height and avoiding conflict with top-center `PaneHoverPill`, `Maximized`, and `Broadcast` pills.
   - **Material & degradation:** Reuse `GlassAppearance::pane_pill_for(terminal_overlay_appearance(appearance, terminal_palette.background))` so hardware GPUs render the unified iOS 27 Liquid Glass optics over the shared Mipmap blur pyramid with zero nested glass, while WARP / `reduced_transparency` / `HighContrast` degrade automatically to zero-pass opaque high-contrast pills ([ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)).
   - **Compact content hierarchy** (single pill capsule, no bulky rectangular dialog buttons):
     - semantic status indicator (`tokens.status_success` for exit `0`; `tokens.status_error` / `tokens.warning` for nonzero or unknown exit code) paired with a concise label (`Exited · 0`, `Exited · N`, or `Exited` when unavailable),
     - subtle vertical divider (`Separator::vertical()` with `tokens.divider`),
     - circular **Restart** `IconButton` (`LucideIcon::RotateCw`, `PaneCommand::RestartPane(binding)`) with the `Enter` hint in its hover tooltip (no inline keycap badge) and light translucent hover wash, and
     - circular **Close** `IconButton` (`LucideIcon::X`, `PaneCommand::ClosePane(binding)` with `"Close pane"` tooltip) tinting red (`tokens.status_error`) on hover/press.
   - Compose the floating pill using `harbor_widget::view!` and `Application Appearance Mode` tokens ([ADR 0116](../adr/0116-prefer-view-macro-for-application-ui-composition.md), [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md)).
   - Keep the exited pane's terminal content area 100% sharp and unobstructed—no dimming scrim or extra pane border; the held-exited state is indicated solely by the floating pill.
   - Preserve full read-only inspection while held: scrolling, text selection and copy, search, OSC 133 command navigation, and `shell.open-output-in-editor` ([ADR 0144](../adr/0144-external-editor-output-inspection-and-snapshot-policy.md)).

5. **IPC v34 synchronization and workspace interactions:**
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `33` to `34` ([lib.rs](../../crates/harbor-ipc/src/lib.rs), [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md)).
   - *(Explicit assumption)* Carry optional exit state on `PaneNodeDto::Leaf` (for example, `exit_state: Option<PaneExitStateDto>` containing `exit_code: Option<u32>`) and add `PaneActionDto::Restart` and `PaneActionDto::RestartPane(PaneIdDto)` so held-exited state and exit codes survive client detach/reattach `WorkspaceSnapshot`.
   - *(Explicit assumption)* **Broadcast Input:** held-exited panes ignore broadcast input from sibling panes so typing in live panes never triggers a restart or fails delivery to healthy siblings ([ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md)).
   - *(Explicit assumption)* **CLI Control Plane (`harbor ctl`):** `capture` remains readable on held-exited panes; `send` returns an explicit error stating the pane has exited ([ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md)).
   - *(Explicit assumption)* **Workspace Session Persistence (`workspace-state.json`):** cold-start restoration relaunches panes normally from their profile and CWD without persisting static held-exited states ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)).
   - *(Explicit assumption)* **Non-zero exit notice:** when a pane is held on exit, rely on the in-pane floating Liquid Glass pill rather than emitting a duplicate transient non-zero exit toast; preserve existing notice behavior when `close` mode closes a pane on nonzero exit ([ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md)).

6. **Documentation and verification gates:**
   - Update English and Chinese user documentation in lockstep ([ADR 0120](../adr/0120-bilingual-external-documentation-architecture.md)), covering `[shell].exit_behavior`, `[profiles.<id>].exit_behavior`, and `pane.restart`.
   - Satisfy [Issue #321](https://github.com/wangjq4214/harbor/issues/321) quality gates: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `pwsh -NoProfile -File scripts/dev/check_quick.ps1` (including `scripts/docs/check_docs.py` and `scripts/ci/check_layout.py`), WARP GPU tests where UI/overlay changes apply, and interactive Windows GUI/GPU verification evidence.

## Solution

Add an `ExitBehavior` setting with `[shell]` default and optional `[profiles.<id>]` override, store each session's launch snapshot on `ServerSession`, intercept `PtyExited` in `harbor-server` to keep exited panes alive in a read-only held state when configured, synchronize that state and restart actions over `harbor-ipc` v34, and render a bottom-center floating Liquid Glass pill (aligned with `PaneHoverPill`, `Maximized`, and `Broadcast` pills) with `Enter` / `pane.restart` one-key in-place restart.

### Seams

| Seam | Connects | Expects | Provides |
| --- | --- | --- | --- |
| Config parsing & inheritance | `harbor-config` → `harbor-server` | `[shell].exit_behavior` and optional `[profiles.<id>].exit_behavior` (`close` \| `hold` \| `hold_on_error`) | Typed `ExitBehavior` defaulting to `Close`; profile overrides `[shell]`; startup fallback and strict atomic live reload ([ADR 0059](../adr/0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](../adr/0062-watched-reload-and-new-session-launch-settings.md)) |
| Exit interception & held session state | `harbor-pty` / `harbor-terminal` → `harbor-server::runtime::dispatch` & `workspace::session` | Drained pre-exit output, `Terminal::shell_exit_code()`, effective `ExitBehavior` | Transitions matching sessions to held-exited state with retired PTY I/O, preserved read-only buffer, recorded exit code, and retained launch snapshot; otherwise removes pane |
| In-place restart & CWD resolution | `harbor-server::workspace::panes` / `launch` | Held-exited `pane_id`, retained launch snapshot, last validated local CWD (`OSC 9;9` / `OSC 7`) | New `ServerSession` replacing the pane's `session_id` while preserving `pane_id`, `PaneTree` position, and split ratio; prefers local CWD with fallback to initial directory; preserves held pane and surfaces error on spawn failure |
| Client-server IPC v34 | `harbor-server` ↔ `harbor-ipc` v34 ↔ `harbor` client | `PROTOCOL_VERSION = 34`, optional `exit_state` on `PaneNodeDto::Leaf`, `PaneActionDto::Restart` / `RestartPane` | Wire-synchronized exit status and restart commands across live updates and detach/reattach `WorkspaceSnapshot` |
| Exited pane UI & input routing | `harbor-app` / `harbor-app-ui::workspace` | Leaf exit state, focus state, active popup/search/copy-mode state | Bottom-center floating Liquid Glass pill (`GlassAppearance::pane_pill_for`, compact `Exited · N`, divider, `Restart` with `Enter` tooltip, circular `Close` button), `Enter`-to-restart guard, palette-visible `pane.restart` availability, unobstructed terminal content, read-only inspection preserved, dead PTY shielded from typing and broadcast input |

## End-to-End Tests

### Default `close` mode remains unchanged
- **Given:** Unconfigured default settings (or explicit `exit_behavior = "close"`).
- **When:** A pane's shell/command exits with code `0` or nonzero exit code (e.g. `1`).
- **Then:** Buffered output is drained and the pane is removed automatically as before, with no held-exited state or restart bar.

### `hold` mode preserves exited pane and layout
- **Given:** `[shell].exit_behavior = "hold"` (or profile override) in a multi-pane split layout.
- **When:** One pane's process exits with code `0` and another exits with code `42`.
- **Then:** Both panes remain in the `PaneTree` at their original positions and split ratios, show their respective exit codes (`Exited · 0` and `Exited · 42`) in bottom-center floating Liquid Glass pills with **Restart** and **Close** controls (leaving the terminal content area sharp and unobstructed), and keep their final output scrollable and copyable.

### `hold_on_error` closes clean exits and holds errors or unknown codes
- **Given:** `[shell].exit_behavior = "hold_on_error"`.
- **When:** One pane exits with `Some(0)`, another exits with `Some(1)`, and another terminates with unknown exit code `None`.
- **Then:** The `Some(0)` pane closes automatically; both the `Some(1)` pane and the `None` pane remain held with floating Liquid Glass pills showing `Exited · 1` or `Exited`.

### Per-profile override and non-retroactive live reload
- **Given:** `[shell].exit_behavior = "close"` and `[profiles.runner].exit_behavior = "hold_on_error"`.
- **When:** A `runner` pane fails and becomes held, and the user subsequently live-reloads `[shell].exit_behavior` and `[profiles.runner].exit_behavior` to `"close"`.
- **Then:** The already-held `runner` pane stays open until restarted or closed; newly exiting panes follow the reloaded setting.

### One-key restart in place with CWD precedence
- **Given:** A held-exited pane launched from directory `A` that later reported validated local CWD `B` via `OSC 9;9` / `OSC 7` (and a second held-exited pane with no reported local CWD).
- **When:** The user focuses each pane (with no modal popup, search bar, or Vi Copy Mode open) and presses `Enter` (or invokes `pane.restart` / clicks **Restart**).
- **Then:** Each pane keeps its `pane_id`, position, and split ratio while replacing its `session_id` with a fresh clean buffer using the original launch configuration; the first restarts in `B` and the second falls back to `A`.

### Failed restart preserves held output and reports error
- **Given:** A held-exited pane whose launch executable or target directory is no longer valid.
- **When:** The user triggers restart via `Enter`, `pane.restart`, or the **Restart** button.
- **Then:** The pane remains in the held-exited state with its previous output intact and displays a visible error notice instead of closing or corrupting the layout.

### Read-only inspection and input/control isolation
- **Given:** A held-exited pane alongside a live sibling pane in a tab with `Broadcast Input` enabled.
- **When:** The user scrolls, selects/copies text, searches, runs `shell.open-output-in-editor`, runs `harbor ctl capture`, runs `harbor ctl send`, or types inside the live sibling pane (or presses ordinary non-`Enter` keys inside the focused held pane).
- **Then:** Scroll, selection/copy, search, `shell.open-output-in-editor`, and `harbor ctl capture` succeed; `harbor ctl send` returns an explicit exited-pane error; neither broadcast input nor ordinary typing writes to the dead PTY, closes the pane, or triggers restart.

### Client detach/reattach preserves held-exited state
- **Given:** A `harbor-server` workspace containing a held-exited pane with a recorded exit code.
- **When:** The `harbor` GUI client disconnects and reattaches.
- **Then:** The reattached client receives the held-exited state and exit code via `WorkspaceSnapshot` (`PROTOCOL_VERSION = 34`), renders the floating Liquid Glass pill, and can still inspect and restart or close the pane.

## Decisions

- **Choice:** Add `[shell].exit_behavior = "close" | "hold" | "hold_on_error"` (default `"close"`) with optional `[profiles.<id>].exit_behavior` override inheriting `[shell].exit_behavior`.
  - **Reason/source:** Confirmed by user (2027-01-01, A1); mirrors existing `[profiles.<id>].integration` override convention in [profiles.rs](../../crates/harbor-config/src/profiles.rs) and preserves default close behavior required by [Issue #321](https://github.com/wangjq4214/harbor/issues/321).
- **Choice:** When a held-exited pane is focused (with no modal popup, search bar, or Vi Copy Mode active), only `Enter` triggers one-key restart; closing uses standard `pane.close` or the floating pill's **Close** button. Also provide the palette-visible `pane.restart` command and floating pill **Restart** control.
  - **Reason/source:** Confirmed by user (2027-01-01, A2); prevents accidental pane closure or unintended restarts while inspecting output.
- **Choice:** Present held-exited state as a bottom-center floating Liquid Glass pill (`Align::BOTTOM_CENTER`, `GlassAppearance::pane_pill_for(terminal_overlay_appearance(...))`, compact `Exited · N` / `Restart` / circular `Close`, with `Enter` kept in the hover tooltip only and no inline keycap badge) with no dimming scrim or extra border on the terminal content area.
  - **Reason/source:** Confirmed by user UI refinement (2027-01-01, A1–A3); replaces the earlier full-width solid bottom bar to match Harbor's overlay-only iOS 27 Liquid Glass pill language and terminal sharpness invariant ([ADR 0146](../adr/0146-full-native-liquid-glass-engine-and-compositing.md), [ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)).
- **Choice:** Restarting a held-exited pane keeps `pane_id`, `PaneTree` position, and split ratio with a fresh terminal buffer, reuses the original launch snapshot, and prefers the last known validated local CWD (`OSC 9;9` / `OSC 7`) with fallback to the initial launch directory.
  - **Reason/source:** Confirmed by user (2027-01-01, A3); follows local CWD validation rules in [ADR 0128](../adr/0128-osc99-working-directory-and-active-pane-inheritance.md) and [ADR 0135](../adr/0135-controlled-local-reparse-point-validation-and-path-semantics.md).
- **Choice:** Capture requirements in this living spec (`.grimoire/spec/hold-on-exit.md`) without splitting into multiple tickets.
  - **Reason/source:** Confirmed by user (2027-01-01, A4).
- **Choice:** *(Explicit assumption)* Bump `harbor-ipc` `PROTOCOL_VERSION` from `33` to `34`, carry optional `exit_state` (`exit_code: Option<u32>`) on `PaneNodeDto::Leaf`, and add `PaneActionDto::Restart` / `PaneActionDto::RestartPane(PaneIdDto)`.
  - **Reason/source:** Required to keep client/server state, detach/reattach snapshots, and restart commands consistent under [ADR 0115](../adr/0115-client-server-architecture-and-resident-tray-daemon.md).
- **Choice:** *(Explicit assumption)* Held-exited panes ignore `Broadcast Input`, allow `harbor ctl capture`, reject `harbor ctl send` with an explicit exited-pane error, are not persisted as static exited states in `workspace-state.json`, and suppress duplicate transient non-zero exit toasts while held.
  - **Reason/source:** Aligns safely with [ADR 0113](../adr/0113-diagnostics-crash-reporting-and-release-readiness.md), [ADR 0124](../adr/0124-server-authoritative-pane-ratios-and-broadcast-input-safety.md), [ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md), and [ADR 0139](../adr/0139-cli-control-plane-over-harbor-ipc.md).

## Test Plan

- **Unit & integration tests:**
  - `harbor-config`: default `"close"`, valid `"hold"` / `"hold_on_error"`, `[profiles.<id>].exit_behavior` inheritance and override, invalid-value startup fallback and atomic live-reload rejection.
  - `harbor-ipc`: `PROTOCOL_VERSION == 34`, round-trip encoding/decoding for `PaneNodeDto::Leaf` optional `exit_state` (`Some(0)`, `Some(code)`, `None`, and not-exited `None`), and `PaneActionDto::Restart` / `RestartPane`.
  - `harbor-server`: `close` / `hold` / `hold_on_error` transition rules (including `Some(0)`, nonzero, and `None`), output drain before hold, non-retroactive live reload, in-place restart preserving `pane_id`/ratio and replacing `session_id`, launch-snapshot reuse, last-local-CWD vs. initial-directory fallback, spawn-failure preservation, `Broadcast Input` isolation, `harbor ctl capture` / `send` behavior, and detach/reattach `WorkspaceSnapshot`.
  - `harbor-app` / `harbor-app-ui`: `pane.restart` registry visibility and availability policy (enabled only when held-exited), `Enter` restart guard (blocked by `PopupSlot`, search bar, and Vi Copy Mode), and floating Liquid Glass pill rendering across exit states (`Some(0)`, `Some(N)`, `None`), translucent hardware-GPU vs. opaque/WARP/`HighContrast` fallbacks, zero nested glass ([ADR 0147](../adr/0147-whole-chrome-liquid-glass-policy-and-shared-pyramid-budget.md)), and narrow-pane layout condensation.
- **Verification & GPU checks:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `pwsh -NoProfile -File scripts/dev/check_quick.ps1`
  - `$env:HARBOR_TEST_GPU='dx12-warp'; pwsh -NoProfile -File scripts/dev/test_cargo.ps1 --locked --workspace gpu:: -- --ignored --test-threads=1`
  - Interactive Windows GUI/GPU verification covering held pane floating Liquid Glass pill optics and alignment across Dark/Light/HighContrast and narrow panes, `Enter` restart, pill Restart/Close clicks, and read-only inspection (scroll/copy/search).

## Out of Scope

- Changing default close-on-exit behavior when `exit_behavior` is not configured.
- Hold-on-exit support for the `Floating Scratchpad Terminal` in v1 (retains close-on-exit to avoid stuck floating overlays; [ADR 0137](../adr/0137-floating-scratchpad-terminal-lifecycle-and-overlay-layering.md)).
- Persisting static held-exited pane states across cold `harbor-server` restarts in `workspace-state.json` ([ADR 0132](../adr/0132-opt-in-workspace-layout-and-session-restoration.md)).
- Automatic retry/restart loops or merging previous scrollback history into the newly restarted session.
