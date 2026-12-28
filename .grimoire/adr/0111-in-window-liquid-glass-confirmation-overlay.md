# In-Window Liquid-Glass Confirmation Overlay

**Status:** Active
**Date:** 2026-11-24
**Applies to:** `crates/harbor-app-ui/src/confirmation.rs`, `crates/harbor-app/src/confirmation.rs`
**Enforced by:** `crates/harbor-app-ui/src/workspace/tests/popups.rs`, `crates/harbor-terminal/tests/osc52_contract.rs`
**Revisit when:** Confirmation prompts move back to a separate OS window or exit PopupSlot exclusivity.
**Supersedes in part:** [ADR 0049](./0049-osc52-confirmation-window-and-foreground-policy.md) (independent OS confirmation window and secondary-window focus continuation exception) and [ADR 0077](./0077-extensible-exclusive-application-popups.md) (confirmation exclusion from `PopupSlot`).
**Related:** [ADR 0057](./0057-widget-vector-icons-without-font-glyphs.md), [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0070](./0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](./0076-native-liquid-glass-material-port.md).

## Context

Harbor previously used a separate borderless OS-level window (`ConfirmationWindow`) for multiline paste and OSC 52 clipboard-write confirmation, which could not sample the main window's live backdrop via `BackdropFilter` and rendered as an unstyled detached rectangle.

## Decision

1. **Unified in-window liquid-glass overlay:** Replace the separate OS-level confirmation window with an in-window modal overlay inside the main window for both multiline paste and OSC 52 clipboard-write confirmation, sharing Harbor's native liquid-glass appearance while preserving distinct copy, preview bounds, and effect paths.
2. **Participation in `PopupSlot`:** Register confirmation overlays in the single-slot `PopupSlot` ([ADR 0077](./0077-extensible-exclusive-application-popups.md)) so opening confirmation closes any displaced Search, Command Palette, or Quick Save popup without a restoration stack. Retain at most one pending confirmation request and reject incoming paste/OSC 52 requests while pending. Notifications remain excluded from `PopupSlot`.
3. **Shortcuts, safe default focus, and input gate:** Preserve confirmation shortcuts (`Escape`/`n`/`N` cancel/deny, `y`/`Y` confirm/allow, arrow/PageUp/PageDown/wheel preview scroll), `Tab`/`Shift+Tab` traversal, and safe initial focus on Cancel/Deny. While active, workspace shortcuts and PTY keyboard input are blocked by the application-owned confirmation input gate (`FocusScope::modal(true)`), while terminal output continues rendering behind the live glass.
4. **Strict main-window-only OSC 52 foreground:** Eliminating the secondary OS window removes the secondary-window focus exception from [ADR 0049](./0049-osc52-confirmation-window-and-foreground-policy.md); main-window foreground eligibility applies continuously from admission through resolution.
5. **Preserved per-request security invariants:** Retain `SessionId`/generation revalidation, unchanged paste payload, approval-time `InputModes` encoding, safe preview truncation (`harbor_terminal::safe_preview_line`), `[clear clipboard]` handling, per-request authorization, and cancellation on source closure, tab switch, or external focus loss.

## Alternatives Rejected

- Styled secondary OS window (cannot sample main-window backdrop and splits visual families) or a suspended-popup stack above `PopupSlot`.

## Consequences

- `ConfirmationWindow` and cross-window focus continuity tracking are retired; confirmation shares the native liquid-glass design system and `PopupSlot` lifecycle.
