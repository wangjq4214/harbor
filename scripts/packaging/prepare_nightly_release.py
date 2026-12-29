#!/usr/bin/env python3
"""Stage rolling nightly Windows pre-release assets, checksums, and manifest."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
from typing import Iterable

SCHEMA_VERSION = 1
NIGHTLY_MSI_NAME = "harbor-nightly-windows-x64.msi"
NIGHTLY_ZIP_NAME = "harbor-nightly-windows-x64-portable.zip"
MANIFEST_NAME = "manifest.json"
CHECKSUMS_NAME = "SHA256SUMS.txt"
CONTRACT_ASSETS = (
    NIGHTLY_MSI_NAME,
    NIGHTLY_ZIP_NAME,
    MANIFEST_NAME,
    CHECKSUMS_NAME,
)

_STABLE_VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
_MSI_ASSET_RE = re.compile(r"^harbor-(.+)-windows-x64\.msi$")
_ZIP_ASSET_RE = re.compile(r"^harbor-(.+)-windows-x64-portable\.zip$")
_REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
_COMMIT_RE = re.compile(r"^[0-9a-fA-F]{40}$")
_UTC_TIMESTAMP_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
_VERSION_BOUNDS = (255, 255, 65535)


def validate_stable_version(version: str) -> str:
    """Validate a Windows Installer-representable MAJOR.MINOR.PATCH version."""
    if not _STABLE_VERSION_RE.match(version):
        raise ValueError(f"Only stable MAJOR.MINOR.PATCH package versions are supported: {version}")
    parts = [int(part) for part in version.split(".")]
    for value, bound in zip(parts, _VERSION_BOUNDS):
        if value > bound:
            raise ValueError(
                f"Version {version} cannot be represented by Windows Installer (255.255.65535 maximum)."
            )
    return version


def discover_release_assets(
    input_dir: Path,
    expected_version: str | None = None,
) -> tuple[str, Path, Path]:
    """Locate exactly one matching MSI and Portable ZIP in input_dir."""
    if not input_dir.is_dir():
        raise ValueError(f"Input directory does not exist: {input_dir}")

    msi_matches: list[tuple[str, Path]] = []
    zip_matches: list[tuple[str, Path]] = []
    for entry in sorted(input_dir.iterdir(), key=lambda p: p.name):
        if not entry.is_file():
            continue
        msi_match = _MSI_ASSET_RE.match(entry.name)
        if msi_match:
            msi_matches.append((msi_match.group(1), entry))
            continue
        zip_match = _ZIP_ASSET_RE.match(entry.name)
        if zip_match:
            zip_matches.append((zip_match.group(1), entry))

    if len(msi_matches) != 1:
        raise ValueError(f"Expected exactly 1 MSI asset in {input_dir}, found {len(msi_matches)}.")
    if len(zip_matches) != 1:
        raise ValueError(
            f"Expected exactly 1 portable ZIP asset in {input_dir}, found {len(zip_matches)}."
        )

    msi_version, msi_path = msi_matches[0]
    zip_version, zip_path = zip_matches[0]
    validate_stable_version(msi_version)
    validate_stable_version(zip_version)
    if msi_version != zip_version:
        raise ValueError(
            f"MSI version '{msi_version}' does not match portable ZIP version '{zip_version}'."
        )
    if expected_version is not None:
        validate_stable_version(expected_version)
        if msi_version != expected_version:
            raise ValueError(
                f"Discovered package version '{msi_version}' does not match expected version '{expected_version}'."
            )
    return msi_version, msi_path, zip_path


def sha256_file(path: Path) -> tuple[str, int]:
    """Compute lowercase SHA-256 hex digest and byte size by streaming path."""
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            digest.update(chunk)
            size += len(chunk)
    return digest.hexdigest(), size


def find_stale_assets(existing_names: Iterable[str]) -> list[str]:
    """Return sorted non-empty asset names outside the nightly contract set."""
    contract = set(CONTRACT_ASSETS)
    return sorted({name.strip() for name in existing_names if name.strip() and name.strip() not in contract})


def _validate_https_url(url: str, label: str) -> str:
    if not url.startswith("https://") or any(ch.isspace() for ch in url) or len(url) <= len("https://"):
        raise ValueError(f"{label} must be a valid https:// URL without whitespace: {url}")
    return url


def _validate_published_at(published_at: str | None) -> str:
    if published_at is None:
        return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    if not _UTC_TIMESTAMP_RE.match(published_at):
        raise ValueError(f"published_at must be UTC RFC 3339 (YYYY-MM-DDTHH:MM:SSZ): {published_at}")
    # Confirm calendar validity (reject e.g. 2026-13-40T99:99:99Z).
    datetime.strptime(published_at, "%Y-%m-%dT%H:%M:%SZ")
    return published_at


def format_display_version(
    version: str,
    channel: str | None,
    commit: str | None,
    build_number: int | None = None,
) -> str:
    """Format a SemVer-compatible display version string matching `harbor --version`."""
    display = version
    if channel and channel != "stable":
        display += f"-{channel}"
        if build_number is not None:
            display += f".{build_number}"
    elif build_number is not None:
        display += f"-build.{build_number}"
    if commit:
        display += f"+{commit[:7]}"
    return display


def _build_release_notes(manifest: dict) -> str:
    short_sha = manifest["commit"][:7]
    msi = manifest["assets"]["msi"]
    zip_asset = manifest["assets"]["portable_zip"]
    build_line = (
        f"- **Build number:** `{manifest['build_number']}`\n"
        if manifest.get("build_number") is not None
        else ""
    )
    return (
        f"Rolling pre-release built from `main` for the `{manifest['channel']}` channel.\n"
        "\n"
        f"- **Display version:** `{manifest['display_version']}`\n"
        f"- **Cargo version:** `{manifest['version']}`\n"
        f"{build_line}"
        f"- **Commit:** `{manifest['commit']}` (`{short_sha}`)\n"
        f"- **Published (UTC):** `{manifest['published_at']}`\n"
        f"- **Workflow run:** {manifest['run_url']}\n"
        "\n"
        "## Assets\n"
        "\n"
        "| Asset | Size (bytes) | SHA-256 |\n"
        "| --- | ---: | --- |\n"
        f"| `{msi['name']}` | {msi['size']} | `{msi['sha256']}` |\n"
        f"| `{zip_asset['name']}` | {zip_asset['size']} | `{zip_asset['sha256']}` |\n"
        f"| `{MANIFEST_NAME}` | — | Machine-readable metadata (`schema_version: {manifest['schema_version']}`) |\n"
        f"| `{CHECKSUMS_NAME}` | — | SHA-256 checksums for MSI and portable ZIP |\n"
        "\n"
        "Packages are unsigned x64 builds and may trigger Windows SmartScreen warnings. "
        "Consecutive nightly MSIs built from the same `MAJOR.MINOR.PATCH` version support same-scope in-place upgrades.\n"
    )


def _stage_release(
    *,
    input_dir: Path,
    output_dir: Path,
    repo: str,
    commit: str,
    run_url: str,
    published_at: str | None,
    server_url: str,
    channel: str,
    tag: str,
    build_number: int | None,
    expected_version: str | None,
    fixed_names: bool,
    notes_out: Path | None,
) -> dict:
    """Copy verified release outputs and emit manifest.json and SHA256SUMS.txt."""
    if not _REPO_RE.match(repo):
        raise ValueError(f"Repository must match owner/name: {repo}")
    if not _COMMIT_RE.match(commit):
        raise ValueError(f"Commit must be a 40-character hexadecimal SHA: {commit}")
    commit_lower = commit.lower()
    if build_number is not None and (isinstance(build_number, bool) or build_number < 1):
        raise ValueError(f"build_number must be a positive integer: {build_number}")
    clean_run_url = _validate_https_url(run_url, "run_url")
    clean_server_url = _validate_https_url(server_url.rstrip("/"), "server_url")
    if not channel or any(ch.isspace() for ch in channel):
        raise ValueError(f"channel must be non-empty without whitespace: {channel}")
    if not tag or any(ch.isspace() for ch in tag):
        raise ValueError(f"tag must be non-empty without whitespace: {tag}")
    clean_published_at = _validate_published_at(published_at)

    resolved_input = input_dir.resolve()
    resolved_output = output_dir.resolve()
    if resolved_input == resolved_output:
        raise ValueError("output_dir must be distinct from input_dir.")
    if notes_out is not None:
        resolved_notes = notes_out.resolve()
        if resolved_notes == resolved_output or resolved_output in resolved_notes.parents:
            raise ValueError("notes_out must not be placed inside output_dir.")

    version, source_msi, source_zip = discover_release_assets(resolved_input, expected_version)
    if not fixed_names:
        expected_tag = f"v{version}"
        if tag != expected_tag:
            raise ValueError(
                f"Stable release tag '{tag}' must match package version tag '{expected_tag}'."
            )

    msi_name = NIGHTLY_MSI_NAME if fixed_names else source_msi.name
    zip_name = NIGHTLY_ZIP_NAME if fixed_names else source_zip.name

    resolved_output.mkdir(parents=True, exist_ok=True)
    staged_msi = resolved_output / msi_name
    staged_zip = resolved_output / zip_name
    shutil.copy2(source_msi, staged_msi)
    shutil.copy2(source_zip, staged_zip)

    msi_sha, msi_size = sha256_file(staged_msi)
    zip_sha, zip_size = sha256_file(staged_zip)
    base_download_url = f"{clean_server_url}/{repo}/releases/download/{tag}"

    display_version = format_display_version(version, channel, commit_lower, build_number)
    manifest = {
        "schema_version": SCHEMA_VERSION,
        "channel": channel,
        "tag": tag,
        "version": version,
        "display_version": display_version,
        "build_number": build_number,
        "commit": commit_lower,
        "published_at": clean_published_at,
        "run_url": clean_run_url,
        "assets": {
            "msi": {
                "name": msi_name,
                "sha256": msi_sha,
                "size": msi_size,
                "download_url": f"{base_download_url}/{msi_name}",
            },
            "portable_zip": {
                "name": zip_name,
                "sha256": zip_sha,
                "size": zip_size,
                "download_url": f"{base_download_url}/{zip_name}",
            },
        },
    }

    checksums_text = f"{msi_sha}  {msi_name}\n{zip_sha}  {zip_name}\n"
    (resolved_output / CHECKSUMS_NAME).write_text(checksums_text, encoding="utf-8", newline="\n")
    (resolved_output / MANIFEST_NAME).write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n"
    )

    if notes_out is not None:
        notes_out.parent.mkdir(parents=True, exist_ok=True)
        notes_out.write_text(_build_release_notes(manifest), encoding="utf-8", newline="\n")

    return manifest


def prepare_nightly_release(
    *,
    input_dir: Path,
    output_dir: Path,
    repo: str,
    commit: str,
    run_url: str,
    published_at: str | None = None,
    server_url: str = "https://github.com",
    channel: str = "nightly",
    tag: str = "nightly",
    build_number: int | None = None,
    expected_version: str | None = None,
    notes_out: Path | None = None,
) -> dict:
    """Copy verified release outputs to fixed nightly names and emit metadata files."""
    return _stage_release(
        input_dir=input_dir,
        output_dir=output_dir,
        repo=repo,
        commit=commit,
        run_url=run_url,
        published_at=published_at,
        server_url=server_url,
        channel=channel,
        tag=tag,
        build_number=build_number,
        expected_version=expected_version,
        fixed_names=True,
        notes_out=notes_out,
    )


def prepare_stable_release(
    *,
    input_dir: Path,
    output_dir: Path,
    repo: str,
    commit: str,
    run_url: str,
    tag: str,
    published_at: str | None = None,
    server_url: str = "https://github.com",
    expected_version: str | None = None,
) -> dict:
    """Copy versioned stable release outputs and emit matching manifest.json and SHA256SUMS.txt."""
    return _stage_release(
        input_dir=input_dir,
        output_dir=output_dir,
        repo=repo,
        commit=commit,
        run_url=run_url,
        published_at=published_at,
        server_url=server_url,
        channel="stable",
        tag=tag,
        build_number=None,
        expected_version=expected_version,
        fixed_names=False,
        notes_out=None,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--print-stale-assets",
        action="store_true",
        help="Read existing release asset names from stdin and print those outside the nightly contract.",
    )
    parser.add_argument("--mode", choices=("nightly", "stable"), default="nightly")
    parser.add_argument("--input-dir", type=Path)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--repo")
    parser.add_argument("--commit")
    parser.add_argument("--run-url")
    parser.add_argument("--published-at")
    parser.add_argument("--server-url", default="https://github.com")
    parser.add_argument("--channel", default="nightly")
    parser.add_argument("--tag")
    parser.add_argument("--build-number", type=int)
    parser.add_argument("--expected-version")
    parser.add_argument("--notes-out", type=Path)
    args = parser.parse_args(argv)

    if args.print_stale_assets:
        for name in find_stale_assets(sys.stdin.read().splitlines()):
            print(name)
        return 0

    required = {
        "--input-dir": args.input_dir,
        "--output-dir": args.output_dir,
        "--repo": args.repo,
        "--commit": args.commit,
        "--run-url": args.run_url,
    }
    if args.mode == "stable":
        required["--tag"] = args.tag
    missing = [flag for flag, value in required.items() if not value]
    if missing:
        parser.error(f"Missing required arguments: {', '.join(missing)}")

    try:
        if args.mode == "stable":
            manifest = prepare_stable_release(
                input_dir=args.input_dir,
                output_dir=args.output_dir,
                repo=args.repo,
                commit=args.commit,
                run_url=args.run_url,
                tag=args.tag,
                published_at=args.published_at,
                server_url=args.server_url,
                expected_version=args.expected_version,
            )
        else:
            manifest = prepare_nightly_release(
                input_dir=args.input_dir,
                output_dir=args.output_dir,
                repo=args.repo,
                commit=args.commit,
                run_url=args.run_url,
                published_at=args.published_at,
                server_url=args.server_url,
                channel=args.channel,
                tag=args.tag or "nightly",
                build_number=args.build_number,
                expected_version=args.expected_version,
                notes_out=args.notes_out,
            )
    except ValueError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1

    print(
        f"Prepared {manifest['channel']} assets for version {manifest['version']} "
        f"at commit {manifest['commit'][:7]} in {args.output_dir}."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
