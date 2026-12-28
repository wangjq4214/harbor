# Root-Composable Portal Escape and Quiet Three-Second Notices

**Status:** Active
**Date:** 2026-10-15
**Applies to:** `crates/harbor-widget/src/widgets/portal.rs`, `crates/harbor-widget/src/widgets/notification_card.rs`, `crates/harbor-app/src/notifications.rs`
**Enforced by:** `crates/harbor-widget/src/runtime/portal_tests.rs`, `crates/harbor-app-ui/src/workspace/tests/notifications.rs`
**Revisit when:** Floating notices stop auto-expiring at 3 seconds or move out of root-level Portal overlays.
**Supersedes in part:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md) (quiet notification policy for absent files and routine reloads); [ADR 0064](./0064-widget-and-application-component-ownership.md) (notification auto-expiry override, formerly ADR 0071).
**Related:** [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md).

## Context

Rendering configuration notices below the terminal consumed terminal space, and keeping error notifications permanently visible cluttered the workspace. Harbor needed a reusable root-level overlay escape plus quiet, auto-expiring top-right floating notices.

## Decision

- **Reusable `Portal` escape:** `harbor-widget` provides a root-composable `Portal` component whose declared content renders in a root-level overlay outside parent layout and clipping without consuming terminal space.
- **Quiet notification policy:** Floating configuration notices render non-modally at top-right without focus theft. Absent configuration files (startup uses defaults; live reload retains accepted config), routine successful/no-change reloads, and ordinary fallback remain silent. Notify only when requested config failed to apply, a change requires restart, watching is unavailable, or an unrecovered failure needs attention; suppress duplicate error floods.
- **Three-second auto-expiry (including errors):** All main-window floating notices—including actionable errors and unrecovered-failure notices—automatically close after three seconds (manual early dismissal remains available). Repeated identical errors do not extend the timer or resurrect after expiry.
- **Silence/expiry is presentation only:** Neither quiet suppression nor 3-second auto-close relaxes strict candidate acceptance or disguises a rejected reload as success.

## Consequences

- Escape capability (`Portal`) and notification presentation stay reusable in `harbor-widget`, while eligibility, deduplication, and 3-second lifecycle stay application-owned.
