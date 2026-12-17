# Roadmap

[Developer guide](README.md) · [Current progress](progress.md)

Harbor remains Windows-first: stabilize content, input and session lifecycle, then expand the workspace. The order below retains the previous roadmap's direction; it does not reopen completed implementations or approve additional scope. Detailed contracts remain in the [Grimoire specifications](../../.grimoire/spec/).

## Delivery order

| Stage | Goal | Current position |
| --- | --- | --- |
| M0 — Establish compatibility | Reproducible Windows application, code-page and extension-transport investigation | Still needed alongside correctness work; a probe or configured workflow is not broad compatibility. |
| M1 — Preserve content | Coherent Unicode, anchors and resize/reflow | Implementation is present, including the scoped no-wrap sequence-promotion repair. Integrated native/performance coverage remains. |
| M2 — Configure and discover | Reload, command palette and profiles | Reload, launch settings, palette and named-profile/quick-save flows are integrated with scoped acceptance; native acceptance remains incomplete. |
| M3 — Work in panes | Independent panes, search and shell workflows | Pane commands, per-session allocation/input/lifecycle, opt-in inherited split/fallback, split-only validated OSC 7 inheritance, and OSC 133 command workflows (`#160`) are integrated. Manual GUI/remote/resource acceptance remains pending; current-session search is implemented. |
| M4 — Extend compatibility | Selected VT gaps, Kitty keyboard and bounded graphics | Modern SGR, palette, mouse slices, transport-gated Kitty keyboard (`#161`), and transport-gated static Kitty graphics (`#163`) are delivered. |
| M5 — Polish | Unified product themes/glass and release hardening | Acrylic and search-panel blur/gradient/refraction primitives exist. Whole-product composition and measured acceptance remain. |
| M6 — Expand workspace/platform | Cross-window movement, restoration/persistence and native Unix | Deferred behind relevant Windows stability, lifecycle and resource-ownership work. |

Performance, diagnostics, parser safety and representative Windows checks apply throughout, not only at the end.

## Retained work-package map

These identifiers preserve references used by existing issues/specifications without restoring the old lengthy product-plan document.

