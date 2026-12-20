# harbor-terminal

`harbor-terminal` is Harbor's GPU-independent terminal engine and optional concrete wgpu renderer. The engine owns incremental ANSI/VT parsing, screen and scrollback state, terminal input, PTY I/O, selection and pointer behavior, and frame scheduling. Hosts own a `TerminalRenderPipeline` for each rendered session.

The crate deliberately does **not** depend on `harbor-widget`, `winit`, or native window/composition APIs. An application host chooses the PTY implementation, maps platform input into terminal events, schedules frames, and embeds rendering in its UI.

> **Project status:** this is a pre-1.0 workspace crate developed with Harbor. The API may change. This guide assumes a workspace, path, or revision-pinned Git dependency rather than a crates.io release.

## Installation

Use a workspace or path dependency while developing inside this repository:

```toml
[dependencies]
harbor-terminal = { path = "../harbor/crates/harbor-terminal" }
```

The default `renderer` feature includes the rendering pipeline and wgpu's default backends. Hosts that select their own wgpu backends can disable default features and enable `render-pipeline` instead. They must enable a compatible backend on their own wgpu dependency.

For a core-only/headless dependency, disable default features explicitly:

```toml
harbor-terminal = { path = "../harbor/crates/harbor-terminal", default-features = false }
```

See the [terminal core documentation](../../docs/terminal/README.md) for concepts, embedding obligations, VT behavior, compatibility and security boundaries.

A live rendered terminal also needs compatible PTY, font, and GPU setup. In this repository those capabilities are supplied by `harbor-pty`, `harbor-text`, and `wgpu`.

## Quick start: parse terminal output without a PTY or GPU

Headless mode is useful for parser integration, snapshots, tests, and tools that only need terminal state:

```rust
use harbor_terminal::{Terminal, TerminalOutputEvent};

let mut terminal = Terminal::new_headless(3, 20);
terminal.put_bytes(b"hello\r\n\x1b[31mred\x1b[0m");

assert_eq!(terminal.row_text(0), "hello               ");
assert_eq!(terminal.screen().cell(1, 0).ch, 'r');

terminal.put_bytes(b"\x1b]0;build log\x07");
for event in terminal.drain_output_events() {
    if let TerminalOutputEvent::TitleChanged(title) = event {
        println!("title: {title}");
    }
}
```

Use `put_bytes` when bytes should be parsed exactly as supplied. Use `process_output` for host-driven output that should first snap normal-buffer scrollback to the bottom unless that behavior has been suppressed.

## Screen state and snapshots

`Terminal::screen()` gives read-only access to the live `Screen`. `Terminal::snapshot()` returns a GPU-independent `TerminalSnapshot` containing the visible cells, cursor state, scroll position, input modes, and dirty ranges.

```rust
use harbor_terminal::Terminal;

let mut terminal = Terminal::new_headless(2, 8);
terminal.put_str("abc");

let snapshot = terminal.snapshot();
assert_eq!((snapshot.rows, snapshot.cols), (2, 8));
assert_eq!(snapshot.cell_char(0, 1), 'b');
```

If the terminal owns a live PTY reader, `drain_and_snapshot()` first consumes currently queued output. Parser side effects such as title changes, working-directory metadata, shell-integration markers, clipboard requests, and terminal replies are returned separately by `drain_output_events()`.

## Create a live rendered terminal

A host creates a `Terminal` engine with `new_headless_with_appearance`, then constructs a separate `TerminalRenderPipeline` from `terminal.read_update(now)`. Construct the renderer **before** calling `terminal.start_session_from_endpoints(endpoints, wake)`: if GPU initialization fails, the intact `PtyEndpoints` bundle shuts down safely without starting a reader.

`TerminalSize` describes the initial grid; `Terminal::terminal_size_for` derives it from surface dimensions and text metrics. The renderer takes a borrowed `TerminalGpuAccess` (device, queue, target format), surface size, `FontBook`, `TextMetrics`, and the initial update. The host owns the GPU surface and presentation; the session adapter owns the PTY reader, writer, resize barrier, and teardown.

The integrated live PTY path is currently Windows-first and uses ConPTY through `harbor-pty`. The headless parser and screen model remain useful independently of native window hosting.

## Feed input

Map host keyboard, pointer, focus, and IME events into `TerminalEvent`. The terminal encodes protocol bytes using the active modes parsed from the child process:

