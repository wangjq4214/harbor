# Native Host Roots, Non-Rendering Deadlines, and Shared GPU Faults

**Status:** Active
**Date:** 2026-10-26
**Applies to:** `crates/harbor-widget/src/winit/host.rs`, `crates/harbor-widget/src/winit/gpu_fault.rs`, `crates/harbor-widget/src/winit/scheduler.rs`
**Enforced by:** `crates/harbor-widget/tests/native_gpu_faults.rs`, `crates/harbor-widget/tests/native_host_deadlines.rs`, `crates/harbor-widget/tests/winit_contracts.rs`
**Revisit when:** harbor-widget takes over process exit on GPU faults or stops honoring host_deadline on zero-sized windows.
**Related:** [ADR 0079](./0079-defer-root-construction-and-unify-content-slot-boundaries.md).

## Context

Native host root factories needed to match `Runtime`'s `IntoChildView` flexibility, minimized/zero-sized windows needed to continue honoring `host_deadline`, and shared `wgpu` `DeviceLost`/uncaptured-error faults needed persistent multi-window reporting without delegating process exit to `harbor-widget`.

## Decision

1. **Unified `IntoChildView` host roots:** `Host` builders accept `IntoChildView + 'static` factories (`Component`, `view!`, or `View`) without making `View` implement `Component`.
2. **Independent `host_deadline`:** A future `host_deadline` remains an active `WaitUntil` scheduler demand even when a window is zero-sized/non-drawable (while suspending drawing, surface recovery, and render-animation polling).
3. **Persistent shared GPU fault state:** `SharedGpu` records fatal `DeviceLost`, out-of-memory, and uncaptured validation/internal errors into persistent shared state and wakes the UI thread independently of redraws or visibility; observation by one `Host` does not clear the fault for other `Host`s sharing that `Device`. Recoverable surface-lost/outdated/suboptimal states remain distinct.
4. **App-owned exit, no auto-recovery:** `harbor-widget` reports shared-device fatal faults across frame and non-frame turns and never recovers automatically or calls `process::exit`; the application owns diagnostics and process exit (and must not downgrade a fatal GPU fault to dialog dismissal).

## Consequences

- Minimized windows still run scheduled application work, and shared GPU device failures terminate cleanly under application ownership rather than silently corrupting or half-closing a window.
