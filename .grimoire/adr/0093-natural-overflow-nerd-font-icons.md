# Natural Overflow for Nerd Font Icons

**Status:** Active
**Date:** 2026-10-27
**Applies to:** `crates/harbor-terminal/src/render/nerd_icons.rs`, `crates/harbor-terminal/src/render/text.rs`, `crates/harbor-terminal/src/render/text/upload.rs`
**Enforced by:** `crates/harbor-terminal/src/render/nerd_icon_tests.rs`
**Revisit when:** Nerd Font icons switch back to cell-clipping or shrink-to-fit presentation.
**Supersedes:** ADR 0092 (retired)
**Sources:** User refinement (translated from Chinese): "The icon still does not look right ... stop clipping it; let it overlap if necessary and overflow naturally."
**Note (2026-12-30):** Nerd Font glyph instance construction moved from `render/text.rs` into `crates/harbor-terminal/src/render/text/upload.rs` with unchanged natural-overflow presentation.

## Context

ADR 0092 retained natural-size artwork but clipped it to its assigned cells and following eligible blanks. The user remains dissatisfied and now explicitly prefers natural overflow, accepting overlap rather than clipping icons to protect neighboring content.

## Decision

- Retain the official Nerd Fonts icon scope and natural artwork size/proportions at the current font, font size and DPI. Private-use membership alone does not select this presentation policy.
- Let icon artwork naturally extend outside its logical cells. Do not clip it to its allocated cells or to a region computed from following eligible blanks; do not shrink, horizontally squeeze or arbitrarily enlarge it to fit.
- Neighboring text, styled/different-background blanks, hyperlinks/protection and cursor/selection/IME occupancy no longer impose an icon-specific clipping boundary. Visual overlap is accepted rather than prevented by clipping or fitting.
- Keep logical allocation and retained content unchanged: do not move or compress neighboring text, add columns/spaces, or change cursor advancement, wrapping, reflow, selection or copied text to accommodate the artwork.
- Ordinary text and emoji presentation policies remain unchanged. This decision changes Nerd-icon presentation, not the terminal model.

## Consequences

- Natural-size artwork is preferred over the previous no-overlap guarantee. Overlap can reduce the readability of neighboring content; the user explicitly accepts this tradeoff.
- Conservative blank borrowing, occupancy-driven clipping, and shrink-to-fit from earlier attempts are superseded.
- Natural overflow is implemented with geometry/native GPU regressions in `crates/harbor-terminal/src/render/nerd_icons.rs`. Broader application/font acceptance is not implied by single-font regression tests.
