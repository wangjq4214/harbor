# WIDGET — compose a native interface

English | [Chinese (zh-CN)](../zh-CN/widget/README.md)

[Docs home](../README.md) · **WIDGET** · [Terminal core](../terminal/README.md) · [Application](../app/README.md)

Harbor's **WIDGET** layer turns Rust component descriptions into a retained GPU interface. Use it for layout, controls, local editing state, focus and overlays; let the application own commands and policy, and let the native host own windows and presentation.

Harbor is a pre-1.0 workspace toolkit, not a complete desktop framework. Pin the repository revision when consuming it outside the workspace.

## Choose a path

| Stage | If you want to… | Read |
| --- | --- | --- |
| Getting started | Build your first tree, retain state, then submit application intent | [Learn WIDGET](learn.md) |
| Concepts | Understand identity, hooks, signals, actions, effects and invalidation | [Mental models](concepts.md) |
| Catalog | Find an existing control and its support boundary | [Widget catalog](catalog.md) |
| Layout | Declare sizes, insets and positioning; recover invalid configuration | [Explicit layout and fallible nodes](layout.md) |
| Layout contract | Understand parent-directed flex sizing, wrapping, alignment and errors | [Parent-directed flex layout](flex-layout.md) |
| Input contract | Understand single-line editing, selection, undo/redo and clipboard completion | [Widget text input](widget-input.md) |
| Recipes | Connect a native host, editing controller, glass overlay or notification card | [Composition recipes](recipes.md) |
| Testing | Test components headlessly, run guide examples and troubleshoot integration | [Testing](testing.md) |

Start with **Learn WIDGET**, then use the catalog to choose primitives rather than recreating input, focus or painting machinery. The recipes are compositions of current APIs, not proposals for new widgets.

## Where WIDGET fits

```text
Application: commands, published state, sessions, search policy
    ↓ component descriptions and queued intent ↑
WIDGET: reconcile → layout → input routing → retained scene
    ↓ runtime effects / frame work ↑ native events
Host: window, clipboard, IME, surface, scheduling, presentation
```

- A `Component` describes a `View`; the retained fiber owns identity and hook slots.
- A `Signal` holds UI-thread state. Writes invalidate subscribers; builds pull current values.
- A `Store` separates published state from one-shot actions. Dispatch queues intent; it does **not** reduce state or wake a sleeping host.
- `WinitWindowHost` supplies the ordinary native integration. A bare `Runtime` is useful for deterministic tests and custom hosts, but does not create a window.
- `ExternalSurface` (in `harbor_widget::ext`) embeds an externally owned renderer. A terminal is one consumer, not a dependency of the widget library.

## Public API layers

The crate is organized into three layers ([ADR 0140](../../.grimoire/adr/0140-harbor-widget-layered-external-api-design.md)):

- **Layer 1 (UI authoring):** `prelude`, `style`, `state`, `layout`, `animation`, and categorized `widgets::{layout, display, controls, input, overlay}`.
- **Layer 2 (custom leaves & external surfaces):** `ext` (`PrimitiveLeaf`, `ExternalSurface`, routed input events, `TextMetrics`, `Viewport`, `FrameTarget`).
- **Layer 3 (host & runtime):** `runtime`, `effects`, and feature-gated `winit`.

Configuration errors convert into `ConfigError` with `?`, and `Insets` implements `From<f32>` so widget padding/insets setters accept either a scalar or structured `Insets`.

## Install and orient

Use the [crate README](../../crates/harbor-widget/README.md) for path dependencies and feature flags. Standalone builds enable wgpu's default backends; native hosting uses `winit`. On Windows, Harbor enables `backend-dx12` by default (linking only DX12), `--no-default-features --features backend-vulkan` links only Vulkan, and `--features backend-vulkan` with default features links both.

Related guides: [Docs home](../README.md), [Application](../app/README.md), and [Terminal core](../terminal/README.md).
