#!/usr/bin/env python3
"""Production-backed POSIX Kitty graphics trace for direct WSL (Issue #163 / N12).

Exercises multi-chunk (> 4096 B) f=100 PNG and f=24+o=z zlib transfers, scrolling/clipping,
alternate-screen isolation, t=f rejection, and a=d / RIS cleanup over a real interactive tty.
"""
from __future__ import annotations

import argparse
import base64
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import select
import struct
import sys
import time
import zlib

ESC = b"\x1b"
ST = ESC + b"\\"


def make_png_rgba(width: int, height: int) -> bytes:
    """Builds a valid non-repetitive RGBA8 PNG whose base64 encoding exceeds 4096 bytes."""
    state = 0x1234_5678
    rows = bytearray()
    for _y in range(height):
        rows.append(0)  # Filter type 0 (None)
        for _x in range(width):
            state ^= (state << 13) & 0xFFFF_FFFF
            state ^= state >> 17
            state ^= (state << 5) & 0xFFFF_FFFF
            rows.extend((state & 0xFF, (state >> 8) & 0xFF, (state >> 16) & 0xFF, 0xFF))

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFF_FFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(rows), level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def drain_input(fd: int) -> None:
    while select.select([fd], [], [], 0.0)[0]:
        if not os.read(fd, 4096):
            break


def read_apc_reply(fd: int, timeout: float = 2.0) -> bytes:
    deadline = time.monotonic() + timeout
    data = bytearray()
    while time.monotonic() < deadline:
        wait = max(0.0, deadline - time.monotonic())
        if not select.select([fd], [], [], wait)[0]:
            break
        chunk = os.read(fd, 4096)
        if not chunk:
            break
        data.extend(chunk)
        if data.startswith(b"\x1b_G") and data.endswith(ST):
            break
    return bytes(data)


