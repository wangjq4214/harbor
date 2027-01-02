# Commands and shortcuts

English | [Chinese (zh-CN)](../zh-CN/app/commands.md)

[Application guide](README.md) · [Configuration](configuration.md) · [User workflows](getting-started.md)

## Built-in shortcuts

Shortcuts use exact simultaneous modifiers, not multi-stroke sequences. These are application command IDs, **not shell commands or CLI subcommands** (for scripting Harbor over IPC, see [CLI control plane](cli.md)).

Pane-cycle defaults use logical `}` / `{` with Ctrl+Shift (the `]` / `[` keys on
US layouts). For explicit TOML bindings use `key = "}"` / `key = "{"` with
`modifiers = ["ctrl", "shift"]`. Punctuation is matched as reported by the
keyboard layout, not converted to its unshifted symbol; plain text and explicitly
configured `[` / `]` bindings retain their existing meaning. Rebind as needed on
other layouts.

| Command ID | Built-in shortcut | Meaning / context |
| --- | --- | --- |
| `app.command-palette` | Ctrl+Shift+P | Open/focus the command palette for existing application commands |
| `app.reload-configuration` | Ctrl+Shift+R | Strict reload of the retained configuration path; independent of watcher |
| `app.export-diagnostics` | None | Export a redacted diagnostic bundle (`summary.json` and bounded log/crash tails) |
| `app.new-tab` | Ctrl+T | Create/activate an ordinary session using `[shell]` |
| `app.open-profile` | None | Open the shared named-profile chooser |
| `app.tab-group-new` | None | Create a new vertical tab group (name, optional default directory, persistence toggle) |
| `app.tab-group-edit` | None | Edit the active tab group's name and optional default directory |
| `app.tab-group-toggle-collapse` | None | Collapse or expand the active tab group in the vertical rail |
| `app.tab-group-toggle-persistent` | None | Toggle whether the active tab group definition persists to `tab-groups.json` |
| `app.tab-group-clear-color` | None | Clear the active tab group's preset color tag |
| `app.tab-group-set-color.red` / `orange` / `yellow` / `green` / `cyan` / `blue` / `purple` | None | Set the active tab group's preset color tag (inherited by member tabs) |
| `app.tab-group-delete` | None | Delete the active tab group definition without closing its member tabs (ungroups them) |
| `app.close-pane` | Ctrl+W | Close focused pane; last pane closes its tab |
| `pane.restart` | *(unbound)* | Restart focused held-exited pane in place (also triggered by `Enter` when focused) |
| `app.close-active-tab` | Ctrl+Shift+W | Close the entire active tab and all its sessions; final tab closes the window |
| `app.split-horizontal` | Ctrl+Shift+D | Independent left/right split in the source context, or default-shell fallback |
| `app.split-vertical` | Ctrl+Shift+E | Independent top/bottom split |
| `app.next-pane` | Ctrl+Shift+] | Next pane in creation order, wrapping |
| `app.previous-pane` | Ctrl+Shift+[ | Previous pane in creation order, wrapping |
| `app.focus-pane-left` | Alt+Left | Focus nearest geometric pane to the left (multi-pane; auto-restores if maximized) |
| `app.focus-pane-right` | Alt+Right | Focus nearest geometric pane to the right (multi-pane; auto-restores if maximized) |
| `app.focus-pane-up` | Alt+Up | Focus nearest geometric pane above (multi-pane; auto-restores if maximized) |
| `app.focus-pane-down` | Alt+Down | Focus nearest geometric pane below (multi-pane; auto-restores if maximized) |
| `app.resize-pane-left` | Alt+Shift+Left | Step nearest horizontal ancestor split `-0.05` (multi-pane; auto-restores if maximized) |
| `app.resize-pane-right` | Alt+Shift+Right | Step nearest horizontal ancestor split `+0.05` (multi-pane; auto-restores if maximized) |
| `app.resize-pane-up` | Alt+Shift+Up | Step nearest vertical ancestor split `-0.05` (multi-pane; auto-restores if maximized) |
| `app.resize-pane-down` | Alt+Shift+Down | Step nearest vertical ancestor split `+0.05` (multi-pane; auto-restores if maximized) |
| `app.toggle-broadcast-input` | None | Toggle per-tab keyboard/IME/paste broadcast across panes (multi-pane, unmaximized) |
| `app.maximize-pane` | Ctrl+Shift+M | Maximize/restore the focused pane |
| `app.toggle-scratchpad` | Ctrl+Shift+J | Toggle the window-wide floating scratchpad terminal (open/focus or minimize to the bottom-right corner pill) |
| `app.promote-scratchpad-to-tab` | None | Promote the live floating scratchpad session into a new regular tab without restarting the PTY |
| `app.close-scratchpad` | None | Close and terminate the live floating scratchpad session |
| `app.next-tab` | Ctrl+Tab | Next tab, wrapping |
| `app.previous-tab` | Ctrl+Shift+Tab | Previous tab, wrapping |
| `tab.rename` | None | Open the rename modal for the active tab (empty input restores the dynamic title) |
| `tab.clear-name` | None | Clear the active tab's custom name and immediately restore its dynamic title |
| `tab.toggle-pin` | None | Pin or unpin the active tab (confirm-before-close plus container-scoped pin-to-top) |
| `tab.clear-color` | None | Clear the active ungrouped tab's preset color tag |
| `tab.set-color.red` / `orange` / `yellow` / `green` / `cyan` / `blue` / `purple` | None | Set the active ungrouped tab's preset color tag (`Red`, `Orange`, `Yellow`, `Green`, `Cyan`, `Blue`, or `Purple`) |
| `app.toggle-tab-rail-compact` | Ctrl+Shift+\ | Toggle the docked tab rail between Expanded (`200dp`) and Compact (`56dp`) |
| `app.toggle-tab-rail-hidden` | Ctrl+Shift+B | Hide the docked tab rail to a top-left floating button or restore the remembered docked state |
| `app.next-attention-pane` | Ctrl+Shift+A | Cycle pending-attention panes in tab-rail + pane order, auto-expanding collapsed tab groups and clearing the target pane's attention mark |
| `app.resume-sessions` | None | Open the in-window confirmation overlay to inspect, resume, or discard persisted OSC 7577 resume records |
| `app.select-tab-1` | Ctrl+1 | Select position 1 if present |
| `app.select-tab-2` | Ctrl+2 | Select position 2 if present |
| `app.select-tab-3` | Ctrl+3 | Select position 3 if present |
| `app.select-tab-4` | Ctrl+4 | Select position 4 if present |
| `app.select-tab-5` | Ctrl+5 | Select position 5 if present |
| `app.select-tab-6` | Ctrl+6 | Select position 6 if present |
| `app.select-tab-7` | Ctrl+7 | Select position 7 if present |
| `app.select-tab-8` | Ctrl+8 | Select position 8 if present |
| `app.select-tab-9` | Ctrl+9 | Select position 9, not last |
| `app.appearance-system` | None | Use system appearance preset as a temporary session override |
| `app.appearance-dark` | None | Switch application appearance to Dark preset (session override) |
| `app.appearance-light` | None | Switch application appearance to Light preset (session override) |
| `app.appearance-high-contrast` | None | Switch application appearance to High contrast preset (session override) |
| `app.appearance-toggle-reduced-transparency` | None | Toggle reduced-transparency solid-surface fallback for the running session |
| `app.appearance-toggle-reduced-motion` | None | Toggle reduced-motion fallback for the running session |
| `app.appearance-reset` | None | Clear any session appearance override and restore the `[appearance]` config baseline |
| `terminal.copy` | Ctrl+Shift+C | Copy selection, or empty text without one; clear selection |
| `terminal.copy-or-interrupt` | Ctrl+C | Copy nonempty selection; otherwise pass through to child |
| `terminal.paste` | Ctrl+V | Host clipboard paste (text first, multiline confirmation, or PNG screenshot path fallback when `[clipboard].paste_image_path = true`) |
| `terminal.page-up` | PageUp | Primary-buffer page review; alternate screen passes through |
| `terminal.page-down` | PageDown | Primary-buffer page review; alternate screen passes through |
| `terminal.scroll-to-top` | Home | Primary-buffer top; alternate screen passes through |
| `terminal.scroll-to-bottom` | End | Primary-buffer bottom; alternate screen passes through |
| `terminal.zoom-in` | Ctrl+= | Increase terminal font size for the current client session (`+2.0`, max `144.0`; never writes `config.toml`) |
| `terminal.zoom-out` | Ctrl+- | Decrease terminal font size for the current client session (`-2.0`, min `6.0`; never writes `config.toml`) |
| `terminal.zoom-reset` | Ctrl+0 | Reset terminal font size back to the active `config.toml` `[font].size` baseline |
| `terminal.clear-scrollback` | None | Clear primary scrollback history while keeping the live screen intact; alternate screen passes through |
| `terminal.reset` | None | Perform a safe hard terminal state reset (`RIS`) without killing the running shell |
| `terminal.search` | Ctrl+Shift+F | Open/refocus session search |
| `terminal.search-next` | F3 | Next match in current scope, wrapping across panes/tabs and auto-expanding collapsed tab groups |
| `terminal.search-previous` | Shift+F3 | Previous match in current scope, wrapping across panes/tabs and auto-expanding collapsed tab groups |
| `terminal.search-toggle-case-sensitive` | None globally | Toggle Unicode case-sensitive matching (`Aa`) in the open search bar |
| `terminal.search-toggle-regex` | None globally | Toggle bounded linear-time single-line regex matching (`.*`) in the open search bar |
| `terminal.search-cycle-scope` | None globally | Cycle search scope (`Current pane` → `Current tab` → `All tabs`) in the open search bar |
| `terminal.search-close` | None globally | Close/cancel search, restore terminal focus |
| `terminal.quick-select` | Ctrl+Shift+Space | Overlay keyboard hint badges over visible URLs, paths, UUIDs, IPs, and Git SHAs in the focused terminal (lowercase copies; Shift/uppercase pastes) |
| `terminal.vi-copy-mode` | Ctrl+Shift+X | Enter Vi / Copy mode on the primary screen for keyboard-driven scrollback navigation (`hjkl`, word/line/page motions), visual selection (`v`/`V`/`Ctrl+V`, `o` swap), and yank (`y`/`Enter`/`yy`) |
| `shell.previous-prompt` | Ctrl+Shift+Up | Scroll primary buffer to previous tracked OSC 133 prompt; alternate screen passes through |
| `shell.next-prompt` | Ctrl+Shift+Down | Scroll primary buffer to next tracked OSC 133 prompt; alternate screen passes through |
| `shell.previous-failed-command` | Unbound | Scroll primary buffer to previous failed OSC 133 command (`D;<nonzero>`); alternate screen passes through |
| `shell.next-failed-command` | Unbound | Scroll primary buffer to next failed OSC 133 command (`D;<nonzero>`); alternate screen passes through |
| `shell.copy-command-output` | Ctrl+Shift+O | Select and copy unwrapped output of the navigated or latest OSC 133 command; alternate screen passes through |
| `shell.open-output-in-editor` | Unbound | Open unwrapped output of the navigated, selected, or latest OSC 133 command in an external editor, falling back to the current visible screen when unavailable or in the alternate screen (read-only; `[editor]` → `$VISUAL` → `$EDITOR` → `notepad.exe`) |

Search commands consume their shortcuts even if no search or match is available; unbind them to allow those keys through. Escape in the query field closes search (or first cancels IME composition); Enter/Shift+Enter navigate. There is **no global Escape binding**.

All search-bar controls are icon-only buttons with tooltips reflecting active state and current scope:

- **Match case (`Aa`, default on):** toggles Unicode case-folding for literal and regex matching.
- **Regular expression (`.*`, default off):** compiles patterns with bounded NFA/DFA size limits (linear-time, no backtracking/ReDoS) over a single logical line (soft wraps join across pages; hard breaks reset the matcher). Zero-width matches never emit empty ranges. Invalid syntax reports `Invalid regex` and oversized patterns report `Regex too large`, clearing highlights while keeping the query editable.
- **Scope cycle (`Current pane` → `Current tab` → `All tabs`, default `Current pane`):** orders matches deterministically by tab-rail order → pane layout order → row/column order and caps total matches at `1024` across scoped panes (`partial/limited`). Oversized single logical lines exceeding the `64 KiB` scan buffer cap also report `partial/limited`. Stepping across a pane or tab boundary switches focus, scrolls to the revalidated match, auto-expands any collapsed tab group containing the target tab, and keeps the search bar open. Visible matching panes in the active tab display highlights simultaneously.
- **Cooperative status:** queries remain capped at `128` UTF-8 bytes and advance cooperatively on server/host ticks; searches running longer than `200 ms` show `Searching…`. Opening search from a closed state resets `Aa`, `.*`, and scope to defaults (`case_sensitive = true`, `regex = false`, `scope = Current pane`).

### Attention and status notifications

Non-focused panes are marked as requiring attention when they receive `OSC 7501` `waiting_input` or `error`, an `OSC 9` / `OSC 777;notify` notification, or `OSC 9;4` `error` (`2`) or `paused` (`4`). Focusing the pane (or jumping via `app.next-attention-pane` / **Ctrl+Shift+A**) clears its attention mark. Notifications are rate-limited by `harbor-server` (default `3 / 5s` per session, `10 / 5s` global): foreground focused panes show only the non-focus-stealing `NotificationCard`, while backgrounded/detached or unfocused panes emit a `Shell_NotifyIconW` (`NIF_INFO`) tray notification whose click wakes and focuses the originating pane. Active-pane `OSC 9;4` progress is mirrored to the Windows taskbar via `ITaskbarList3` and cleared on `0`, `RIS`, detach, or tab switch to a pane without progress.

## Command palette

Press **Ctrl+Shift+P** to open/focus the query. The integrated catalog includes configuration reload; diagnostic bundle export (`app.export-diagnostics`); tab, vertical tab group (`app.tab-group-*`), and pane creation, closing, directional focus (`app.focus-pane-*`), divider resizing (`app.resize-pane-*`), broadcast input toggling (`app.toggle-broadcast-input`), and creation-order navigation; pane maximize/restore; floating scratchpad controls (`app.toggle-scratchpad`, `app.promote-scratchpad-to-tab`, `app.close-scratchpad`); numeric tab selection (1–9); live application appearance switching (`app.appearance-*`); runtime terminal font zoom (`terminal.zoom-in`, `terminal.zoom-out`, `terminal.zoom-reset`), scrollback clearing (`terminal.clear-scrollback`), and safe hard reset (`terminal.reset`); terminal copy/paste and primary-buffer scrolling; OSC 133 prompt navigation and command-output copy/open (`shell.previous-prompt`, `shell.next-prompt`, `shell.previous-failed-command`, `shell.next-failed-command`, `shell.copy-command-output`, `shell.open-output-in-editor`); and current-session search open/close/next/previous. `terminal.copy-or-interrupt` is deliberately hidden: palette Copy always copies, including empty text without a selection. Named-profile and quick-save flows, plus interrupted-session review (`app.resume-sessions`), are also available. Appearance commands and terminal font zoom apply immediate **in-memory session overrides** without writing `config.toml`; reloading configuration (`app.reload-configuration` or saving `config.toml`) clears session overrides back to the file baseline. See [configuration](configuration.md#application-appearance) and [pane workspaces](panes.md).

Type a **case-insensitive subsequence** (fuzzy match) of a display label or stable command ID. Results are ranked deterministically, preferring prefix, consecutive, and word-boundary matches and prioritizing label matches over ID-only matches. Matched characters are highlighted in the result label; when a query matches only the command ID, the command is included and ranked without highlighting unrelated label characters. An empty query exposes the catalog in its default order; no matches shows an empty state and cannot execute. Up/Down selects a row; Enter invokes it once. Rows show accepted **effective** shortcuts, including multiple alternatives and `Unbound`, rather than superseded defaults. Accepted configuration reload updates them; a rejected reload retains the prior bindings. The opener ID is `app.command-palette`, configurable with the grammar below.

Unavailable rows are disabled without reason text or tooltips—for example, scrolling in the alternate screen, a missing tab position, or closed search. Invocation rechecks context; rejecting a palette action does not send Enter or a scroll key to the terminal. Successful and no-change invocations show no notice; the palette closing and the action's own effect (including the separate paste-confirmation window) are the feedback. Rejected and failed invocations show a notice naming the command and reason, and a later success retires it. Reload errors are independent notices and also auto-close after three seconds; a palette result is not a promise of new search matches or successful execution of pasted shell text.

The query uses the reusable single-line editor: caret/selection, Unicode-safe edits, Ctrl+A/C/X/V, Ctrl+Z undo, and Ctrl+Y/Ctrl+Shift+Z redo. Clipboard shortcuts edit the field, not terminal input or selection. IME preedit does not filter until committed; confirming a candidate does not invoke a command. Escape first cancels composition, then closes the palette on a separate press.

Cancel returns to terminal interaction. Tab actions target the resulting active terminal; closing the final tab requests window closure. Search open and match navigation target the search editor; search close restores the terminal. Copy, scroll and reload return to terminal interaction. Paste preserves the separate confirmation window and its input gate rather than restoring palette focus. Losing window focus closes the palette; reopen it after returning. Note that terminal text may show faintly through translucent palette glass depending on backdrop contrast; see [development progress](../developer/progress.md) for current verification notes.

## Named-profile chooser

Select **New session from profile…** (`app.open-profile`, unbound by default) or the rail's **New from profile…** control. The same palette has no separate title/header: its first row contains a left-arrow return icon, the filtering field, and a right-hand checkmark confirmation icon, using the search panel's icon-button styling. Both palette levels use the same field height (current UI line height plus 12dp padding). The side buttons follow that height without enlarging the field; their artwork and the input caret stay vertically centered. The field filters profile names and stable IDs with the same case-insensitive subsequence fuzzy matching, deterministic ranking, and matched-character highlighting on both the profile name and ID. Up/Down selects; Enter, the checkmark or a row click launches once. Confirmation is disabled with no valid selection or while a launch is pending. Empty/no-match results do nothing. Escape first cancels composition, then returns to a fresh command list; another Escape closes it. Mouse Back performs the same return.

Accepted reloads update choices; rejected candidates retain them. A removed selection cannot turn into another profile by list position. Edited/deleted queued recipes are rejected; select again. Successful launch targets the resulting terminal; creation failure shows a notice and leaves existing sessions intact. Replacing search or the palette retires the old editor rather than suspending/restoring it. Existing native paste-confirmation gating is unchanged.

## Where shortcuts apply

Ctrl+C without selection reaches the shell. PageUp/PageDown/Home/End, `terminal.clear-scrollback` (when bound), `terminal.vi-copy-mode` (**Ctrl+Shift+X**), and the shell workflow shortcuts (`shell.previous-prompt`, `shell.next-prompt`, `shell.previous-failed-command`, `shell.next-failed-command`, `shell.copy-command-output`) operate on the primary buffer and pass through in alternate-screen applications. `terminal.reset` and font zoom shortcuts remain available in both primary and alternate screens. `terminal.quick-select` (**Ctrl+Shift+Space**) also works in both primary and alternate screens on the currently focused terminal (including an expanded floating scratchpad): it freezes visible matches on entry, narrows candidates as you type prefix characters (`Backspace` steps back, `Esc`/`Ctrl+C` or clicking outside cancels), copies the matched token when the final key is lowercase, and pastes directly into the terminal when the final key uses Shift/uppercase. `shell.open-output-in-editor` is also available in both screens, opening tracked OSC 133 command output on the primary buffer and falling back to the visible viewport when absent, empty, evicted, or in the alternate screen.

The focused search or palette field handles its own editing shortcuts, including Ctrl+A/C/X/V/Z/Y. These modify the query, not terminal selection or input. While a confirmation window is open, terminal input is blocked.

## Override grammar

Use the selected [configuration file](configuration.md#configuration-location):

```toml
[keybindings.app.command-palette]
bindings = [{ modifiers = ["ctrl", "shift"], key = "p" }]

[keybindings.app.new-tab]
bindings = [{ modifiers = ["ctrl"], key = "n" }]

[keybindings.terminal.paste]
bindings = [
  { modifiers = ["ctrl"], key = "v" },
  { modifiers = ["shift"], key = "insert" },
]

[keybindings.terminal.page-up]
bindings = []
```

- Omission keeps a command's built-in chords. A present `bindings` array **replaces** them; an empty array unbinds. Multiple records provide alternative chords, not a sequence.
- Each record requires `modifiers` and `key`; extra fields are invalid.
- Modifier tokens (trimmed, ASCII-case-insensitive): `ctrl`/`control`, `shift`, `alt`, `meta`/`super`/`win`. Repeating aliases for the same modifier is invalid. Use `[]` for no modifiers.
- Key tokens (trimmed, ASCII-case-insensitive): one non-control character, or `tab`, `enter`, `space`, `escape`/`esc`, `backspace`, `insert`, `delete`, `home`, `end`, `pageup`/`page-up`, `pagedown`/`page-down`, `up`, `down`, `left`, `right`.
- **Current limitation:** built-in F3/Shift+F3 exist, but custom function-key strings such as `"f3"` are not accepted. Omit those command tables to retain defaults, unbind them, or replace them with supported keys.
- Unknown IDs, unsupported tokens, repeated chords within a command, or conflicts across commands—including defaults of omitted commands—are errors. Startup restores the complete default binding table; live reload rejects the whole candidate. Reassigning an occupied chord requires removing/replacing its previous owner's binding too.

The example above adds Shift+Insert; it is not a built-in default.
