# Dev-Only Live Incremental Widget Rendering Protocol Roadmap

**Status:** Active
**Date:** 2026-12-11
**Applies to:** `crates/harbor-widget/src/winit/`, `crates/harbor-app-ui/`
**Enforced by:** review guardrail
**Revisit when:** A dedicated Spec proposes implementing the dev-only live widget WebSocket/IPC protocol after Phase 1 HMR evaluation.
**Related:** [ADR 0113](./0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)

## Context

Even with a fast Rust `cdylib` HMR pipeline ([ADR 0113](./0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)), Rust dynamic-library hot reload has structural limits:
- Changing cross-boundary struct layouts, adding new host-shared state fields, or iterating rapidly across arbitrary widget trees without restarting the host remains constrained by Rust ABI compatibility.
- Harbor already has a declarative `harbor-widget` runtime with `View` → `Fiber` reconciliation, retained `RenderNode`s, and incremental `SceneDelta` GPU updates, which conceptually mirrors React's reconciliation pipeline.

The user wants to record a future roadmap direction for React-like live incremental rendering over a local transport (such as WebSocket or local IPC) without committing to a scripting runtime in production builds or blocking Phase 1 Rust HMR improvements.

## Decision

Record the following long-term roadmap direction as **dev-only** (not scheduled for immediate implementation):

1. **Dev-only live widget protocol over local WebSocket/IPC.**
   - In development builds only, Harbor's `harbor-widget` runtime may expose a local WebSocket (or equivalent local IPC) endpoint capable of receiving declarative widget tree descriptions or incremental patches and applying them through the existing reconciliation/retained-scene pipeline (`View` → `Fiber` → `SceneDelta`) while preserving active PTY/terminal sessions and host state.
   - Events/actions from interactive widgets can be routed back over the same dev transport so UI iteration, inspection, and live tweaking behave similarly to React Fast Refresh / DevTools.

2. **Release builds remain pure embedded Rust.**
   - Production builds continue to compile application UI directly in Rust with zero network listener, zero external runtime process, and zero scripting engine overhead.
   - The protocol is strictly gated behind a development feature flag and must never become a required production dependency.

3. **Sequencing.**
   - Phase 1 ([ADR 0113](./0113-reloadable-app-ui-crate-and-fast-dev-hmr-build.md)) delivers fast pure-Rust HMR and the application UI crate split first.
   - This roadmap will be revisited and specified in detail only after Phase 1 is evaluated in daily development and if `cdylib` ABI boundaries remain a practical bottleneck.

## Consequences

- Captures the intended dev-only React-like live incremental rendering direction without prematurely designing wire schemas, serialization formats, or adding runtime dependencies.
- Preserves Harbor's native `wgpu` rendering pipeline, `ExternalSurface` terminal embedding, and pure-Rust production footprint.
- Requires a future dedicated Spec before any protocol or transport implementation begins.
