# Modern SGR Decoration and Blank Retention Policy

**Status:** Active
**Date:** 2026-10-09
**Applies to:** `crates/harbor-terminal/src/render/decoration.rs`, `crates/harbor-terminal/src/screen/edit/pen_state.rs`
**Enforced by:** `crates/harbor-terminal/tests/modern_sgr_acceptance.rs`, `crates/harbor-terminal/tests/conceal_overline.rs`, `crates/harbor-terminal/src/render/decoration.rs`
**Revisit when:** SGR underline/overline/conceal rules or XTGETTCAP Su reporting change.
**Superseded in part by:** [ADR 0052](./0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md) (Windows ConPTY live-primary tail retention only).

## Context

Modern editors (e.g., Neovim) rely on styled/colored underlines, overlines, and conceal attributes. Harbor needed clear compatibility choices for SGR 21, unknown underline styles, space-cell decorations, conceal semantics, and discovery without claiming Kitty identity.

## Decision

- Support underline styles `4:0`–`4:5` (`4` = single, `24` = off), and interpret SGR `21` as double underline without clearing bold; preserve prior underline state on unknown styles.
- Keep underline style and color independent: SGR `58` accepts indexed/RGB colon and semicolon forms (ignoring out-of-range/incomplete candidates); SGR `59` restores tracking effective foreground; explicit underline colors do not swap under inverse; SGR `24` disables style without clearing color.
- Paint explicit SGR underlines/overlines on space cells as well as glyphs, and retain visibly decorated blanks in history/non-ConPTY primary reflow (without altering default-style tail trimming in [ADR 0046](./0046-trim-ordinary-trailing-spaces-during-primary-reflow.md)); apply OSC 8's single-underline fallback to all non-concealed cells carrying a HyperlinkId (including spaces) when no explicit SGR underline is set (revised 2026-12-29 per Issue #426 so multi-word hyperlinks underline continuously).
- Implement SGR `8`/`28` conceal/reveal as presentation-only foreground suppression (preserving backgrounds, source text, width, and copy; conceal is not redaction).
- Report authoritative pen state via DECRQSS SGR and advertise `Su` via XTGETTCAP without changing `TERM` or claiming Kitty identity.

## Consequences

- Renderer visibility and retained blank classification agree under [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md), subject to [ADR 0052](./0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md) in the ConPTY live-primary region.