def run(args: argparse.Namespace) -> dict:
    import termios
    import tty

    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise RuntimeError("requires an interactive POSIX tty (direct WSL), not a pipe")

    fd = sys.stdin.fileno()
    old_attr = termios.tcgetattr(fd)
    cases: list[dict] = []
    all_pass = True

    def write_out(data: bytes) -> None:
        view = memoryview(data)
        while view:
            written = os.write(sys.stdout.fileno(), view)
            view = view[written:]

    def record_exact(name: str, expected: bytes, observed: bytes) -> None:
        nonlocal all_pass
        ok = observed == expected
        if not ok:
            all_pass = False
        cases.append(
            {
                "name": name,
                "status": "PASS" if ok else "FAIL",
                "expected_hex": expected.hex(),
                "observed_hex": observed.hex(),
                "observed_utf8": observed.decode("utf-8", errors="replace"),
            }
        )

    try:
        tty.setraw(fd)
        drain_input(fd)

        # 1. Query capability
        write_out(b"\x1b_Ga=q,i=31;AAAA\x1b\\")
        obs = read_apc_reply(fd)
        record_exact("query_a_q", b"\x1b_Gi=31;OK\x1b\\", obs)

        # 2. Multi-chunk (> 4096 B) f=100 PNG transmit & display
        png_bytes = make_png_rgba(64, 64)
        png_b64 = base64.b64encode(png_bytes)
        assert len(png_b64) > 4096
        png_chunks = [png_b64[i : i + 1024] for i in range(0, len(png_b64), 1024)]
        drain_input(fd)
        for idx, chunk in enumerate(png_chunks):
            more = 1 if idx + 1 < len(png_chunks) else 0
            if idx == 0:
                frame = (
                    f"\x1b_Ga=T,i=101,f=100,c=20,r=10,C=1,m={more};".encode()
                    + chunk
                    + ST
                )
            else:
                frame = f"\x1b_Gm={more};".encode() + chunk + ST
            write_out(frame)
        obs = read_apc_reply(fd)
        record_exact("multichunk_png_f100", b"\x1b_Gi=101;OK\x1b\\", obs)

        # 3. Multi-chunk (> 4096 B) f=24 + o=z zlib below-text placement
        rgb_raw = bytearray()
        state = 0xCAFE_BABE
        for _ in range(64 * 64 * 3):
            state ^= (state << 13) & 0xFFFF_FFFF
            state ^= state >> 17
            state ^= (state << 5) & 0xFFFF_FFFF
            rgb_raw.append(state & 0xFF)
        rgb_zlib = zlib.compress(bytes(rgb_raw), level=6)
        rgb_b64 = base64.b64encode(rgb_zlib)
        assert len(rgb_b64) > 4096
        rgb_chunks = [rgb_b64[i : i + 1536] for i in range(0, len(rgb_b64), 1536)]
        drain_input(fd)
        for idx, chunk in enumerate(rgb_chunks):
            more = 1 if idx + 1 < len(rgb_chunks) else 0
            if idx == 0:
                frame = (
                    f"\x1b_Ga=T,i=102,f=24,o=z,s=64,v=64,c=16,r=8,z=-2,C=1,m={more};".encode()
                    + chunk
                    + ST
                )
            else:
                frame = f"\x1b_Gm={more};".encode() + chunk + ST
            write_out(frame)
        obs = read_apc_reply(fd)
        record_exact("multichunk_rgb_zlib_below_text", b"\x1b_Gi=102;OK\x1b\\", obs)

        # 4. Edge placement + scroll
        drain_input(fd)
        write_out(b"\x1b[38;150H\x1b_Ga=p,i=101,p=3,c=20,r=10,C=1\x1b\\\r\n\r\n")
        obs = read_apc_reply(fd)
        record_exact("scroll_and_clip_edge", b"\x1b_Gi=101,p=3;OK\x1b\\", obs)

        # 5. Alternate screen preview enter -> place -> exit
        drain_input(fd)
        write_out(b"\x1b[?1049h\x1b_Ga=p,i=101,p=4,c=20,r=10,C=1\x1b\\")
        obs = read_apc_reply(fd)
        record_exact("alt_screen_preview_place", b"\x1b_Gi=101,p=4;OK\x1b\\", obs)
        write_out(b"\x1b[?1049l")

        # 6. Host file transfer rejection (t=f)
        drain_input(fd)
        write_out(b"\x1b_Ga=t,i=103,t=f;L2V0Yy9wYXNzd2Q=\x1b\\")
        obs = read_apc_reply(fd)
        enotsup_ok = obs.startswith(b"\x1b_Gi=103;ENOTSUP:") and obs.endswith(ST)
        if not enotsup_ok:
            all_pass = False
        cases.append(
            {
                "name": "reject_file_transfer_tf",
                "status": "PASS" if enotsup_ok else "FAIL",
                "expected_hex": "prefix:1b5f47693d3130333b454e4f545355503a",
                "observed_hex": obs.hex(),
                "observed_utf8": obs.decode("utf-8", errors="replace"),
            }
        )

        # 7. Delete all & RIS cleanup
        write_out(b"\x1b_Ga=d,d=A\x1b\\\x1bc")
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old_attr)

    report = {
        "trace": "kitty-graphics-wsl",
        "path": args.path,
        "platform": platform.platform(),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "png_b64_bytes": len(png_b64),
        "png_chunk_count": len(png_chunks),
        "rgb_zlib_b64_bytes": len(rgb_b64),
        "rgb_zlib_chunk_count": len(rgb_chunks),
        "overall": "PASS" if all_pass else "FAIL",
        "cases": cases,
    }
    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    marker = b"HARBOR_KITTY_GFX_DONE:PASS\r\n" if all_pass else b"HARBOR_KITTY_GFX_DONE:FAIL\r\n"
    write_out(marker)
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--path", default="Windows-ConPTY-WSL-Ubuntu")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    run(args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
