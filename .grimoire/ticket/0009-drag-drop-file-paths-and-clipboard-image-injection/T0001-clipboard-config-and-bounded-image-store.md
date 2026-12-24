# Clipboard Config Toggle and Bounded Image Store

**Ticket ID:** T0001
**Source:** [Spec 0080](../../spec/0080-drag-drop-file-paths-and-clipboard-image-injection.md), [ADR 0137](../../adr/0137-drag-drop-file-paths-and-clipboard-image-injection.md), GitHub Issue [#265](https://github.com/wangjq4214/harbor/issues/265)
**Status:** Done

## Goal

Expose `[clipboard].paste_image_path` (boolean, default `true`) in `harbor-config` with strict reload validation, add the installed/portable/instance-isolated clipboard-images directory helper, and implement the bounded current-user-DACL PNG image store with FIFO eviction and `24h` TTL cleanup.

## Affected Surfaces

- `crates/harbor-config/src/lib.rs` — add `paste_image_path: bool` (default `true`) to `ClipboardSettings`.
- `crates/harbor-config/src/parse.rs` — accept `paste_image_path` in `parse_clipboard` (update `warn_unknown`, validate boolean strictly for hot reload, recover to `true` on startup).
- `crates/harbor-config/src/paths.rs` — add clipboard-images temp directory resolver (`%TEMP%\harbor\clipboard-images` installed, `<portable_dir>\tmp\clipboard-images` portable, `instances/<instance_key>/clipboard-images` for dev/named instances).
- `crates/harbor-config/src/tests.rs` — unit tests for config parsing, reload rejection, and path isolation.
- New client-side image store module (e.g., `src/clipboard_image.rs`) — PNG encoding, size/quota/TTL enforcement, current-user Windows DACL directory creation, and unit tests.

## Approach

- Implement `ClipboardSettings::default()` returning `paste_image_path: true` (do not derive `Default` for `bool` as `false`).
- Keep quota, TTL, and directory location as fixed internal constants — do **not** add TOML knobs for them:
  - Raw RGBA decode sanity cap: `128 MiB`.
  - Encoded PNG per-image cap: `32 MiB`.
  - Directory quota: max `50` files and max `128 MiB` total size (oldest-first FIFO eviction before writing).
  - TTL auto-cleanup: delete files older than `24 hours` on startup and before each write; do **not** wipe on clean server shutdown.
- Reuse workspace `image 0.25` (already compiled with `png` feature) for lossless PNG encoding.
- Name files `harbor-clip-<ts>-<rand>.png` and avoid logging clipboard image bytes or user paths in errors/diagnostics.
- Protect created temp directory with a current-user Windows DACL (mirroring existing secure state-file DACL patterns in the repo).

## Dependencies and Coordination

- **Blocked by:** None.
- **Blocks:** `T0002` (`ConfigUpdateDto.paste_image_path` wires `ClipboardSettings.paste_image_path`) and `T0004` (consumes the bounded image store).
- **Coordination risks:** None with `T0003`.

## Acceptance

- [x] `[clipboard].paste_image_path` defaults to `true`, accepts `true`/`false`, rejects non-boolean values without echoing them, and validates strictly on reload candidates.
- [x] Temp directory helper resolves `%TEMP%\harbor\clipboard-images` (installed), `<portable_dir>\tmp\clipboard-images` (portable), and isolated `instances/<instance_key>/clipboard-images` paths for dev/named instances.
- [x] Image store creates the directory with a current-user Windows DACL, encodes RGBA buffers to lossless PNG with unique `harbor-clip-<ts>-<rand>.png` names, and never logs image bytes or file paths.
- [x] Unit tests verify `128 MiB` raw RGBA cap, `32 MiB` encoded PNG cap, `50`-file and `128 MiB` FIFO eviction, `24h` TTL cleanup, and preservation of recent files.
- [x] `cargo test -p harbor-config` and image store unit tests pass.

## Out of Scope

- Exposing temp directory path, file/byte quotas, or TTL overrides in `config.toml`.
- Non-PNG encoding formats or `CF_HDROP` clipboard file paste.
- IPC protocol changes (`T0002`) or `app.paste` integration (`T0004`).
