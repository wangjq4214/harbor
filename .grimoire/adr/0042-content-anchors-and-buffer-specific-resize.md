# Content Anchors and Buffer-Specific Resize

**Status:** Accepted
**Date:** 2026-09-20
**Superseded in part by:** [ADR 0046](./0046-trim-ordinary-trailing-spaces-during-primary-reflow.md) and [ADR 0052](./0052-conpty-live-primary-producer-geometry-and-styled-tail-clipping.md) (trailing-space trimming and Windows ConPTY live-primary styled-tail clipping).

## Context

Storing selection and review positions as physical `(generation, column)` coordinates breaks across width changes, and applying the same resize policy to both buffers corrupts full-screen alternate-screen apps that treat the terminal as a two-dimensional drawing surface.

## Decision

- Distinguish meaningful blank content (printed spaces, styled or hyperlinked blanks) from unwritten capacity and generated wide-cell padding; explicit blank lines remain logical boundaries.
- Assign each logical line a monotonic non-reused identity shared across soft-wrapped rows. Represent durable positions (selections, review viewport, cursors) as content anchors `(logical line identity, logical offset, affinity)`; physical `(generation, column)` is only a derived projection.
- Reflow primary and scrollback logical lines on width changes (decoding to temporary logical atom streams, normalizing minimum width to 2 columns so width-2 glyphs always project validly), while resizing active or parked alternate screens rectangularly and reflowing any saved primary screen independently.
- On primary height changes, anchor the live bottom and cursor (shrinking moves top rows to scrollback; growing pulls newest history back before adding blank rows) and keep review tied to its content anchor.
- Enforce post-reflow capacity oldest-first, marking partial lines head-truncated and invalidating anchors in evicted content (moving evicted review anchors to the oldest retained position; invalidating a whole selection if either endpoint is lost).
- Build resize state transactionally (prepare new buffers/mappings first, resize PTY, then commit via allocation-free infallible swap; discard prepared state on PTY failure).

## Consequences

- Selections, review positions, and cursors preserve logical content identity across width changes and invalidate explicitly on content destruction or eviction.
- Alternate-screen apps remain responsible for redrawing after resize while primary scrollback stays intact on exit.
