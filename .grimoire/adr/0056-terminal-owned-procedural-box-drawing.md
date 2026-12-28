# Terminal-Owned Procedural Box Drawing

**Status:** Active
**Date:** 2026-10-11
**Applies to:** `crates/harbor-terminal/src/render/box_drawing.rs`
**Enforced by:** `crates/harbor-terminal/src/render/box_drawing_tests.rs`
**Revisit when:** Box-drawing characters U+2500-U+257F switch back to font-glyph rasterization.

## Context

Rasterizing box-drawing characters (U+2500–U+257F) as ordinary font glyphs in `harbor-text` caused seams, uneven stroke alignment, and bearing clipping between adjacent cells under font and DPI changes.

## Decision

- Render supported box-drawing characters procedurally inside `harbor-terminal` from consistent cell boundaries and pixel-alignment rules, keeping `harbor-text` font resolution and the scalar `GlyphAtlas` unchanged for ordinary text and widget text.
- Compute each cell's geometry solely from its character and viewport (no cross-cell neighbor inspection), preserving intentional gaps in dashed glyphs and bounded dirty-row invalidation.
- Store box-drawing and underline/decoration geometry in separate demand-bounded renderer buffers, preserving authoritative source text, width, selection/copy, conceal/inverse semantics, and [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)'s GPU-independent core.
- Keep the existing physical-font-size policy across DPI-only transitions and update metrics/renderer resources coherently on font replacement.

## Alternatives Rejected

- Stretching font bitmap quads (distorts stroke thickness and double lines) or UI-style smoothing (violates sharpness/contrast requirements).

## Consequences

- Box-drawing joins remain seamless across fonts and DPI scales without cross-cell shaping or neighbor-driven damage expansion.
