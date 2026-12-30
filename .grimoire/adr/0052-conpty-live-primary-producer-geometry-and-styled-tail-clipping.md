# ConPTY Live Primary Producer Geometry and Styled-Tail Clipping

**Status:** Active
**Date:** 2026-10-09
**Applies to:** `crates/harbor-terminal/src/primary_reflow.rs`, `crates/harbor-terminal/src/primary_reflow/pack.rs`, `crates/harbor-terminal/src/screen/resize.rs`
**Enforced by:** `crates/harbor-terminal/tests/conpty_styled_tail_resize.rs`
**Revisit when:** Bundled Windows ConPTY adopts Harbor-aligned reflow for trailing styled blanks.
**Supersedes in part:** [ADR 0046](./0046-trim-ordinary-trailing-spaces-during-primary-reflow.md) and [ADR 0051](./0051-modern-sgr-decoration-and-blank-retention-policy.md) (Windows ConPTY live-primary tail retention only).
**Note (2026-12-30):** ConPTY live-primary geometry and styled-tail packing helpers moved from `primary_reflow.rs` into `crates/harbor-terminal/src/primary_reflow/pack.rs` with unchanged behavior.

## Context

Windows ConPTY owns the terminal geometry used by subsequent cooked-input repaints (`CUP` + `ED`). When Harbor's primary reflow preserved trailing styled/decorated blanks by creating extra physical rows that ConPTY itself did not count, pending cmd input and prompts were overwritten on repaint.

## Decision

- In the **Windows ConPTY producer-owned live-primary region only**, prioritize agreement with producer text and cursor geometry: a style-only trailing blank suffix must not independently create extra physical rows.
- Preserve attributes of that suffix within target-row capacity and clip/discard overflowing style-only tail capacity without promising restoration on widening or hidden off-grid storage.
- Only the final old source row has a trimmable tail; already soft-wrapped (`wrapForced`) prefixes retain producer geometry, and actual text, interior spaces, hard line boundaries, wide-cell invariants, and concealed text remain intact.
- Keep retained scrollback history and non-ConPTY primary reflow under [ADR 0046](./0046-trim-ordinary-trailing-spaces-during-primary-reflow.md) and [ADR 0051](./0051-modern-sgr-decoration-and-blank-retention-policy.md), preserving `PreserveLiveTop` boundary protection without projecting history into producer live coordinates. Alternate screens remain rectangular.

## Alternatives Rejected

- Maintaining full live-tail retention while patching/replacing bundled ConPTY (no verified upstream fix available) or adding hidden off-grid coordinate storage, shell-name heuristics, or ED/CUP suppression.

## Consequences

- Scoped, explicit information loss for overflowing style-only tails in ConPTY's live-primary region in exchange for accurate cooked-input repaint alignment.
