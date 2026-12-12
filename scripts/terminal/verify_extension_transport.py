#!/usr/bin/env python3
"""Bounded POSIX-side Kitty keyboard and graphics APC transport probe (Issue #171).

Probe-only fixture, not product support. Requires an interactive POSIX tty (WSL or SSH);
never run through a pipe. Designed to pair with Harbor's conpty_transport_probe host
(--diagnostic-responder --inject-kitty-keys).
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import select
import subprocess
import sys
import time

ESC = b"\x1b"
ST = ESC + b"\\"
APC_START = ESC + b"_"
KITTY_KEYS_EXPECTED = b"\x1b[97;5u\x1b[13;2u"


def complete_csi(data: bytes) -> bool:
    if not data.startswith(ESC + b"["):
        return False
    return any(0x40 <= byte <= 0x7E for byte in data[2:])


def complete_apc(data: bytes) -> bool:
    return data.startswith(APC_START) and data.endswith(ST)


def read_frame(fd: int, timeout: float, predicate) -> bytes:
    deadline = time.monotonic() + timeout
    data = bytearray()
    while time.monotonic() < deadline:
        wait = max(0.0, deadline - time.monotonic())
        if not select.select([fd], [], [], wait)[0]:
            break
        chunk = os.read(fd, 4096 - len(data))
        if not chunk:
            break
        data.extend(chunk)
        if predicate(bytes(data)) or len(data) >= 4096:
            break
    return bytes(data)


def read_stream_until(fd: int, timeout: float, expected: bytes) -> bytes:
    deadline = time.monotonic() + timeout
    data = bytearray()
    while time.monotonic() < deadline:
        wait = max(0.0, deadline - time.monotonic())
        if not select.select([fd], [], [], wait)[0]:
            break
        chunk = os.read(fd, 4096 - len(data))
        if not chunk:
            break
        data.extend(chunk)
        if expected in data or len(data) >= 4096:
            break
    return bytes(data)


def command_version(*args: str) -> str:
    try:
        result = subprocess.run(args, capture_output=True, text=True, timeout=3, check=False)
        return result.stdout.splitlines()[0] if result.stdout else "unavailable"
    except (OSError, subprocess.SubprocessError):
        return "unavailable"


def tmux_context(layer: str) -> dict | None:
    if layer != "tmux":
        return None
    pane = os.environ.get("TMUX_PANE", "")
    if not os.environ.get("TMUX") or not pane:
        raise RuntimeError("--layer tmux requires an active tmux pane, not merely an installed tmux")

    def display(fmt: str) -> str:
        return command_version("tmux", "display-message", "-p", "-t", pane, fmt)

    if display("#{pane_id}") != pane:
        raise RuntimeError("cannot verify the active tmux pane")
    return {
        "pane": pane,
        "outer_term": display("#{client_termname}"),
        "client_features": display("#{client_termfeatures}"),
        "default_terminal": command_version("tmux", "show-options", "-gv", "default-terminal"),
    }


def run(args: argparse.Namespace) -> dict:
    import termios
    import tty

    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise RuntimeError("requires an interactive POSIX tty (WSL or SSH), not a pipe")
    fd = sys.stdin.fileno()
    report: dict = {
        "probe": "verify_extension_transport",
        "probe_disclaimer": "probe-only transport diagnostic, not product support",
        "layer": args.layer,
        "path": args.path,
        "platform": platform.platform(),
        "tmux": tmux_context(args.layer),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "source": command_version(
            "git", "-C", str(Path(__file__).resolve().parents[2]), "describe", "--always", "--dirty"
        ),
        "environment": {key: os.environ.get(key) for key in ("TERM", "LANG", "LC_ALL", "LC_CTYPE")},
        "tmux_version": command_version("tmux", "-V"),
        "cases": [],
    }
    cases: list[dict] = report["cases"]

    def write(data: bytes) -> None:
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()

    def record(name: str, expected: bytes | None, observed: bytes, request: bytes, note: str = "") -> None:
        if expected is None:
            status = "OBSERVED"
        elif observed == expected:
            status = "PASS"
        else:
            status = "FAIL"
        cases.append({
            "name": name,
            "status": status,
            "request_hex": request.hex(),
            "expected_hex": expected.hex() if expected is not None else None,
            "observed_hex": observed.hex(),
            "observed_utf8_lossy": observed.decode("utf-8", errors="replace"),
            "note": note,
        })

    old = termios.tcgetattr(fd)
    try:
        tty.setraw(fd)

        # Drain any pre-existing bytes briefly before probing.
        while select.select([fd], [], [], 0.05)[0]:
            if not os.read(fd, 4096):
                break

        # ── N10: Kitty keyboard transport ───────────────────────────────────
        kbd_query = ESC + b"[?u"
        write(kbd_query)
        observed_query = read_frame(fd, args.timeout, complete_csi)
        record(
            "kitty_kbd_query",
            ESC + b"[?1u",
            observed_query,
            kbd_query,
            "Diagnostic responder reply CSI ? 1 u through transport",
        )

        kbd_push = ESC + b"[>1u"
        write(kbd_push)
        write(b"HARBOR_KITTY_KEY_READY\r\n")
        observed_keys = read_stream_until(fd, args.timeout, KITTY_KEYS_EXPECTED)
        record(
            "kitty_kbd_encoded_keys",
            KITTY_KEYS_EXPECTED,
            observed_keys,
            kbd_push,
            "Encoded Ctrl+a (CSI 97;5u) and Shift+Enter (CSI 13;2u) injected by probe host",
        )
        write(ESC + b"[<u")

        # Drain any stray input before graphics cases.
        while select.select([fd], [], [], 0.05)[0]:
            if not os.read(fd, 4096):
                break

        # ── N12: Kitty graphics APC transport ───────────────────────────────
        gfx_query = APC_START + b"Gi=1,s=1,v=1,a=q,t=d,f=24;AAAA" + ST
        write(gfx_query)
        observed_gfx_q = read_frame(fd, args.timeout, complete_apc)
        record(
            "kitty_gfx_query_apc",
            APC_START + b"Gi=1;OK" + ST,
            observed_gfx_q,
            gfx_query,
            "Bounded 1x1 RGB query APC round-trip",
        )

        gfx_tx = APC_START + b"Gi=2,s=1,v=1,a=t,t=d,f=24;AAAA" + ST
        write(gfx_tx)
        observed_gfx_tx = read_frame(fd, args.timeout, complete_apc)
        record(
            "kitty_gfx_small_tx_apc",
            APC_START + b"Gi=2;OK" + ST,
            observed_gfx_tx,
            gfx_tx,
            "Bounded 1x1 RGB direct-transmit APC round-trip",
        )

        gfx_overflow = APC_START + b"Gi=3,s=1,v=1,a=t,t=d,f=24;" + (b"A" * 5000) + ST
        write(gfx_overflow)
        observed_gfx_ovf = read_frame(fd, min(args.timeout, 0.5), complete_apc)
        record(
            "kitty_gfx_overflow_5000b_apc",
            APC_START + b"Gi=3;EINVAL:parser_cap_4096" + ST,
            observed_gfx_ovf,
            gfx_overflow[:64],
            "5000B payload probes Harbor MAX_STRING_BYTES=4096 parser cap (request_hex truncated to 64B)",
        )
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)

    report["status"] = "PASS" if all(c["status"] == "PASS" for c in cases) else "PARTIAL_OR_FAIL"
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description="Harbor POSIX Kitty extension transport probe")
    parser.add_argument("--layer", choices=("harbor", "tmux"), default="harbor")
    parser.add_argument("--path", required=True, help="Named transport chain (e.g. Windows-ConPTY-WSL-Ubuntu)")
    parser.add_argument("--timeout", type=float, default=1.5, help="Per-probe reply timeout in seconds")
    parser.add_argument("--output", required=True, help="JSON report output path")
    args = parser.parse_args()

    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    try:
        report = run(args)
        output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"HARBOR_EXT_PROBE_DONE:{report['status']}")
        return 0
    except Exception as error:  # noqa: BLE001
        failure = {
            "probe": "verify_extension_transport",
            "layer": args.layer,
            "path": args.path,
            "status": "FAIL",
            "cases": [{"name": "probe_execution", "status": "FAIL", "error": str(error)}],
        }
        output.write_text(json.dumps(failure, indent=2) + "\n", encoding="utf-8")
        print("HARBOR_EXT_PROBE_DONE:FAIL")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
