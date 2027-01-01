# Pane workspaces

English | [Chinese (zh-CN)](../zh-CN/app/panes.md)

[Application guide](README.md) · [Commands](commands.md) · [Shell integration](../../scripts/shell/README.md)

A tab is a workspace containing independent terminal sessions. Splitting does not
mirror the source PTY, replay its foreground program/history, or relaunch a saved
agent. Layout persistence is opt-in via `[workspace].restore_session = true`
(see [workspace layout restoration](configuration.md#workspace-layout-restoration-workspace));
workspaces cannot move between windows.

## Split, focus and close

- **Ctrl+Shift+D** splits left/right; **Ctrl+Shift+E** splits top/bottom.
  Pane-cycle keys below describe the US bracket keys; their configured logical
  symbols are `}` / `{` with Ctrl+Shift (see [shortcut semantics](commands.md#built-in-shortcuts)).
- Click a terminal to focus it, or use **Alt+Left / Alt+Right / Alt+Up / Alt+Down** (`app.focus-pane-*`) for spatial directional focus across the split layout. Directional focus selects the nearest geometric neighbor (preferring maximum perpendicular overlap, breaking ties by shortest edge distance) and clamps at outer edges without wrapping. **Ctrl+Shift+] / Ctrl+Shift+[** continue to cycle panes in creation order with wrapping.
- Hover over the transparent gap between panes for the resize cursor and drag to adjust the split ratio, or press **Alt+Shift+Left / Alt+Shift+Right / Alt+Shift+Up / Alt+Shift+Down** (`app.resize-pane-*`) to step the nearest matching-axis ancestor split by `±0.05` (clamped to `0.05–0.95`). Both mouse drags and keyboard divider resizing synchronize to `harbor-server`, so adjusted ratios persist across topology updates and client reattach.
- **Ctrl+Shift+M** (`app.maximize-pane`) maximizes/restores the focused pane without destroying siblings or the split tree:
  - In multi-pane tabs, each pane shows a subtle translucent bar at top-center that expands on hover into a compact liquid-glass action pill with pane-targeted **Maximize / Restore** and **Close** controls (single-pane tabs stay unobscured; there is no right-click context menu).
  - While a pane is maximized, a persistent top-center liquid-glass pill (`Maximized (1/N) · Restore`, showing the active shortcut tooltip) and a zoomed badge on the corresponding tab-rail item indicate hidden siblings.
  - Invoking `SplitHorizontal`, `SplitVertical`, `FocusLeft/Right/Up/Down`, `Next`, `Previous`, or `ResizeLeft/Right/Up/Down` while maximized automatically exits maximized state first and then executes the command. **Toggle broadcast input** (`app.toggle-broadcast-input`) stays disabled while maximized and clears automatically when entering maximize.
- **Ctrl+W** closes only the focused pane. **Ctrl+Shift+W** closes the entire tab,
  as does its rail close control. Explicit `app.close-active-tab` overrides still
  mean whole-tab close; rebinding does not change command meaning.
- A session shell exiting closes that pane by default (`[shell].exit_behavior = "close"`); a foreground program finishing does not. Closing the focused leaf selects the first surviving pane in creation order; an unfocused exit preserves the survivor's actual focus (including rail/editor focus). The last pane closes its tab; the final tab closes the window without a replacement shell.
- Setting `[shell].exit_behavior` (or per-profile `[profiles.<id>].exit_behavior`) to `"hold"` keeps exited panes visible with a bottom-center floating Liquid Glass pill (**Restart** / **Close** controls, compact `Exited · N` label, and unobscured terminal output) and full read-only inspection (scrollback, selection/copy, search, `shell.open-output-in-editor`, and `harbor ctl capture`). Setting `"hold_on_error"` closes clean `0` exits and holds nonzero or unknown exit codes. While a held-exited pane is focused (outside modals, search, and Vi Copy Mode), press **Enter**—or run `pane.restart` from the Command Palette—to restart it in place with the original launch configuration, preferring the last validated local CWD (`OSC 9;9` / `OSC 7`) with fallback to the initial directory. Held panes ignore `Broadcast Input` and reject `harbor ctl send`.

Commands are also available through the palette and the configurable registry.
See [all IDs/defaults](commands.md#built-in-shortcuts) before changing bindings.
Search, input and selection operate on the intended session, not every pane unless broadcast input is explicitly enabled for that tab.
Pending paste/OSC 52 confirmation remains tied to its original live source;
closing or exiting that source cannot redirect approval to a sibling. The existing
separate confirmation-window input gate is unchanged.

## Drag to rearrange

In unmaximized multi-pane tabs, press and drag a pane's top-center indicator bar past the movement threshold to rearrange it (press `Esc` to cancel without changing layout):

- **Within-tab swap or edge split:** Drop onto another pane's **center** to swap the two panes in-place while preserving tree structure and split ratios. Drop onto its **top / bottom / left / right edge** to detach the dragged pane and split the target pane on that side.
- **Tab-rail detach or merge:** Drop onto empty space, between items, or into a tab group on `tab_rail` to detach the pane into a new tab at that position (inheriting group membership) without restarting the PTY. Drop directly onto another tab item to merge immediately as a horizontal split beside that tab's focused pane (auto-restoring the target tab if maximized) without restarting the PTY. Detaching down to a single pane automatically disables `Broadcast Input` on the source tab.

## Tab rename, color tags, and close-protection pinning

Right-click any regular tab in the tab rail (or invoke the unbound `tab.*` commands from the Command Palette) to organize tabs and prevent accidental closure:

- **Manual tab rename (`tab.rename`, `tab.clear-name`):** Assign a custom title that takes precedence over dynamic `OSC 0`/`OSC 2` titles in the tab rail and tooltips. `harbor-server` continues tracking the live dynamic title underneath, so submitting an empty name or running `tab.clear-name` immediately restores it (stripping control characters, trimming whitespace, and capping length at 120 characters).
- **Preset color tags (`tab.set-color.*`, `tab.clear-color`, `app.tab-group-set-color.*`, `app.tab-group-clear-color`):** Tag ungrouped tabs or `TabGroup`s with one of seven named presets (`Red`, `Orange`, `Yellow`, `Green`, `Cyan`, `Blue`, `Purple`) or clear the tag via a single-row circular swatch picker (with an outer white stroke ring on the selected circle). Tag colors resolve through application chrome tokens for `Dark`, `Light`, and `HighContrast` modes independently of terminal color themes. A `TabGroup` owns a single color inherited by its member tabs: grouped tabs hide per-tab color options, disable `tab.set-color.*`/`tab.clear-color`, and clear any independent tab color when moved into a group. Both `Expanded` (accent bar) and `Compact` (corner dot) rails preserve icon alignment.
- **Close-protection pinning (`tab.toggle-pin`):** Pinning floats a tab into a contiguous pinned zone at the top of its container (the ungrouped top-level rail or its owning `TabGroup`) without removing it from its group; unpinning moves it to the start of that container's unpinned zone. Pinned tabs display a vector pin icon **before** the title (keeping tab state separate from right-side shell status badges while preserving unread visibility). User attempts to close a pinned tab (`Ctrl+Shift+W`, close button, context menu **Close tab**, or `Ctrl+W` on its last remaining pane) open an in-window confirmation overlay before closing. Closing a non-last pane inside a multi-pane pinned tab and natural shell exit (`exit` / PTY EOF) proceed without confirmation.
- **Persistence:** When `[workspace].restore_session = true`, tab `custom_title`, `color_tag`, `pinned`, and group `color_tag` are persisted in `workspace-state.json` (and persistent group `color_tag` in `tab-groups.json`); older snapshots missing these fields default to `null` / `false`.

## Floating scratchpad terminal

Press **Ctrl+Shift+J** (`app.toggle-scratchpad`) to open or minimize a single window-wide, `harbor-server`-owned floating terminal independent of regular tabs and `rail_order`:

- **Launch & CWD:** Uses default `[shell]` settings and inherits the active pane's validated local CWD, falling back to `[shell].directory` and then `~`.
- **Window behavior & layering:** Drag via the top header bar and resize from all 8 edges/corners (clamped to the main window bounds and remembered for the session). Renders above the workspace and tab rail and below modal popups (`Command Palette`, confirmation overlays), routes `Esc` directly to its PTY, and collapses on outside click or **Minimize** into a bottom-right ghost-fading corner pill while keeping the PTY alive.
- **Lifecycle & scope:** Click **Promote to Tab** (`app.promote-scratchpad-to-tab`) to move the live session into a regular tab without restarting the PTY. Click **Close** (`app.close-scratchpad`) or exit the shell to terminate it. The scratchpad is excluded from cold-start `[workspace].restore_session` snapshots and `harbor ctl` v1.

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

Split-pane directory resolution follows: source/active pane validated local `OSC 9;9` / `OSC 7` CWD (including controlled local reparse points, WSL `--cd`, and Git Bash `/c/...` translation) → owning `group.default_directory` → source `initial_directory` (only when ungrouped or the owning group has no `default_directory`) → `[shell].directory` → `~`. Same-group `NewTab` also prioritizes the active pane's validated local CWD before `group.default_directory` → `[shell].directory` → `~`, whereas ungrouped `NewTab` (`Ctrl+T`) uses `[shell].directory` → `~`. Harbor validates local hostnames and rejects remote authorities, UNC shares (except allowlisted `OSC 9;9` WSL UNC strictly for `wsl.exe --cd`), traversal forms, and non-existent directories, and does not perform zero-configuration shell profile or script injection.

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

- Workspaces are hosted in `harbor-server` for the lifetime of the server process; opt-in cold-start layout restoration is available via `[workspace].restore_session = true` (see [workspace layout restoration](configuration.md#workspace-layout-restoration-workspace)). Cross-window pane movement is not supported.
- Splits and same-group new tabs inherit validated local `OSC 9;9` / `OSC 7` directories from the active/source pane; ungrouped `NewTab` (`Ctrl+T`) uses `[shell].directory` or default startup policy.
- For detailed verification coverage across local PowerShell, WSL, SSH, and DPI scenarios, see [development progress](../developer/progress.md).