```rust,no_run
use harbor_terminal::{
    Terminal, TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};

fn send_enter(terminal: &mut Terminal) -> anyhow::Result<()> {
    terminal.handle_event(TerminalEvent::Keyboard(
        TerminalKeyboardEvent::key_down(
            TerminalKey::Enter,
            TerminalModifiers::default(),
        ),
    ))
}
```

Use `handle_event_with_outcome` when the host also needs redraw, pointer-capture, or pointer-release effects. Raw input can be sent with `write_pty`, but structured events are preferred because they honor terminal modes such as application cursor keys, bracketed paste, mouse tracking, and focus reporting.

## Schedule and render frames

The host should query frame demand before sleeping:

```rust,no_run
use harbor_terminal::Terminal;
use std::time::Instant;

fn update_schedule(terminal: &mut Terminal) {
    let demand = terminal.frame_demand(Instant::now());
    if demand.redraw_now {
        // Ask the native host for a redraw.
    }
    if let Some(deadline) = demand.deadline {
        // Wake no later than `deadline` for cursor blink or auto-scroll.
    }
    // `ordinary_present_eligible` is false while synchronized output defers
    // an ordinary presentation.
}
```

During a live wgpu frame, the host calls `terminal.prepare_render_frame(target, renderer.metrics(), now)`, then reads `terminal.read_update(now)`, synchronizes the renderer viewport, and calls `renderer.prepare(gpu, &update, terminal.blink_visible_at(now))` and `renderer.draw(&mut pass)`. It acknowledges the update only after a successful projection. A retained draw may replay the last committed GPU buffers while geometry is unchanged; a changed viewport or scale needs live preparation. See [`harbor-app`'s bridge](../harbor-app/src/terminal_view.rs) for the full draw and IME integration.

Harbor's reference integration is in [`../harbor-app/src/terminal_view.rs`](../harbor-app/src/terminal_view.rs), [`../../src/remote_session.rs`](../../src/remote_session.rs), and [`../harbor-server/src/workspace/session.rs`](../harbor-server/src/workspace/session.rs).

## PTY lifecycle and threading

- `Terminal` owns the PTY reader thread, input writer, and `PtyControl` for the lifetime of a live session.
- The wake callback must only post a nonblocking application notification and must not re-enter the terminal. It can run on either the reader or the thread draining output. Parsing and screen mutation occur on the owning thread; each ordinary drain handles a bounded batch and schedules another wake when its budget is exhausted.
- Dropping the terminal tears down its PTY resources. Keep terminal ownership aligned with the tab/session lifecycle.
- `resize` and `resize_if_changed` update both the PTY and the in-memory grid. Failed PTY resizing leaves the screen geometry unchanged.

## API map

- **Parsing and state:** `Terminal`, `TerminalParser`, `Screen`, `TerminalSnapshot`, `Cell`, `CellAttrs`, and `InputModes`.
- **Input:** `TerminalEvent`, `TerminalKeyboardEvent`, `TerminalPointerEvent`, `TerminalFocusEvent`, `TerminalKey`, and `TerminalModifiers`.
- **Host effects:** `TerminalEventOutcome`, `TerminalOutputEvent`, `FrameDemand`, and working-directory/shell-integration metadata.
- **Rendering:** `RenderTarget`, `RenderViewport`, `TerminalGpuAccess`, `TerminalRenderPipeline`, and `UploadPolicy`.
- **Selection and scrolling:** `PointerInteraction`, `SelectionModel`, `SelectionRange`, and `AutoScroll`.
- **Appearance:** `TerminalAppearance`, `Color`, and the active screen palette.

## Relationship to `harbor-widget`

The crates meet at an application-owned bridge rather than depending on each other:

```text
native host / application policy
  -> harbor-widget ExternalSurface allocation, input, IME, and scheduling
    -> application terminal bridge
      -> harbor-terminal PTY, screen, parser, and renderer
```

This boundary lets `harbor-terminal` be embedded in another UI toolkit or custom compositor. See the [embedding guide](../../docs/terminal/embedding.md) for host responsibilities.


See the [VT reference](../../docs/terminal/vt.md) and [compatibility guide](../../docs/terminal/compatibility.md) for protocol support and known limitations.

## License

Licensed under the [Apache License 2.0](../../LICENSE).
