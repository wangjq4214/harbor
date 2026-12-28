# GPU-Independent Terminal Core Boundary

**Status:** Active
**Date:** 2026-09-27
**Applies to:** `crates/harbor-terminal/Cargo.toml`, `crates/harbor-terminal/src/`
**Enforced by:** `crates/harbor-terminal/tests/boundary_contract.rs`, `.github/workflows/windows-quality-gates.yml`
**Revisit when:** Terminal core requires wgpu/winit/arboard directly or splits into a separate Cargo crate.

## Context

Terminal state, VT parsing, input, selection, damage tracking, timing, and PTY lifecycle must build and test without `wgpu`, `arboard`, `winit`, or `harbor-widget` so terminal correctness is decoupled from GPU presentation.

## Decision

- Isolate the GPU-independent core inside `harbor-terminal` via Cargo features (`--no-default-features` excludes `wgpu`, `winit`, `arboard`, and widget dependencies); only split into a separate crate if feature isolation stops enforcing that boundary.
- The logical engine owns terminal state and frame demand/timing; a session adapter owns PTY endpoints, reader, resize coordination, and teardown; the renderer consumes coherent snapshot/damage updates without mutating parser or screen state.
- Reading a snapshot does not acknowledge damage: changes accumulated while drawing is skipped or fails remain pending until acknowledged.

## Consequences

- Core-only compilation and headless tests verify the dependency boundary without requiring a GPU adapter.
- Hidden tabs or failed draws never drop pending visual updates.
- GPU initialization or presentation faults leave PTY/session ownership intact for clean teardown.
