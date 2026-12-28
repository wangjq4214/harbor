# Developer Guide

Internal development notes for contributors to Harbor. For using Harbor or embedding its libraries, start with the [public documentation](../README.md).

## Understand the implementation

- [System architecture](architecture.md): modules, ownership and end-to-end flows.
- [Widget runtime](widget-runtime.md): retained identity, state, layout, input and frame encoding.
- [Terminal sessions](terminal-session.md): engine/session/renderer ownership, resize and shutdown.
- [Application design system (draft)](design-system.md): visual foundations and Quick Save design rules; not a claim of implemented behavior.
- [Performance profiling](profiling.md): repeatable measurement methods, not historical results.

## Local Windows development workflows

- **Shared Cargo cache (`huacnlee/cargo`):** Use PowerShell 7 with `./scripts/dev/run_harbor.ps1` (or `-BuildOnly` / `-Release`) to resolve the Cargo artifact path and stage the pinned ConPTY runtime beside the binary after every build, including cache hits. Plain `cargo run` or `cargo test` with the shared-cache fork does not perform this staging step; CI uses upstream Cargo directly.
- **WASDK binding regeneration:** Normal builds use the checked-in bindings. To regenerate Windows App SDK bindings, first restore the pinned build-time [WASDK metadata](../../third_party/wasdk/README.md) with `./scripts/setup/fetch_wasdk.ps1`.
- **Visual asset manifest:** External product screenshots belong under `docs/assets/` (`harbor-hero-panes.png`, `harbor-command-palette.png`, `harbor-search-shell.png`).

## Verify changes

- [Testing](testing.md): test ownership, resource categories, commands and CI boundaries.

## Track the work

- [Progress](progress.md): implemented scope, known gaps and outstanding validation.
- [Roadmap](roadmap.md): delivery order and the retained N01–N17 work-package identifiers.
- [Grimoire context](../../.grimoire/CONTEXT.md): domain terminology and constraints (see also `.grimoire/adr/` for architectural decisions and `.grimoire/spec/` for living specifications).

Keep these pages concise and current. Do not store test reports, screenshots, run logs or copied acceptance tables here. Run `python scripts/docs/check_docs.py` for documentation checks; the separate Rust example compiler also remains available. The checklist-statistics script has been removed.
