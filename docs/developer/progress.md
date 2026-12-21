# Development Progress

[Developer guide](README.md) · [Roadmap](roadmap.md)

The general inventory retains the `e6d140c` documentation baseline. Pane entries now describe the PR #227 integration (`504644b`) and [Spec 0056's bounded acceptance summary](../../.grimoire/spec/0056-pane-workspace.md#delivery-and-outstanding-acceptance); they do not revalidate unrelated historical runtime, performance or release claims.

## Implemented scope

| Area | Delivered | Current boundary / entry point |
| --- | --- | --- |
| Terminal content | Incremental VT parsing, scrollback, primary/alternate buffers, content anchors, transactional resize/reflow | [Engine](../../crates/harbor-terminal/src/lib.rs); styled ConPTY live-tail clipping is intentional, not lossless archival. |
| Text and rendering | Combining/VS/ZWJ source retention, DirectWrite fallback, bounded color-emoji presentation, procedural box drawing and modern decorations | [Text backend](../../crates/harbor-text/src/backend/dwrite.rs), [renderer](../../crates/harbor-terminal/src/render/); complex-script shaping and ligatures are not delivered. |
| Terminal extensions | Modern underline/color, conceal/overline, OSC 4/104 palette, multiple mouse encodings, focus and synchronized output, title/CWD/link/shell-marker metadata, bounded primary-buffer OSC 133 prompt navigation and command-output copy (`#160`), split-only validated local OSC 7 CWD inheritance, and host-authorized OSC 52 writes | [VT reference](../terminal/vt.md); OSC 52 reads, zero-config shell script injection, `NewTab` OSC 7 inheritance, and remote OSC 7 URIs remain excluded. |
| Windows pane workspaces | Bundled ConPTY, explicit workspace/pane/session identity, mixed splits, focus/input, maximize/restore, pane/tab close and shell-exit cleanup | [Pane guide](../app/panes.md); model/mounted/WARP/ConPTY and bounded native-window observations exist. Manual native interaction, controlled WSL/SSH and integrated resource acceptance remain pending; native Unix is not delivered. |
| Configuration | Startup recovery, manual and default-on watched reload, live colors/bindings/terminal fonts, new-session shell/environment/directory settings | [Configuration guide](../app/configuration.md), [watcher](../../crates/harbor-server/src/config_watch.rs); reload is distinct from debug widget-library HMR. |
| Search | Bounded read model and literal matcher, current-session highlights/navigation, query/session cancellation and stale-target gates | [Read model](../../crates/harbor-terminal/src/read_model.rs), [matcher](../../crates/harbor-terminal/src/literal_search.rs), [server search](../../crates/harbor-server/src/workspace/search.rs), [search bar UI](../../crates/harbor-app/src/workspace/search_bar.rs). Literal, case-sensitive, at most 128 UTF-8 query bytes and 1024 matches; no regex or cross-session search. |
| Command palette | Tab/pane/reload/copy/paste/scroll/search/shell-workflow commands, named-profile chooser and quick-save flows through the shared registry/Host | [User guide](../app/commands.md#command-palette); includes `shell.previous-prompt`, `shell.next-prompt`, `shell.copy-command-output` (`#160`), and tab-rail exit-status badges. Historical native palette acceptance remains scoped, and manual interactive GUI smoke for `#160` remains `NOT RUN`. |
| Widget toolkit | Declarative runtime, flex layout, focus/actions, scrolling, view macro, Portal/notifications and reusable single-line editing | [Widget guide](../widget/README.md); this is not a complete accessible desktop toolkit or rich-text framework. |
| Appearance | Acrylic/fallback, rounded decoration, gradients, local backdrop blur and edge refraction used in the search panel | [Workspace](../../crates/harbor-app/src/workspace.rs), [backdrop filter](../../crates/harbor-widget/src/widgets/backdrop_filter.rs); full-product themes/glass and measured visual/performance acceptance remain separate. |
| Windows distribution | MSI and portable ZIP, executable-adjacent portable settings, shared package/quality workflows and separate release publication | [Release guide](../app/releases.md), [packaging](../../scripts/packaging/), [workflow](../../.github/workflows/windows-quality-gates.yml); configured automation is not proof of a successful published/downloaded release. Packages are unsigned. |
| Documentation | Public application/widget/terminal guides, with explanatory architecture, progress and roadmap separated into `docs/developer/` | Historical reports/screenshots remain deleted. Markdown checking and Rust example compilation are retained; only checklist-summary automation is removed. |

## What advanced since the older plan

- Configuration reload is no longer a future implementation: manual reload, file watching, launch settings and integrated configuration seams exist. Remaining work is the outstanding integrated human/runtime coverage.
- Search is no longer just a proposed consumer: the bounded engine APIs, application commands, current-geometry highlights and editable search panel are integrated.
- Reusable text editing and local glass/gradient/refraction primitives exist. They do not imply complete desktop controls, whole-product appearance work or universal native acceptance.
- Packaging and release workflows exist. Ordinary-user installation, lifecycle and live download/publication checks must not be described as missing implementation or assumed complete.

## Outstanding correctness and validation

| Area | Remaining work | Contract |
| --- | --- | --- |
| Unicode/reflow | The final-column sequence-promotion repair has deterministic regression coverage; complete native acceptance and integrated resize, clipboard, alternate-buffer and large-history cost coverage. | [Terminal concepts](../terminal/concepts.md), [embedding](../terminal/embedding.md) |
| Native terminal/resource lifecycle | Finish applicable Windows input, mouse, emoji, decoration/font replacement, cross-monitor DPI and create/hide/close/failure scenarios. The intermittent font-replacement GPU comparison did not reproduce in 100 runs across WARP and RX 7900 XT (local record: `docs/verification/0249-performance-and-memory-baseline.md`), but remains an unfixed residual risk on untested drivers/states. | [Terminal embedding](../terminal/embedding.md), [terminal session](terminal-session.md) |
| Configuration and editor | Complete integrated IME, physical editing/held-key, selection/copy, font/DPI, terminal coexistence and supported HMR checks; earlier slice confirmations are not blanket package acceptance. | [Configuration](../app/configuration.md), [widget input](../widget/widget-input.md) |
| Search and appearance | Close the retained integrated output/resize/lifecycle matrix, and check local material appearance under live content, inactive windows and cross-monitor DPI changes. Whole-chrome `BackdropFilter` expansion is gated as No-Go ([ADR 0129](../../.grimoire/adr/0129-whole-chrome-liquid-glass-gate-and-degradation-policy.md); local record: `docs/verification/0248-whole-chrome-liquid-glass-gate.md`). | [Troubleshooting](../app/troubleshooting.md), [design system](design-system.md) |
| Distribution/release | Finish genuine ordinary-user/UAC install, applicable upgrade/uninstall/scope/portable scenarios and separately authorized live-tag/download smoke; retain parser-safety and representative Windows dogfood coverage. | [Release guide](../app/releases.md) |
| Performance/transport | Extend multi-hour soak/DHAT captures beyond the `#249` baseline (local record: `docs/verification/0249-performance-and-memory-baseline.md`); investigate code-page and Kitty transport behavior before making compatibility claims. | [Profiling](profiling.md), [roadmap](roadmap.md) |

## Not implemented or deferred

Zero-configuration shell-integration script injection, `NewTab` OSC 7 inheritance, remote/UNC OSC 7 inheritance, cross-session/regex search, cross-window movement and session persistence remain excluded or future work. Pane splits reuse opt-in context or validated local OSC 7 with narrow default-shell fallback; that is not arbitrary nested-environment discovery. Native Unix PTY spawning is a [stub](../../crates/harbor-pty/src/unix.rs), distinct from WSL/SSH inside Windows.

Update this page when delivered behavior or a known gap changes. Keep execution logs and test-result tables out of the progress summary; implementation and acceptance are separate states.