| ID | Work package | Current state / next boundary |
| --- | --- | --- |
| N01 | Resize reflow | Implemented; integrated Windows and large-history cost closure remain. |
| N02 | Unicode text correctness | Combining/VS/ZWJ and the no-wrap two-cell promotion repair are implemented; integrated native coverage remains. |
| N03 | `chcp` / legacy Windows compatibility | [#154](https://github.com/wangjq4214/harbor/issues/154) is closed and [#171](https://github.com/wangjq4214/harbor/issues/171) completed the 27-cell `cmd`/`pwsh`/`powershell` (`936`/`65001`/`437`) code-page matrix (`docs/verification/0171-conpty-codepage-extension-probes.md`). **Decision: GO (keep UTF-8 ConPTY architecture; 0 Harbor defects found).** Do not add a GBK parser mode. |
| N04 | Configuration reload | Manual/watched reload and launch settings implemented; remaining integrated human/runtime acceptance. |
| N05 | Command palette | Current catalog includes pane and named-profile flows; [historical native acceptance/readability work](../../.grimoire/spec/0030-command-palette.md#delivery-and-outstanding-acceptance) remains scoped. Appearance switching is deferred. |
| N06 | Named session profiles | Implemented with scoped native verification; retain new-session-only launch policy and fail-visible named launches. |
| N07 | Pane workspace | Implemented in PR #227; [Spec 0056 acceptance summary](../../.grimoire/spec/0056-pane-workspace.md#delivery-and-outstanding-acceptance) distinguishes local automated observations from pending native/remote acceptance. |
| N08 | Scrollback search | Bounded current-session literal search delivered; retained acceptance/cost work and broader search scope remain separate. |
| N09 | Shell-integration workflows | Delivered under `#160` ([ADR 0119](../../.grimoire/adr/0119-shell-integration-command-anchors-and-workflows.md)) alongside opt-in context (`scripts/shell/`): bounded `256`-command primary-buffer OSC 133 `ContentAnchor` tracker (`PreviousPrompt`, `NextPrompt`, `CopyCommandOutput`), split-only validated local OSC 7 CWD inheritance (`[shell].directory` > validated local OSC 7 > default fallback; `NewTab` excluded), IPC v4 status sync across detach/reattach, and `view!`-composed tab-rail exit-status badge (`docs/verification/0160-shell-integration-workflows.md`). Zero-configuration script injection and remote OSC 7 inheritance remain excluded; interactive GUI window smoke remains `NOT RUN`. |
| N10 | Kitty keyboard | Implemented (transport-gated) under `#161` ([ADR 0117](../../.grimoire/adr/0117-transport-gated-kitty-keyboard-protocol.md)): full 5-flag protocol (`1 \| 2 \| 4 \| 8 \| 16`), buffer-local stacks (capacity 64), Win32 lock states/AltGr/IME hardening, and production-backed ConPTY runtime traces (`docs/verification/0161-kitty-keyboard-protocol.md`) passing on Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL (`Ubuntu`). Classic Console Input (`!ENABLE_VIRTUAL_TERMINAL_INPUT`) and clean `tmux 3.2a` remain unsupported; SSH / SSH+`tmux` remain `NOT RUN`. |
| N11 | Compatibility-driven extensions | Modern SGR, OSC palette, multi-encoding mouse and procedural boxes delivered as bounded slices, not full VT coverage. |
| N12 | Kitty graphics | Implemented (transport-gated static subset) under `#163` / `#177` ([ADR 0118](../../.grimoire/adr/0118-transport-gated-static-kitty-graphics.md)): streaming `ESC _ G ... ST` APC framing in `harbor-parser` (preserving `MAX_STRING_BYTES = 4096` for other string families), direct transfer (`t=d`, `m=0/1`, `f=24/32/100`, `o=z`, `a=q/t/T/p/d`, `q=0/1/2`), `16 MiB` / `4096x4096` per-image and `64 MiB` / `128` images / `256` placements session LRU budgets, primary `ContentAnchor` vs. alt-screen isolation, IPC v3 incremental blob sync (`PROTOCOL_VERSION` 3), two-band (`z < 0`, `z >= 0`) `wgpu` `ImageLayer` (`128 MiB` VRAM LRU), and production-backed multi-chunk ConPTY traces (`docs/verification/0163-static-kitty-graphics.md`) passing on Native Windows VT Input (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and direct WSL (`Ubuntu`). Classic Console Input, clean `tmux 3.2a`, SSH (`NOT RUN`), `t=f/t/s`, animation, and Unicode placeholders remain excluded. |
| N13 | Theme and glass-style UI | Local primitives/search composition exist; unified product themes and chrome remain. |
| N14 | Liquid-glass refraction prototype | Bounded local edge-refraction primitive exists; measured product-level go/no-go and broader visual work remain. |
| N15 | History/performance budgets | Configurable dual history caps and 1024-byte text-unit protection implemented; closed by owner-approved waiver of remaining measurement/acceptance. [ADR 0075](../../.grimoire/adr/0075-calibrated-history-and-text-unit-limits.md) and [history calibration](history-calibration.md) retain limits/procedures; panes remain separate under #158. |
| N16 | Diagnostics, acceptance and packaging | Logs/notices, MSI/ZIP and release workflows exist; integrated runtime, installer and published/downloaded-release closure remain. |
| N17 | Later workspace/platform work | Cross-window movement, restoration, persistent sessions and native Unix remain deferred. |

## Probe tracking boundary

Issue #154 closed without a linked code-page matrix; #171 now supplies reproducible probe fixtures and local verification evidence (`docs/verification/0171-conpty-codepage-extension-probes.md`) for N03 (`cmd`/`pwsh`/`powershell` across `936`/`65001`/`437`) and separate N10/N12 transport feasibility (Native Classic vs. Native VT, direct WSL Ubuntu, and clean `tmux 3.2a`; SSH and SSH+tmux remain `NOT RUN`).

Code-page passes do not authorize Kitty keyboard or graphics delivery, and probe-only diagnostic responders do not constitute product support. Keep separate go/no-go/limited-support gates for N03, N10, and N12.

## Next work

1. Complete remaining integrated Windows correctness/lifecycle cases, including native acceptance of the sequence-promotion repair; do not reimplement delivered reflow, reload or search.
2. Complete comparable current-tree performance and targeted code-page/extension transport investigations. Record unavailable scenarios honestly; preserve payload confidentiality.
3. Complete native pane and controlled WSL/direct-SSH acceptance before claiming full workspace completion; retain palette/profile verification gaps and keep richer shell workflows separate. Independent bounded compatibility or appearance fixes need not wait for every pane acceptance case.

Keep one major implementation stream plus a short investigation/polish stream, rather than marking all future packages in progress. Advance release/platform claims only for the actual accepted scope. Test reports and run artifacts do not belong in this roadmap.
