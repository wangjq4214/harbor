"""Unit tests for scripts/packaging/prepare_nightly_release.py."""

import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "packaging" / "prepare_nightly_release.py"
SPEC = importlib.util.spec_from_file_location("prepare_nightly_release", SCRIPT)
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)

SAMPLE_COMMIT = "A1B2C3D4E5F60718293A4B5C6D7E8F9012345678"
SAMPLE_RUN_URL = "https://github.com/wangjq4214/harbor/actions/runs/123456789"
SAMPLE_REPO = "wangjq4214/harbor"
SAMPLE_TIME = "2026-12-25T02:30:00Z"


def write_pair(directory: Path, version: str, msi_bytes: bytes = b"msi-data", zip_bytes: bytes = b"zip-data"):
    directory.mkdir(parents=True, exist_ok=True)
    msi = directory / f"harbor-{version}-windows-x64.msi"
    zip_path = directory / f"harbor-{version}-windows-x64-portable.zip"
    msi.write_bytes(msi_bytes)
    zip_path.write_bytes(zip_bytes)
    return msi, zip_path


class PrepareNightlyReleaseTests(unittest.TestCase):
    def test_stages_contract_assets_manifest_checksums_and_notes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_dir = root / "in"
            out_dir = root / "out"
            notes_path = root / "notes.md"
            msi_bytes = b"harbor-msi-payload-0.2.0"
            zip_bytes = b"harbor-zip-payload-0.2.0"
            write_pair(in_dir, "0.2.0", msi_bytes, zip_bytes)

            manifest = mod.prepare_nightly_release(
                input_dir=in_dir,
                output_dir=out_dir,
                repo=SAMPLE_REPO,
                commit=SAMPLE_COMMIT,
                run_url=SAMPLE_RUN_URL,
                published_at=SAMPLE_TIME,
                notes_out=notes_path,
            )

            self.assertEqual(
                sorted(p.name for p in out_dir.iterdir()),
                sorted(mod.CONTRACT_ASSETS),
            )
            msi_sha = hashlib.sha256(msi_bytes).hexdigest()
            zip_sha = hashlib.sha256(zip_bytes).hexdigest()

            expected_manifest = {
                "schema_version": 1,
                "channel": "nightly",
                "tag": "nightly",
                "version": "0.2.0",
                "display_version": f"0.2.0-nightly+{SAMPLE_COMMIT.lower()[:7]}",
                "build_number": None,
                "commit": SAMPLE_COMMIT.lower(),
                "published_at": SAMPLE_TIME,
                "run_url": SAMPLE_RUN_URL,
                "assets": {
                    "msi": {
                        "name": mod.NIGHTLY_MSI_NAME,
                        "sha256": msi_sha,
                        "size": len(msi_bytes),
                        "download_url": f"https://github.com/{SAMPLE_REPO}/releases/download/nightly/{mod.NIGHTLY_MSI_NAME}",
                    },
                    "portable_zip": {
                        "name": mod.NIGHTLY_ZIP_NAME,
                        "sha256": zip_sha,
                        "size": len(zip_bytes),
                        "download_url": f"https://github.com/{SAMPLE_REPO}/releases/download/nightly/{mod.NIGHTLY_ZIP_NAME}",
                    },
                },
            }
            self.assertEqual(manifest, expected_manifest)
            loaded = json.loads((out_dir / mod.MANIFEST_NAME).read_text(encoding="utf-8"))
            self.assertEqual(loaded, expected_manifest)

            checksums = (out_dir / mod.CHECKSUMS_NAME).read_text(encoding="utf-8")
            self.assertEqual(
                checksums,
                f"{msi_sha}  {mod.NIGHTLY_MSI_NAME}\n{zip_sha}  {mod.NIGHTLY_ZIP_NAME}\n",
            )
            self.assertEqual((out_dir / mod.NIGHTLY_MSI_NAME).read_bytes(), msi_bytes)
            self.assertEqual((out_dir / mod.NIGHTLY_ZIP_NAME).read_bytes(), zip_bytes)

            notes = notes_path.read_text(encoding="utf-8")
            self.assertIn("0.2.0", notes)
            self.assertIn(f"0.2.0-nightly+{SAMPLE_COMMIT.lower()[:7]}", notes)
            self.assertIn(SAMPLE_COMMIT.lower(), notes)
            self.assertIn(SAMPLE_COMMIT.lower()[:7], notes)
            self.assertIn(msi_sha, notes)
            self.assertIn(zip_sha, notes)
            self.assertIn(SAMPLE_RUN_URL, notes)

    def test_build_number_populates_display_version_and_notes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_dir = root / "in"
            out_dir = root / "out"
            notes_path = root / "notes.md"
            write_pair(in_dir, "0.2.0")

            manifest = mod.prepare_nightly_release(
                input_dir=in_dir,
                output_dir=out_dir,
                repo=SAMPLE_REPO,
                commit=SAMPLE_COMMIT,
                run_url=SAMPLE_RUN_URL,
                published_at=SAMPLE_TIME,
                build_number=42,
                notes_out=notes_path,
            )
            self.assertEqual(manifest["build_number"], 42)
            self.assertEqual(
                manifest["display_version"],
                f"0.2.0-nightly.42+{SAMPLE_COMMIT.lower()[:7]}",
            )
            notes = notes_path.read_text(encoding="utf-8")
            self.assertIn("**Build number:** `42`", notes)
            self.assertIn(manifest["display_version"], notes)

            with self.assertRaisesRegex(ValueError, "build_number"):
                mod.prepare_nightly_release(
                    input_dir=in_dir,
                    output_dir=root / "out2",
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                    build_number=0,
                )
            with self.assertRaisesRegex(ValueError, "build_number"):
                mod.prepare_nightly_release(
                    input_dir=in_dir,
                    output_dir=root / "out3",
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                    build_number=True,
                )

            result = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(SCRIPT),
                    "--input-dir",
                    str(in_dir),
                    "--output-dir",
                    str(root / "out4"),
                    "--repo",
                    SAMPLE_REPO,
                    "--commit",
                    SAMPLE_COMMIT,
                    "--run-url",
                    SAMPLE_RUN_URL,
                    "--build-number",
                    "-3",
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("build_number", result.stderr)

    def test_version_bump_keeps_fixed_filenames(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_dir = root / "in"
            out_dir = root / "out"
            write_pair(in_dir, "0.3.0")

            manifest = mod.prepare_nightly_release(
                input_dir=in_dir,
                output_dir=out_dir,
                repo=SAMPLE_REPO,
                commit=SAMPLE_COMMIT,
                run_url=SAMPLE_RUN_URL,
                published_at=SAMPLE_TIME,
                expected_version="0.3.0",
            )
            self.assertEqual(manifest["version"], "0.3.0")
            self.assertEqual(
                sorted(p.name for p in out_dir.iterdir()),
                sorted(mod.CONTRACT_ASSETS),
            )

    def test_find_stale_assets_and_cli_mode(self):
        existing = [
            mod.NIGHTLY_MSI_NAME,
            mod.NIGHTLY_ZIP_NAME,
            mod.MANIFEST_NAME,
            mod.CHECKSUMS_NAME,
            "harbor-0.2.0-windows-x64.msi",
            "harbor-0.2.0-windows-x64-portable.zip",
            "old.txt",
            "",
        ]
        self.assertEqual(
            mod.find_stale_assets(existing),
            [
                "harbor-0.2.0-windows-x64-portable.zip",
                "harbor-0.2.0-windows-x64.msi",
                "old.txt",
            ],
        )
        result = subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--print-stale-assets"],
            input="\n".join(existing) + "\n",
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            result.stdout.splitlines(),
            [
                "harbor-0.2.0-windows-x64-portable.zip",
                "harbor-0.2.0-windows-x64.msi",
                "old.txt",
            ],
        )

    def test_rejects_invalid_inputs_and_pair_mismatches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out_dir = root / "out"

            # Missing ZIP
            missing_zip = root / "missing_zip"
            missing_zip.mkdir()
            (missing_zip / "harbor-0.2.0-windows-x64.msi").write_bytes(b"x")
            with self.assertRaisesRegex(ValueError, "Expected exactly 1 portable ZIP"):
                mod.prepare_nightly_release(
                    input_dir=missing_zip,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )

            # Duplicate MSI
            dup_msi = root / "dup_msi"
            write_pair(dup_msi, "0.2.0")
            (dup_msi / "harbor-0.2.1-windows-x64.msi").write_bytes(b"y")
            with self.assertRaisesRegex(ValueError, "Expected exactly 1 MSI"):
                mod.prepare_nightly_release(
                    input_dir=dup_msi,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )

            # Version mismatch between MSI and ZIP
            mismatch = root / "mismatch"
            mismatch.mkdir()
            (mismatch / "harbor-0.2.0-windows-x64.msi").write_bytes(b"x")
            (mismatch / "harbor-0.2.1-windows-x64-portable.zip").write_bytes(b"y")
            with self.assertRaisesRegex(ValueError, "does not match portable ZIP version"):
                mod.prepare_nightly_release(
                    input_dir=mismatch,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )

            # Prerelease and out-of-bounds versions
            prerelease = root / "prerelease"
            write_pair(prerelease, "0.2.0-rc.1")
            with self.assertRaisesRegex(ValueError, "Only stable"):
                mod.prepare_nightly_release(
                    input_dir=prerelease,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )

            oob = root / "oob"
            write_pair(oob, "256.0.0")
            with self.assertRaisesRegex(ValueError, "cannot be represented"):
                mod.prepare_nightly_release(
                    input_dir=oob,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )

            valid = root / "valid"
            write_pair(valid, "0.2.0")

            # Bad commit, repo, run_url, overlapping output_dir, notes inside output_dir
            with self.assertRaisesRegex(ValueError, "40-character hexadecimal"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit="abc123",
                    run_url=SAMPLE_RUN_URL,
                )
            with self.assertRaisesRegex(ValueError, "owner/name"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=out_dir,
                    repo="invalid",
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )
            with self.assertRaisesRegex(ValueError, "https://"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url="http://github.com/run/1",
                )
            with self.assertRaisesRegex(ValueError, "distinct"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=valid,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                )
            with self.assertRaisesRegex(ValueError, "notes_out"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                    notes_out=out_dir / "notes.md",
                )
            with self.assertRaisesRegex(ValueError, "expected version"):
                mod.prepare_nightly_release(
                    input_dir=valid,
                    output_dir=out_dir,
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                    expected_version="0.3.0",
                )

    def test_cli_returns_nonzero_on_validation_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_dir = root / "in"
            in_dir.mkdir()
            result = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(SCRIPT),
                    "--input-dir",
                    str(in_dir),
                    "--output-dir",
                    str(root / "out"),
                    "--repo",
                    SAMPLE_REPO,
                    "--commit",
                    SAMPLE_COMMIT,
                    "--run-url",
                    SAMPLE_RUN_URL,
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("Error:", result.stderr)

    def test_stable_mode_preserves_versioned_names_and_manifest_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_dir = root / "in"
            out_dir = root / "stable-out"
            msi_bytes = b"harbor-stable-msi-0.2.2"
            zip_bytes = b"harbor-stable-zip-0.2.2"
            write_pair(in_dir, "0.2.2", msi_bytes, zip_bytes)

            result = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(SCRIPT),
                    "--mode",
                    "stable",
                    "--input-dir",
                    str(in_dir),
                    "--output-dir",
                    str(out_dir),
                    "--repo",
                    SAMPLE_REPO,
                    "--commit",
                    SAMPLE_COMMIT,
                    "--run-url",
                    SAMPLE_RUN_URL,
                    "--published-at",
                    SAMPLE_TIME,
                    "--tag",
                    "v0.2.2",
                    "--expected-version",
                    "0.2.2",
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                sorted(p.name for p in out_dir.iterdir()),
                sorted([
                    "harbor-0.2.2-windows-x64.msi",
                    "harbor-0.2.2-windows-x64-portable.zip",
                    mod.MANIFEST_NAME,
                    mod.CHECKSUMS_NAME,
                ]),
            )
            msi_sha = hashlib.sha256(msi_bytes).hexdigest()
            zip_sha = hashlib.sha256(zip_bytes).hexdigest()
            loaded = json.loads((out_dir / mod.MANIFEST_NAME).read_text(encoding="utf-8"))
            self.assertEqual(
                loaded,
                {
                    "schema_version": 1,
                    "channel": "stable",
                    "tag": "v0.2.2",
                    "version": "0.2.2",
                    "display_version": f"0.2.2+{SAMPLE_COMMIT.lower()[:7]}",
                    "build_number": None,
                    "commit": SAMPLE_COMMIT.lower(),
                    "published_at": SAMPLE_TIME,
                    "run_url": SAMPLE_RUN_URL,
                    "assets": {
                        "msi": {
                            "name": "harbor-0.2.2-windows-x64.msi",
                            "sha256": msi_sha,
                            "size": len(msi_bytes),
                            "download_url": f"https://github.com/{SAMPLE_REPO}/releases/download/v0.2.2/harbor-0.2.2-windows-x64.msi",
                        },
                        "portable_zip": {
                            "name": "harbor-0.2.2-windows-x64-portable.zip",
                            "sha256": zip_sha,
                            "size": len(zip_bytes),
                            "download_url": f"https://github.com/{SAMPLE_REPO}/releases/download/v0.2.2/harbor-0.2.2-windows-x64-portable.zip",
                        },
                    },
                },
            )
            checksums = (out_dir / mod.CHECKSUMS_NAME).read_text(encoding="utf-8")
            self.assertEqual(
                checksums,
                f"{msi_sha}  harbor-0.2.2-windows-x64.msi\n{zip_sha}  harbor-0.2.2-windows-x64-portable.zip\n",
            )

            with self.assertRaisesRegex(ValueError, "must match package version tag"):
                mod.prepare_stable_release(
                    input_dir=in_dir,
                    output_dir=root / "bad-tag",
                    repo=SAMPLE_REPO,
                    commit=SAMPLE_COMMIT,
                    run_url=SAMPLE_RUN_URL,
                    tag="v0.2.1",
                )


if __name__ == "__main__":
    unittest.main()
