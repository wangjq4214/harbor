# Command Palette: Existing-Command Delivery

**Spec ID:** 0030
**Status:** Accepted (owner-confirmed; partial Windows acceptance outstanding)
**Date:** 2026-10-18
**Sources:** [Issue #156](https://github.com/wangjq4214/harbor/issues/156)

## Implemented Contract Summary

The command palette (`Ctrl+Shift+P` default, configurable via `[keybindings.*]`) is implemented in [`crates/harbor-app/src/workspace/palette.rs`](../../crates/harbor-app/src/workspace/palette.rs) and [`crates/harbor-app-ui/src/palette.rs`](../../crates/harbor-app-ui/src/palette.rs), documented for users in [commands.md](../../docs/app/commands.md), and governed by [ADR 0069](../adr/0069-command-palette-source-aware-availability-and-focus.md) (source-aware availability, result-aware focus, disabled items without reason text), [ADR 0070](../adr/0070-shared-application-glass-presets-with-local-overrides.md), [ADR 0076](../adr/0076-native-liquid-glass-material-port.md), and [ADR 0077](../adr/0077-extensible-exclusive-application-popups.md) (`PopupSlot` single-slot exclusivity).

## Delivery and outstanding acceptance

Stable aliases needed by palette test comments: `0001-command-palette/T0001` = tabs/reload; `T0002` = terminal/search actions and destination focus; `T0003` = Windows regression matrix (`E1`–`E9`).

### Outstanding Windows Acceptance (`E1`–`E9`)

Focused unit/mounted tests cover the visible catalog, and native checks observed Chinese candidate commit/cancel, search destinations, alternate-screen rejection, binding reload/display, and field clipboard edits. The following integrated Windows desktop scenarios remain unresolved:

| ID | Unresolved scenario / obligation |
| --- | --- |
| `E1`–`E3`, `E5`–`E7` | Full integrated native matrix across tab/scroll states, clipboard/IME flows, and reload/binding updates |
| `E4` | Alternate-screen availability transitions and pass-through resume under live native interaction |
| `E8` | Integrated palette-initiated multiline paste confirmation completion and destination focus |
| `E9` | Late-result / root-replacement / focus-loss races in native desktop execution |

**Known historical observation:** terminal text behind the palette and overlapping notifications reduced readability; a later material change alone does not establish resolution. See [troubleshooting](../../docs/app/troubleshooting.md#current-limitations). Appearance switching was delivered separately under [ADR 0121](../adr/0121-application-appearance-presets-and-accessibility-fallbacks.md).
