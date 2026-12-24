# Pane workspaces

English | [Chinese (zh-CN)](../zh-CN/app/panes.md)

[Application guide](README.md) · [Commands](commands.md) · [Shell integration](../../scripts/shell/README.md)

A tab is a workspace containing independent terminal sessions. Splitting does not
mirror the source PTY, replay its foreground program/history, or relaunch a saved
agent. Workspaces are not persisted and cannot move between windows.

## Split, focus and close

- **Ctrl+Shift+D** splits left/right; **Ctrl+Shift+E** splits top/bottom.
  Pane-cycle keys below describe the US bracket keys; their configured logical
  symbols are `}` / `{` with Ctrl+Shift (see [shortcut semantics](commands.md#built-in-shortcuts)).
- Click a terminal to focus it, or use **Alt+Left / Alt+Right / Alt+Up / Alt+Down** (`app.focus-pane-*`) for spatial directional focus across the split layout. Directional focus selects the nearest geometric neighbor (preferring maximum perpendicular overlap, breaking ties by shortest edge distance) and clamps at outer edges without wrapping. **Ctrl+Shift+] / Ctrl+Shift+[** continue to cycle panes in creation order with wrapping.
- Hover over the transparent gap between panes for the resize cursor and drag to adjust the split ratio, or press **Alt+Shift+Left / Alt+Shift+Right / Alt+Shift+Up / Alt+Shift+Down** (`app.resize-pane-*`) to step the nearest matching-axis ancestor split by `±0.05` (clamped to `0.05–0.95`). Both mouse drags and keyboard divider resizing synchronize to `harbor-server`, so adjusted ratios persist across topology updates and client reattach. **Ctrl+Shift+M** maximizes/restores the focused pane without destroying siblings or the split tree.
- **Ctrl+W** closes only the focused pane. **Ctrl+Shift+W** closes the entire tab,
  as does its rail close control. Explicit `app.close-active-tab` overrides still
  mean whole-tab close; rebinding does not change command meaning.
- A session shell exiting closes that pane; a foreground program finishing does
  not. Closing the focused leaf selects the first surviving pane in creation order;
  an unfocused exit preserves the survivor's actual focus (including rail/editor
  focus). The last pane closes its tab; the final tab closes the window without a
  replacement shell.

Commands are also available through the palette and the configurable registry.
See [all IDs/defaults](commands.md#built-in-shortcuts) before changing bindings.
Search, input and selection operate on the intended session, not every pane unless broadcast input is explicitly enabled for that tab.
Pending paste/OSC 52 confirmation remains tied to its original live source;
closing or exiting that source cannot redirect approval to a sibling. The existing
separate confirmation-window input gate is unchanged.

## Drag-and-drop file paths

Drag one or more local files from Windows Explorer directly onto a terminal pane:

- **Pane targeting & visual feedback:** Hovering over any active pane (including single-pane tabs) highlights that pane as the drop target. Releasing focuses the target pane if unfocused and inserts all dropped paths as a single space-separated, shell-escaped paste sequence.
- **Shell-aware escaping:** `harbor-server` formats paths from authoritative launch provenance: PowerShell single-quote literals (`pwsh`/`powershell`), `cmd` double-quote escaping (with trailing backslash doubling), `wsl.exe` `/mnt/<drive>/...` (and WSL UNC `/...`) with POSIX single-quoting, and Git Bash `/<drive>/...` with POSIX single-quoting. Paths containing `\0`, `\r`, or `\n` are rejected.
- **Safety boundaries:** Drag-and-drop insertions target strictly the pane under the cursor and bypass `Broadcast Input`. Drops are ignored when a modal overlay is open or when released outside active panes (for example, over `tab_rail` or window chrome). Remote SSH panes reject local file injection with a non-blocking notice and never auto-upload files.

## Broadcast input

- **Opt-in per tab:** Run **Toggle broadcast input** (`app.toggle-broadcast-input`, unbound by default) from the Command Palette or a custom `[keybindings.*]` binding. It is only available when the active tab has at least two panes and no pane is maximized.
- **What is broadcast:** While enabled on a tab, keyboard input (key presses/releases and committed IME text) and confirmed paste (`ClientMessage::PasteText`, after any multiline confirmation gate) are fanned out to every pane in that tab, using each pane's own input modes (such as bracketed paste framing).
- **What stays isolated:** IME preedit composition, pointer/mouse events, text selection, scrollback navigation, search, and all other tabs remain strictly local to the target pane or tab.
- **Automatic safety shutoffs & visual warning chrome:** Whenever a broadcast-active tab drops to a single pane (via pane close or shell exit) or enters maximize (`Ctrl+Shift+M`), `harbor-server` automatically disables broadcast input. Active broadcast tabs always render a high-contrast warning border around every participating pane, a persistent `BROADCAST` banner with a one-click **Turn off** control, and a broadcast badge/dot on the tab rail—silent broadcast mode is never permitted.

## Environment and directory inheritance

A split uses the source's **current recognized** environment/directory, not its
initial launch directory. Recognition is opt-in: source the existing
[PowerShell or bash integration](../../scripts/shell/README.md#setup) deliberately.
OSC 7 alone is not sufficient. PowerShell reports local location; bash is supplied
an explicit WSL distribution or direct-SSH target. That declaration does not
verify the target, discover nested environments, or guarantee zero-configuration
recognition. Integration is not installed automatically in the new shell.

When an explicit `[shell].directory` is unset and no `OSC 777;harbor;1` project context is active, **SplitPane** inherits a validated local **OSC 7** directory from the focused source pane (`[shell].directory` > validated local OSC 7 > default shell directory fallback). **NewTab (`Ctrl+T`) does not inherit OSC 7 directories.** Harbor validates OSC 7 hostnames locally and rejects remote authorities, UNC paths, traversal forms, and non-existent directories, and does not perform zero-configuration shell profile or script injection (`pwsh` / `cmd.exe` must emit OSC 7/133 explicitly or via opt-in `scripts/shell/` setup).

Only requesting a split authorizes the inherited connection/directory entry;
receiving/rendering metadata alone never connects or changes directory. Normal
WSL/SSH authentication still applies. A pending inherited launch has a dedicated
in-window authentication terminal and Cancel action, without clipboard access.
Its grid follows the mounted 240-logical-pixel-high allocation, current DPI and
accepted terminal metrics through one bounded Host resize admission per turn;
drawing never resizes it. Late-row prompts reflow into the visible grid. Publication
waits for bounded parser progress through the readiness marker, so older buffered
startup clipboard requests cannot become foreground requests after attachment.
Readiness is attempt-qualified; merely spawning `wsl.exe`/`ssh.exe` is not success.

Missing/unusable recognition, startup/connection/cwd failure or the current
60-second startup deadline selects the accepted default `[shell]` policy after
failed-attempt cleanup. Its executable, arguments, directory and environment are
not merged with the failed source. A notice identifies the default-shell result;
it is not inherited success. If default launch also fails, existing sessions
survive and no falsely live pane is published. A later shell exit closes the pane,
not another fallback/restart. This exception applies to split only: named-profile
fail-visible behavior and ordinary New tab launch policy remain separate.

## Geometry and hidden work

New ratios start at half and clamp to 0.05–0.95. Each split reserves a 6 logical
pixel divider and, where possible, 24 logical pixels per immediate side along its
axis; when less than 48 remain, both sides receive half. This is not a recursive
minimum-window-size guarantee. Each terminal subtracts 16 physical pixels of
padding per edge and floors by its accepted cell metrics, with at least 1 row × 2
columns. Tiny panes clip rather than enlarging siblings; invalid/zero geometry
and out-of-range PTY targets are rejected.

All visible panes can update regardless of keyboard focus. Maximized siblings and
inactive-tab panes keep their last valid grid and bounded output ingestion, but
have no mounted terminal draw/cursor schedule provider. Restore measures current
allocation/DPI. Ordinary native resize admission is at most two attempts per Host
turn for published sessions, plus at most one for the sole pending authentication
session; that is not a constant-total-work or latency promise. Configuration reload
still coordinates applicable resources for all live sessions, including hidden
ones, without broadcasting one pane's size to differently sized siblings.

## Current scope and notes

- Workspaces are hosted in `harbor-server` for the lifetime of the server process, but are not persisted across a full daemon restart and cannot move between windows.
- Directory inheritance for `SplitPane` relies on opt-in shell integration (`OSC 7` / `OSC 777`); `NewTab` (`Ctrl+T`) always uses `[shell].directory` or default startup policy.
- For detailed verification coverage across local PowerShell, WSL, SSH, and DPI scenarios, see [development progress](../developer/progress.md).
