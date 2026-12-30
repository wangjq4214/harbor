# Session Preset Quick Save, Agent Relaunch, and Safe Configuration Writes

**Status:** Active
**Date:** 2026-11-04
**Applies to:** `crates/harbor-config/src/profile_save.rs`, `crates/harbor-config/src/project.rs`, `crates/harbor-app/src/workspace/quick_save.rs`, `crates/harbor-server/src/profile_save.rs`, `crates/harbor-server/src/project_recognition.rs`
**Enforced by:** `crates/harbor-config/src/project/tests.rs`, `crates/harbor-server/src/project_recognition.rs`, `crates/harbor-app-ui/src/workspace/tests/quick_save.rs`
**Revisit when:** Quick Save scrapes live shell environments, adds synthetic resume flags, or auto-writes config.toml without confirmation.
**Extends:** [ADR 0106](./0106-independent-session-profiles-and-explicit-osc7-launch-policy.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0057](./0057-windows-installation-and-portable-isolation.md).
**Note (2026-12-30):** OSC 777 wire parsing (`ProjectEvent`) and per-terminal recognition state (`ProjectRecognition`) moved from `harbor-config` to `crates/harbor-server/src/project_recognition.rs`, leaving inert recipe DTOs in `harbor-config`.

## Context

Quick-saving a session as a reusable preset must capture useful project/agent context even after an agent exits without scraping live shell environments, silently guessing unknown directories, or clobbering user comments and concurrent edits in `config.toml`.

## Decision

- **Last recognized agent launch with original arguments:** Record the most recent recognized invocation of supported agents (`pi`, Codex, Claude Code, OpenCode) scoped to the terminal and execution environment (isolated across tabs and SSH hosts; ordinary commands do not overwrite it). The agent need not still be running at save time; original arguments (including resume flags) are preserved without adding synthetic resume options. Virtual-environment recognition/activation is deferred.
- **First-version environment scope & explicit unknown handling:** Support local `pwsh`, WSL `bash`, and direct-SSH `bash` (excluding multi-layer nesting), using guided shell integration and the current directory at save initiation. When execution environment or current directory is unknown/unusable, display the gap and allow user correction rather than silently substituting the session's initial directory.
- **Credential & environment protection:** Do not scrape the inherited system or running shell environment; existing configured overrides are excluded by default unless explicitly opted in. Suspected password/token arguments require explicit user handling rather than silent persistence or silent removal claiming an exact copy. Environment values must not leak into logs or diagnostics.
- **Conflict-safe, comment-preserving configuration writes:** Only final user confirmation in the in-window overlay writes the new preset into the process-selected configuration file (`harbor.portable` writes only beside the executable, never `~/.harbor/config.toml`). Preserve unrelated settings and comments, reject duplicate preset names, and fail visibly on external file modification, invalid content, or write failure while retaining user input for retry.

## Consequences

- Preset saving never silently persists guessed recipes, overwrites external `config.toml` edits, or leaks configured/captured secrets.
