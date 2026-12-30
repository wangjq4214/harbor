# Display-Affinity GPU Selection and Startup Preference Policy

**Status:** Active
**Date:** 2026-12-29
**Applies to:** `crates/harbor-widget/src/winit/gpu.rs`, `crates/harbor-widget/src/winit/host.rs`, `crates/harbor-config/src/lib.rs`, `crates/harbor-config/src/parse.rs`, `crates/harbor-config/src/parse/sections.rs`, `crates/harbor-ipc/src/protocol/session.rs`, `src/shell.rs`
**Enforced by:** `crates/harbor-widget/src/winit/gpu.rs`, `crates/harbor-config/src/tests.rs`, `crates/harbor-ipc/src/codec/tests.rs`, `src/shell/tests.rs`
**Revisit when:** Harbor adds runtime GPU hot-swap / device recreation when dragging a window across monitors, or adds non-Windows display-affinity selection.
**Extends:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md), [ADR 0064](./0064-widget-and-application-component-ownership.md), [ADR 0088](./0088-native-host-root-deadline-and-shared-gpu-fault-contracts.md), [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), [ADR 0140](./0140-harbor-widget-layered-external-api-design.md)
**Note (2026-12-30):** `parse_gpu` moved from `crates/harbor-config/src/parse.rs` into `crates/harbor-config/src/parse/sections.rs` with unchanged validation.

## Context

GitHub Issue [#413](https://github.com/wangjq4214/harbor/issues/413) (tracked in [#275](https://github.com/wangjq4214/harbor/issues/275)) reported severe stuttering and frame-pacing lag on dual-GPU laptops when the active display is directly connected to the discrete GPU (dGPU). Previously, `SharedGpu::new` hardcoded `wgpu::PowerPreference::LowPower`, forcing rendering onto the integrated GPU (iGPU) and paying cross-adapter copies across PCIe to the dGPU driving the display.

Three repository constraints govern the solution:

1. **Startup window geometry precedes GPU bootstrap:** `Shell::try_resume` restores window bounds from `window-state.json` before `WinitWindowHostBuilder::build_with_output` calls `SharedGpu::new`, so the main `HWND` already resides on its target monitor when the `wgpu::Adapter` is selected.
2. **Domain-agnostic `harbor-widget` boundary:** Under [ADR 0064](./0064-widget-and-application-component-ownership.md) and [ADR 0140](./0140-harbor-widget-layered-external-api-design.md), `harbor-widget` must not depend on `harbor-config`.
3. **Client-server configuration ownership:** Under [ADR 0115](./0115-client-server-architecture-and-resident-tray-daemon.md), `harbor-server` owns `config.toml` parsing and live reload, whereas `harbor.exe` owns the `SharedGpu` singleton and needs the startup GPU preference before `SharedGpu::new` runs.

## Decision

1. **DXGI display-output affinity as the default `"auto"` strategy with tiered fallback:**
   - Under `"auto"` on Windows DX12, `SharedGpu::new` queries the `HMONITOR` hosting the newly created window (`MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)`), enumerates non-software DXGI adapters (`CreateDXGIFactory1` / `EnumAdapters1` / `EnumOutputs`), and identifies the hardware `(VendorId, DeviceId, Description)` driving that `HMONITOR`.
   - It then enumerates `wgpu` adapters and selects the matching surface-compatible non-CPU adapter (`DisplayAffinity`), tie-breaking identical PCI IDs by adapter name. This keeps iGPU-driven internal displays on the iGPU without waking the dGPU, while selecting the dGPU on dGPU-connected displays to avoid cross-adapter copies.
   - When no compatible hardware display owner matches (such as virtual/RDP displays) or on non-Windows/non-DX12 paths, selection falls back cleanly through `wgpu::PowerPreference::None` (`FallbackDefault`) and `force_fallback_adapter: true` (`FallbackSoftware`), preserving existing `DeviceType::Cpu` (WARP) glass/backdrop degradation.

2. **Startup-only GPU lifecycle (no runtime hot-swap):**
   - `SharedGpu` selects its adapter once per client window process startup. Dragging an existing window across monitors does not recreate the `wgpu::Device`, swapchain, or atlases at runtime; closing and reopening the `harbor.exe` window (without disturbing resident `harbor-server` sessions) re-evaluates display affinity at the saved `window-state.json` location.

3. **`[gpu].preference` configuration, `HARBOR_GPU_PREFERENCE` override, and `harbor-ipc` v28 sync:**
   - Expose domain-agnostic `harbor_widget::winit::GpuPreference` (`Auto`, `LowPower`, `HighPerformance`) via `WinitWindowHostBuilder::with_gpu_preference`.
   - Add top-level `[gpu]` (`preference = "auto" | "low-power" | "high-performance"`, default `"auto"`) to `harbor-config` with independent-field startup recovery and atomic live-reload candidate validation ([ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md), [ADR 0062](./0062-watched-reload-and-new-session-launch-settings.md)); changes take effect when a new `harbor.exe` client window starts without restarting `harbor-server`.
   - Bump `harbor-ipc` `PROTOCOL_VERSION` from `27` to `28` to carry `gpu: GpuSettings` in `ConfigUpdateDto`, read via `PendingIpcConnection::initial_gpu_preference()` before `SharedGpu::new`.
   - Support case-insensitive `HARBOR_GPU_PREFERENCE` environment overrides with precedence `HARBOR_GPU_PREFERENCE > config.toml [gpu].preference > "auto"`; invalid environment values log a warning and fall back to `config.toml`.

## Alternatives Rejected

- **Changing `LowPower` to `wgpu::PowerPreference::None` only:** Rejected because Windows DXGI defaults often still prefer the iGPU even when the target monitor is attached to the dGPU, leaving #413 unresolved on multi-monitor hybrid laptops.
- **Runtime GPU device recreation on monitor change:** Rejected for disproportionate complexity (rebuilding `SharedGpu`, all terminal glyph/color/Kitty atlases, and widget pipelines mid-session) relative to Harbor's persistent `harbor-server` + lightweight client-window restart model.
- **Environment-only override without `config.toml` support:** Rejected so users can persist per-machine GPU overrides declaratively under `[gpu]` alongside other startup/window preferences.

## Consequences

- Hybrid laptops keep internal iGPU displays power-efficient while dGPU-connected displays render natively on the dGPU without cross-adapter copy stalls.
- `harbor-ipc` `PROTOCOL_VERSION` bumps from `27` to `28`, requiring matching `harbor` and `harbor-server` builds.
- Startup logs record the selected adapter name, backend, device type, effective preference, and `selection_reason` (`display-affinity`, `override-low-power`, `override-high-performance`, `fallback-default`, or `fallback-software`) for diagnostics.
