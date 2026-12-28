# Color Emoji Offscreen Presentation

**Status:** Active
**Date:** 2026-10-10
**Applies to:** `crates/harbor-text/src/backend/dwrite/sequence.rs`, `crates/harbor-terminal/src/render/color_atlas.rs`, `crates/harbor-terminal/src/render/sequence.rs`
**Enforced by:** `crates/harbor-text/tests/sequence_presentation.rs`, `crates/harbor-terminal/src/render/sequence/tests.rs`
**Revisit when:** Color emoji rendering moves off Direct2D offscreen tiles or alters logical cell width.

## Context

The ordinary monospace text path resolves individual scalars into a foreground-tinted R8 coverage atlas, which cannot shape multi-scalar emoji sequences or composite layered color glyphs.

## Decision

- Keep retained `Cell` source text and assigned grid width from [ADR 0044](./0044-unicode-text-unit-and-presentation-width-policy.md) authoritative; shape complete emoji sequences with DirectWrite and sequence-aware fallback without introducing a separate width engine.
- Rasterize shaped emoji presentations into offscreen Direct2D color tiles and upload pixel data to a separate, bounded, lazily allocated wgpu color atlas, preserving the R8 fast path for ordinary text.
- Fit oversized emoji artwork by uniform downscaling and clipping inside the assigned cell rectangle without enlarging cell allocation or advancing neighboring text.
- Keep font/shaping/raster state in presentation and atlas UVs/GPU textures in the renderer, preserving [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md)'s GPU-independent core.
- Distinguish complete color presentation, complete monochrome presentation, and bounded unsupported-sequence fallback without rewriting source text.

## Alternatives Rejected

- Manual COLR v1 paint-operation compositing in the renderer or Direct2D/wgpu shared-texture interoperation.

## Consequences

- Cold-cache offscreen rasterization and color atlas management stay isolated from the ordinary R8 text path.
