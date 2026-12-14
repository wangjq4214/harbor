#!/usr/bin/env python3
"""Production-backed Kitty keyboard protocol runtime trace (Issue #161 / N10).

Requires an interactive POSIX tty (e.g. direct WSL Ubuntu) and Harbor's
`kitty_keyboard_trace` example host. Verifies negotiation, Flags 1|2|4|8|16
key encoding, alternate-screen stack isolation, and legacy restoration.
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


def complete_csi(data: bytes) -> bool:
    return data.startswith(ESC + b"[") and any(0x40 <= b <= 0x7E for b in data[2:])


def read_csi_or_single(fd: int, timeout: float, single_byte: bool = False) -> bytes:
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
        raw = bytes(data)
        if single_byte and raw == b"\x01":
            break
        if complete_csi(raw) or len(data) >= 4096:
            break
    return bytes(data)


def drain(fd: int) -> None:
    while select.select([fd], [], [], 0.02)[0]:
        if not os.read(fd, 4096):
            break


def command_version(*args: str) -> str:
    try:
        res = subprocess.run(args, capture_output=True, text=True, timeout=3, check=False)
        return res.stdout.splitlines()[0] if res.stdout else "unavailable"
    except (OSError, subprocess.SubprocessError):
        return "unavailable"


def run(args: argparse.Namespace) -> dict:
    import termios
    import tty

    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise RuntimeError("requires an interactive POSIX tty (WSL), not a pipe")
    fd = sys.stdin.fileno()
    cases: list[dict] = []
    report = {
        "trace": "verify_kitty_keyboard",
        "path": args.path,
        "platform": platform.platform(),
        "python_version": platform.python_version(),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "source": command_version(
            "git", "-C", str(Path(__file__).resolve().parents[2]), "describe", "--always", "--dirty"
        ),
        "environment": {k: os.environ.get(k) for k in ("TERM", "LANG", "LC_ALL", "LC_CTYPE")},
        "overall": "PASS",
        "cases": cases,
    }

    def write(data: bytes) -> None:
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()

    def record(name: str, request: bytes, expected: bytes, observed: bytes) -> None:
        status = "PASS" if observed == expected else "FAIL"
        if status != "PASS":
            report["overall"] = "FAIL"
        cases.append(
            {
                "name": name,
                "status": status,
                "request_hex": request.hex(),
                "expected_hex": expected.hex(),
                "observed_hex": observed.hex(),
                "observed_utf8_lossy": observed.decode("utf-8", errors="replace"),
            }
        )

    old = termios.tcgetattr(fd)
    try:
        tty.setraw(fd)
        drain(fd)

        # Phase 1: Initial query -> CSI ? 0 u
        req = ESC + b"[?u"
        write(req)
        record("query_initial", req, ESC + b"[?0u", read_csi_or_single(fd, args.timeout))

        # Phase 2: Push flags 31 and query -> CSI ? 31 u
        drain(fd)
        req = ESC + b"[>31u" + ESC + b"[?u"
        write(req)
        record("push_31_and_query", req, ESC + b"[?31u", read_csi_or_single(fd, args.timeout))

        # Phase 3: Full 5-flag key encoding checks
        key_steps = [
            ("key_ctrl_a", b"HARBOR_KITTY_KEY:ctrl_a\r\n", b"\x1b[97;5u"),
            ("key_shift_enter", b"HARBOR_KITTY_KEY:shift_enter\r\n", b"\x1b[13;2u"),
            ("key_a_repeat", b"HARBOR_KITTY_KEY:a_repeat\r\n", b"\x1b[97;1:2;97u"),
            ("key_a_release", b"HARBOR_KITTY_KEY:a_release\r\n", b"\x1b[97;1:3u"),
            ("key_shift_1", b"HARBOR_KITTY_KEY:shift_1\r\n", b"\x1b[49:33;2;33u"),
            ("key_non_us_ctrl_c", b"HARBOR_KITTY_KEY:non_us_ctrl_c\r\n", b"\x1b[1089::99;5u"),
            ("key_shift_left", b"HARBOR_KITTY_KEY:shift_left\r\n", b"\x1b[57441u"),
            ("key_plain_x", b"HARBOR_KITTY_KEY:plain_x\r\n", b"\x1b[120;1;120u"),
        ]
        for name, marker, expected in key_steps:
            drain(fd)
            write(marker)
            record(name, marker, expected, read_csi_or_single(fd, args.timeout))

        # Phase 4: Alternate screen stack isolation
        drain(fd)
        req = ESC + b"[?1049h" + ESC + b"[?u"
        write(req)
        record("alt_screen_isolation", req, ESC + b"[?0u", read_csi_or_single(fd, args.timeout))

        drain(fd)
        req = ESC + b"[>1u" + ESC + b"[?u"
        write(req)
        record("alt_screen_push_1", req, ESC + b"[?1u", read_csi_or_single(fd, args.timeout))

        drain(fd)
        req = ESC + b"[?1049l" + ESC + b"[?u"
        write(req)
        record(
            "alt_screen_exit_restores_primary_31",
            req,
            ESC + b"[?31u",
            read_csi_or_single(fd, args.timeout),
        )

        # Phase 5: Pop primary stack and verify legacy Ctrl+a (\x01)
        drain(fd)
        req = ESC + b"[<u" + ESC + b"[?u"
        write(req)
        record("pop_to_legacy", req, ESC + b"[?0u", read_csi_or_single(fd, args.timeout))

        drain(fd)
        marker = b"HARBOR_KITTY_KEY:legacy_ctrl_a\r\n"
        write(marker)
        record(
            "key_legacy_ctrl_a",
            marker,
            b"\x01",
            read_csi_or_single(fd, args.timeout, single_byte=True),
        )
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)

    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    sys.stdout.buffer.write(f"HARBOR_KITTY_TRACE_DONE:{report['overall']}\r\n".encode("ascii"))
    sys.stdout.buffer.flush()
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify production Kitty keyboard trace on POSIX tty.")
    parser.add_argument("--path", default="Windows-ConPTY-WSL-Ubuntu", help="Transport path label")
    parser.add_argument("--timeout", type=float, default=2.0, help="Per-step read timeout seconds")
    parser.add_argument("--output", required=True, help="JSON output report path")
    args = parser.parse_args()
    report = run(args)
    return 0 if report["overall"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
