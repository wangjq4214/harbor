# Bounded Session-Owned OSC Palette Policy

**Status:** Active
**Date:** 2026-10-10
**Applies to:** `crates/harbor-terminal/src/parser/osc_color.rs`, `crates/harbor-terminal/src/screen/default_colors.rs`
**Enforced by:** `crates/harbor-terminal/src/screen/palette_tests.rs`
**Revisit when:** Indexed palette capacity changes from 256 session-shared entries or malformed requests partially mutate.
**Superseded in part by:** [ADR 0059](./0059-atomic-manual-reload-and-terminal-only-fonts.md) (advances the reset baseline after successful configuration reload while preserving explicit OSC RGB overrides).

## Context

OSC 4/104 require all 256 indexed palette entries to be reprogrammable, queryable, and resettable consistently with rendered colors, without leaking into OSC 10/11/12 default-color semantics or allowing unbounded palette allocation.

## Decision

- Each terminal session owns one authoritative 256-entry (0–255) active indexed palette and its reset baseline; reject invalid indexes rather than clamping, growing storage, or aliasing special slots.
- ANSI named/bright colors and matching indexed slots resolve consistently; existing cells store semantic color indices so palette changes recolor already-written indexed content.
- OSC 4 accepts `#RRGGBB` and `rgb:R/G/B` (1–4 hex digits) and `?` queries, preserving active entry alpha on set (unsupported forms such as color names, `rgbi:`, and alpha-bearing forms are rejected). Validate the complete request before any mutation or reply; execute valid set/query pairs in order.
- OSC 104 restores the complete reset-baseline RGBA of selected valid entries (or all entries on empty payload) without resetting default foreground/background, cursor, or selection colors.
- Share palette state across primary and alternate screens (isolated across sessions) and preserve it across alternate-screen switches, `RIS`, `DECSTR`, and SGR reset.
- Format queries as lowercase `rgb:rrrr/gggg/bbbb` mirroring BEL/ST via `Screen`'s bounded 1024-byte reply sink.

## Consequences

- Whole-request validation prevents partial mutation from malformed requests, and renderer snapshot consumption keeps GPU colors coherent with [ADR 0045](./0045-gpu-independent-terminal-core-boundary.md).
