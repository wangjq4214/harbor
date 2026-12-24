"""Advisory coverage report and trusted sticky-comment tests; no network/Rust toolchain required."""

import argparse
import contextlib
import copy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
import urllib.error
import urllib.parse
import urllib.request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import coverage_report as report
import publish_coverage_comment as publisher


def metric(lines_cov, lines_cnt, regions_cov=None, regions_cnt=None, funcs_cov=None, funcs_cnt=None):
    return {
        "lines_covered": lines_cov,
        "lines_count": lines_cnt,
        "regions_covered": lines_cov if regions_cov is None else regions_cov,
        "regions_count": lines_cnt if regions_cnt is None else regions_cnt,
        "functions_covered": lines_cov if funcs_cov is None else funcs_cov,
        "functions_count": lines_cnt if funcs_cnt is None else funcs_cnt,
    }


def sample_llvm_cov_json(root_dir, files):
    entries = []
    for rel_path, lc, lt, rc, rt, fc, ft in files:
        entries.append(
            {
                "filename": str(Path(root_dir) / rel_path),
                "summary": {
                    "lines": {"covered": lc, "count": lt},
                    "regions": {"covered": rc, "count": rt},
                    "functions": {"covered": fc, "count": ft},
                },
            }
        )
    return json.dumps({"data": [{"files": entries}]})


def sample_report():
    base_crates = {
        "harbor": metric(60, 100, 70, 100, 10, 20),
        "harbor-app": metric(40, 100, 50, 100, 10, 20),
    }
    cand_crates = {
        "harbor": metric(75, 100, 80, 100, 12, 20),
        "harbor-app": metric(35, 100, 45, 100, 9, 20),
    }
    return {
        "schema": 1,
        "pr": 7,
        "run_id": 91,
        "run_number": 5,
        "attempt": 1,
        "base_sha": "1" * 40,
        "head_sha": "2" * 40,
        "merge_sha": "3" * 40,
        "environment": {
            "os": "Windows",
            "cpu": "CPU",
            "rustc": "rustc 1.99",
            "llvm_cov": "cargo-llvm-cov 0.6.15",
        },
        "revisions": {
            "base": {
                "error": None,
                "total": metric(100, 200, 120, 200, 20, 40),
                "crates": base_crates,
            },
            "candidate": {
                "error": None,
                "total": metric(110, 200, 125, 200, 21, 40),
                "crates": cand_crates,
            },
        },
    }


def archive(data):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as zipped:
        zipped.writestr("report.json", json.dumps(data))
    return stream.getvalue()


class FakeGitHub:
    repo = "owner/harbor"

    def __init__(self):
        self.data = sample_report()
        self.run = {
            "id": 91,
            "run_number": 5,
            "run_attempt": 1,
            "event": "pull_request",
            "status": "completed",
            "head_sha": "2" * 40,
            "repository": {"full_name": self.repo},
            "pull_requests": [{"number": 7}],
        }
        self.pr = {
            "number": 7,
            "state": "open",
            "head": {"sha": "2" * 40},
            "base": {"sha": "1" * 40, "repo": {"full_name": self.repo}},
            "merge_commit_sha": "3" * 40,
        }
        self.comments = []
        self.writes = []
        self.raw = None
        self.no_artifact = False
        self.reads = 0
        self.advance_on_read = None
        self.commit_pulls = [{"number": 7}]
        self.open_pulls = []
        self.seen_pages = []

    def request(self, path, method="GET", data=None, binary=False):
        if path == "/actions/runs/91":
            return copy.deepcopy(self.run)
        if path == "/pulls/7":
            self.reads += 1
            if self.reads == self.advance_on_read:
                self.pr["head"]["sha"] = "4" * 40
            return copy.deepcopy(self.pr)
        if path == "/actions/artifacts/6/zip":
            return self.raw if self.raw is not None else archive(self.data)
        if method in ("POST", "PATCH"):
            self.writes.append((path, method, data))
            if method == "POST":
                self.comments.append(
                    {
                        "id": 100,
                        "user": {"login": "github-actions[bot]", "type": "Bot"},
                        "body": data["body"],
                    }
                )
            else:
                comment = next(c for c in self.comments if path.endswith("/" + str(c["id"])))
                comment["body"] = data["body"]
            return {}
        raise AssertionError(f"unexpected request {path} {method}")

    def pages(self, path, key=None):
        self.seen_pages.append(path)
        if path == "/actions/runs/91/artifacts":
            return (
                []
                if self.no_artifact
                else [
                    {
                        "id": 6,
                        "name": f"pr-coverage-data-{self.run['run_attempt']}",
                        "size_in_bytes": 100,
                        "expired": False,
                    }
                ]
            )
        if path == "/issues/7/comments":
            return copy.deepcopy(self.comments)
        if path.startswith("/commits/"):
            if isinstance(self.commit_pulls, Exception):
                raise self.commit_pulls
            return copy.deepcopy(self.commit_pulls)
        if path.startswith("/pulls?"):
            return copy.deepcopy(self.open_pulls)
        raise AssertionError(f"unexpected pages {path}")

    def publish(self, attempt=None):
        with contextlib.redirect_stdout(io.StringIO()):
            publisher.publish(
                self,
                {
                    "workflow_run": {
                        "id": 91,
                        "run_attempt": attempt or self.run["run_attempt"],
                    }
                },
            )


class CoverageReportTests(unittest.TestCase):
    def test_parse_llvm_cov_groups_workspace_crates_and_ignores_external_or_tests(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            raw = sample_llvm_cov_json(
                root,
                [
                    ("src/main.rs", 10, 20, 12, 24, 2, 4),
                    ("src/diagnostics/bundle.rs", 30, 40, 35, 50, 4, 6),
                    ("crates/harbor-app/src/command.rs", 50, 100, 60, 120, 5, 10),
                    ("tests/diagnostics_resilience.rs", 99, 99, 99, 99, 9, 9),
                    ("crates/harbor-app/tests/ignored.rs", 99, 99, 99, 99, 9, 9),
                ],
            )
            payload = json.loads(raw)
            payload["data"][0]["files"].append(
                {
                    "filename": str(root.parent / "external" / "dep.rs"),
                    "summary": {
                        "lines": {"covered": 5, "count": 5},
                        "regions": {"covered": 5, "count": 5},
                        "functions": {"covered": 1, "count": 1},
                    },
                }
            )
            total, crates = report.parse_llvm_cov_json(json.dumps(payload), root)
            self.assertEqual(set(crates), {"harbor", "harbor-app"})
            self.assertEqual(crates["harbor"], metric(40, 60, 47, 74, 6, 10))
            self.assertEqual(crates["harbor-app"], metric(50, 100, 60, 120, 5, 10))
            self.assertEqual(total, metric(90, 160, 107, 194, 11, 20))

    def test_parse_llvm_cov_rejects_empty_or_malformed_payloads(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for bad in (
                "{}",
                json.dumps({"data": []}),
                json.dumps({"data": [{"files": []}]}),
                sample_llvm_cov_json(root, [("tests/only.rs", 1, 1, 1, 1, 1, 1)]),
                sample_llvm_cov_json(root, [("src/main.rs", 11, 10, 1, 1, 1, 1)]),
            ):
                with self.subTest(bad=bad[:60]), self.assertRaises(ValueError):
                    report.parse_llvm_cov_json(bad, root)

    def test_validate_report_rejects_invalid_metrics_shas_and_errors(self):
        for key, value in (
            ("schema", True),
            ("schema", 2),
            ("pr", True),
            ("pr", 0),
            ("base_sha", "bad"),
            ("merge_sha", "g" * 40),
        ):
            data = sample_report()
            data[key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                report.validate_report(data)

        for bad_val in (True, -1, 201, 50.5, "50", None):
            data = sample_report()
            data["revisions"]["base"]["total"]["lines_covered"] = bad_val
            with self.subTest(bad_val=bad_val), self.assertRaises(ValueError):
                report.validate_report(data)

        data = sample_report()
        data["revisions"]["base"]["crates"]["../escape"] = metric(1, 1)
        with self.assertRaises(ValueError):
            report.validate_report(data)

        data = sample_report()
        data["revisions"]["candidate"]["error"] = "made up"
        with self.assertRaises(ValueError):
            report.validate_report(data)

        data = sample_report()
        data["revisions"]["candidate"]["error"] = "measurement failed"
        with self.assertRaises(ValueError):
            report.validate_report(data)

    def test_render_report_shows_deltas_added_crates_scope_and_escapes_env(self):
        data = sample_report()
        data["revisions"]["candidate"]["crates"]["harbor-new"] = metric(10, 20, 10, 20, 2, 4)
        data["environment"]["cpu"] = "@everyone\n| [link](https://evil.test) | <script>"
        text = report.render_report(data)
        self.assertIn("Test coverage changes (advisory)", text)
        self.assertIn("do not block merging", text)
        self.assertIn("50.00% (100/200)", text)
        self.assertIn("55.00% (110/200)", text)
        self.assertIn("+5.00 pp", text)
        self.assertIn("`harbor` | 60.00% | 75.00% | +15.00 pp", text)
        self.assertIn("`harbor-app` | 40.00% | 35.00% | -5.00 pp", text)
        self.assertIn("`harbor-new` | — | 50.00% | —", text)
        self.assertIn("default `--workspace` test suite", text)
        self.assertIn("**Not measured:** `#[ignore]` `gpu::`, `pty::`, `native::`, and `perf::` suites.", text)
        self.assertNotIn("@everyone", text)
        self.assertNotIn("[link]", text)
        self.assertNotIn("<script>", text)

    def test_render_report_displays_typed_failure_cleanly(self):
        data = sample_report()
        data["revisions"]["base"] = {"error": "measurement failed", "total": None, "crates": {}}
        text = report.render_report(data)
        self.assertIn("Coverage comparison unavailable", text)
        self.assertIn("| Base | measurement failed |", text)
        self.assertIn("| Candidate | measured |", text)

    def test_parse_llvm_cov_env_unwraps_quotes_preserves_separators_and_validates(self):
        raw = "\n".join(
            [
                r"LLVM_PROFILE_FILE=D:\work\target\harbor-%p-%20m.profraw",
                "__CARGO_LLVM_COV_RUSTC_WRAPPER=1",
                "__CARGO_LLVM_COV_RUSTC_WRAPPER_RUSTFLAGS=-C\x1finstrument-coverage\x1f--cfg=coverage",
                r'RUSTC_WRAPPER="C:\Users\Dev User\.cargo\bin\cargo-llvm-cov.exe"',
                "",
                "CARGO_LLVM_COV=1",
            ]
        )
        parsed = report.parse_llvm_cov_env(raw)
        self.assertEqual(
            parsed["LLVM_PROFILE_FILE"],
            r"D:\work\target\harbor-%p-%20m.profraw",
        )
        self.assertEqual(
            parsed["__CARGO_LLVM_COV_RUSTC_WRAPPER_RUSTFLAGS"],
            "-C\x1finstrument-coverage\x1f--cfg=coverage",
        )
        self.assertEqual(
            parsed["RUSTC_WRAPPER"],
            r"C:\Users\Dev User\.cargo\bin\cargo-llvm-cov.exe",
        )
        self.assertEqual(parsed["CARGO_LLVM_COV"], "1")

        for bad in (
            "",
            "   \n",
            "CARGO_LLVM_COV=1\n",
            "LLVM_PROFILE_FILE=\n",
            "not-an-assignment\nLLVM_PROFILE_FILE=tmp\n",
            "1BAD_KEY=val\nLLVM_PROFILE_FILE=tmp\n",
            "BAD-KEY=val\nLLVM_PROFILE_FILE=tmp\n",
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                report.parse_llvm_cov_env(bad)

    def test_measure_orchestrates_base_and_candidate_and_records_partial_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base_dir = root / "base"
            cand_dir = root / "candidate"
            for d in (base_dir, cand_dir):
                (d / "scripts" / "dev").mkdir(parents=True)
                (d / "scripts" / "dev" / "test_cargo.ps1").write_text("", encoding="utf-8")
            event = root / "event.json"
            event.write_text(
                json.dumps(
                    {
                        "number": 7,
                        "pull_request": {
                            "base": {"sha": "1" * 40},
                            "head": {"sha": "2" * 40},
                        },
                    }
                ),
                encoding="utf-8",
            )
            out = root / "out"
            expected_build_dir = str(out.resolve() / "build")
            args = argparse.Namespace(event=event, base=base_dir, candidate=cand_dir, out=out)
            revision_steps = {"base": [], "candidate": []}

            def fake_command(arguments, **kwargs):
                if arguments == ["rustc", "--version"]:
                    return "rustc 1.99"
                if arguments == ["cargo", "llvm-cov", "--version"]:
                    return "cargo-llvm-cov 0.6.15"
                if arguments[:2] == ["git", "rev-parse"]:
                    return ("1" if kwargs["cwd"].name == "base" else "3") * 40
                label = kwargs["cwd"].name
                if arguments[:3] == ["cargo", "llvm-cov", "clean"]:
                    revision_steps[label].append("llvm-cov-clean")
                    self.assertNotIn("--target-dir", arguments)
                    self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], expected_build_dir)
                    return ""
                if arguments == ["cargo", "clean", "--locked", "--workspace"]:
                    revision_steps[label].append("cargo-clean")
                    self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], expected_build_dir)
                    return ""
                if arguments[:3] == ["cargo", "llvm-cov", "show-env"]:
                    revision_steps[label].append("show-env")
                    self.assertNotIn("--target-dir", arguments)
                    self.assertNotIn("--json", arguments)
                    self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], expected_build_dir)
                    return "\n".join(
                        [
                            "LLVM_PROFILE_FILE=tmp",
                            r'RUSTC_WRAPPER="C:\Users\Dev User\.cargo\bin\cargo-llvm-cov.exe"',
                        ]
                    )
                if len(arguments) >= 5 and "test_cargo.ps1" in arguments[4]:
                    revision_steps[label].append("test")
                    self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], expected_build_dir)
                    self.assertEqual(kwargs["env"]["LLVM_PROFILE_FILE"], "tmp")
                    self.assertEqual(
                        kwargs["env"]["RUSTC_WRAPPER"],
                        r"C:\Users\Dev User\.cargo\bin\cargo-llvm-cov.exe",
                    )
                    if label == "base":
                        raise RuntimeError("base test failed")
                    return "ok"
                if arguments[:3] == ["cargo", "llvm-cov", "report"]:
                    revision_steps[label].append("report")
                    self.assertNotIn("--target-dir", arguments)
                    self.assertIn("--workspace", arguments)
                    self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], expected_build_dir)
                    self.assertEqual(kwargs["env"]["LLVM_PROFILE_FILE"], "tmp")
                    self.assertEqual(
                        kwargs["env"]["RUSTC_WRAPPER"],
                        r"C:\Users\Dev User\.cargo\bin\cargo-llvm-cov.exe",
                    )
                    return sample_llvm_cov_json(
                        kwargs["cwd"], [("src/main.rs", 8, 10, 8, 10, 2, 2)]
                    )
                raise AssertionError(f"unexpected command: {arguments}")

            env = {
                "GITHUB_RUN_ID": "91",
                "GITHUB_RUN_NUMBER": "5",
                "GITHUB_RUN_ATTEMPT": "1",
                "GITHUB_SHA": "3" * 40,
                "GITHUB_STEP_SUMMARY": "",
            }
            with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
                report, "command", side_effect=fake_command
            ), contextlib.redirect_stdout(io.StringIO()):
                report.measure(args)

            written = json.loads((out / "report.json").read_text(encoding="utf-8"))
            self.assertEqual(written["revisions"]["base"]["error"], "measurement failed")
            self.assertIsNone(written["revisions"]["base"]["total"])
            self.assertIsNone(written["revisions"]["candidate"]["error"])
            self.assertEqual(written["revisions"]["candidate"]["total"], metric(8, 10, 8, 10, 2, 2))
            self.assertEqual(
                revision_steps["base"],
                ["llvm-cov-clean", "cargo-clean", "show-env", "test"],
            )
            self.assertEqual(
                revision_steps["candidate"],
                ["llvm-cov-clean", "cargo-clean", "show-env", "test", "report"],
            )

    def test_base_cache_hit_skips_base_measurement(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cand_dir = root / "candidate"
            (cand_dir / "scripts" / "dev").mkdir(parents=True)
            (cand_dir / "scripts" / "dev" / "test_cargo.ps1").write_text("", encoding="utf-8")
            event = root / "event.json"
            event.write_text(
                json.dumps(
                    {
                        "number": 7,
                        "pull_request": {
                            "base": {"sha": "1" * 40},
                            "head": {"sha": "2" * 40},
                        },
                    }
                ),
                encoding="utf-8",
            )
            out = root / "out"
            cache_path = out / "base-cache.json"
            env_info = {
                "os": "Windows",
                "cpu": "CPU",
                "rustc": "rustc 1.99",
                "llvm_cov": "cargo-llvm-cov 0.6.15",
            }
            base_total = metric(10, 20, 10, 20, 2, 4)
            base_crates = {"harbor": metric(10, 20, 10, 20, 2, 4)}
            report.save_base_cache(cache_path, "1" * 40, env_info, base_total, base_crates)

            calls = []

            def fake_command(arguments, **kwargs):
                calls.append(arguments)
                if arguments == ["rustc", "--version"]:
                    return "rustc 1.99"
                if arguments == ["cargo", "llvm-cov", "--version"]:
                    return "cargo-llvm-cov 0.6.15"
                if arguments[:2] == ["git", "rev-parse"]:
                    self.assertEqual(kwargs["cwd"], cand_dir.resolve())
                    return "3" * 40
                if arguments[:3] == ["cargo", "llvm-cov", "show-env"]:
                    return "LLVM_PROFILE_FILE=tmp\n"
                if arguments[:3] == ["cargo", "llvm-cov", "report"]:
                    return sample_llvm_cov_json(
                        kwargs["cwd"], [("src/main.rs", 12, 20, 12, 20, 3, 4)]
                    )
                return ""

            args = argparse.Namespace(
                event=event,
                base=None,
                candidate=cand_dir,
                out=out,
                base_cache=cache_path,
                write_base_cache=None,
            )
            env = {
                "GITHUB_RUN_ID": "91",
                "GITHUB_RUN_NUMBER": "5",
                "GITHUB_RUN_ATTEMPT": "1",
                "GITHUB_SHA": "3" * 40,
                "GITHUB_STEP_SUMMARY": "",
            }
            with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
                report, "command", side_effect=fake_command
            ), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                report.measure(args)

            written = json.loads((out / "report.json").read_text(encoding="utf-8"))
            self.assertIsNone(written["revisions"]["base"]["error"])
            self.assertEqual(written["revisions"]["base"]["total"], base_total)
            self.assertEqual(written["revisions"]["candidate"]["total"], metric(12, 20, 12, 20, 3, 4))
            # Only candidate git rev-parse ran (no base checkout measurement).
            self.assertEqual(sum(1 for c in calls if c[:2] == ["git", "rev-parse"]), 1)

    def test_base_cache_mismatch_or_corruption_falls_back_to_live_base(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base_dir = root / "base"
            cand_dir = root / "candidate"
            for d in (base_dir, cand_dir):
                (d / "scripts" / "dev").mkdir(parents=True)
                (d / "scripts" / "dev" / "test_cargo.ps1").write_text("", encoding="utf-8")
            event = root / "event.json"
            event.write_text(
                json.dumps(
                    {
                        "number": 7,
                        "pull_request": {
                            "base": {"sha": "1" * 40},
                            "head": {"sha": "2" * 40},
                        },
                    }
                ),
                encoding="utf-8",
            )
            env_info = {
                "os": "Windows",
                "cpu": "CPU",
                "rustc": "rustc 1.99",
                "llvm_cov": "cargo-llvm-cov 0.6.15",
            }
            for kind in ("wrong_sha", "wrong_rustc", "wrong_llvm_cov", "corrupt_json"):
                with self.subTest(kind=kind):
                    out = root / f"out-{kind}"
                    cache_path = out / "base-cache.json"
                    write_path = out / "written-base-cache.json"
                    cache_path.parent.mkdir(parents=True, exist_ok=True)
                    if kind == "corrupt_json":
                        cache_path.write_text("{not-json", encoding="utf-8")
                    else:
                        bad_env = dict(env_info)
                        bad_sha = "1" * 40
                        if kind == "wrong_sha":
                            bad_sha = "a" * 40
                        elif kind == "wrong_rustc":
                            bad_env["rustc"] = "rustc 1.98"
                        elif kind == "wrong_llvm_cov":
                            bad_env["llvm_cov"] = "cargo-llvm-cov 0.6.14"
                        report.save_base_cache(
                            cache_path,
                            bad_sha,
                            bad_env,
                            metric(1, 2),
                            {"harbor": metric(1, 2)},
                        )

                    def fake_command(arguments, **kwargs):
                        if arguments == ["rustc", "--version"]:
                            return "rustc 1.99"
                        if arguments == ["cargo", "llvm-cov", "--version"]:
                            return "cargo-llvm-cov 0.6.15"
                        if arguments[:2] == ["git", "rev-parse"]:
                            return ("1" if kwargs["cwd"].name == "base" else "3") * 40
                        if arguments[:3] == ["cargo", "llvm-cov", "show-env"]:
                            return "LLVM_PROFILE_FILE=tmp\n"
                        if arguments[:3] == ["cargo", "llvm-cov", "report"]:
                            cov = 8 if kwargs["cwd"].name == "base" else 9
                            return sample_llvm_cov_json(
                                kwargs["cwd"], [("src/main.rs", cov, 10, cov, 10, 2, 2)]
                            )
                        return ""

                    args = argparse.Namespace(
                        event=event,
                        base=base_dir,
                        candidate=cand_dir,
                        out=out,
                        base_cache=cache_path,
                        write_base_cache=write_path,
                    )
                    env = {
                        "GITHUB_RUN_ID": "91",
                        "GITHUB_RUN_NUMBER": "5",
                        "GITHUB_RUN_ATTEMPT": "1",
                        "GITHUB_SHA": "3" * 40,
                        "GITHUB_STEP_SUMMARY": "",
                    }
                    with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
                        report, "command", side_effect=fake_command
                    ), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(
                        io.StringIO()
                    ):
                        report.measure(args)

                    written = json.loads((out / "report.json").read_text(encoding="utf-8"))
                    self.assertEqual(written["revisions"]["base"]["total"], metric(8, 10, 8, 10, 2, 2))
                    self.assertEqual(written["revisions"]["candidate"]["total"], metric(9, 10, 9, 10, 2, 2))
                    rebuilt = json.loads(write_path.read_text(encoding="utf-8"))
                    self.assertEqual(rebuilt["schema"], report.BASE_CACHE_SCHEMA)
                    self.assertEqual(rebuilt["sha"], "1" * 40)
                    self.assertEqual(rebuilt["total"], metric(8, 10, 8, 10, 2, 2))

    def test_measure_single_writes_validated_base_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            repo = root / "repo"
            (repo / "scripts" / "dev").mkdir(parents=True)
            (repo / "scripts" / "dev" / "test_cargo.ps1").write_text("", encoding="utf-8")
            out = root / "out"
            cache_path = out / "base-cache.json"

            def fake_command(arguments, **kwargs):
                if arguments == ["rustc", "--version"]:
                    return "rustc 1.99"
                if arguments == ["cargo", "llvm-cov", "--version"]:
                    return "cargo-llvm-cov 0.6.15"
                if arguments[:2] == ["git", "rev-parse"]:
                    return "a" * 40
                if arguments[:3] == ["cargo", "llvm-cov", "show-env"]:
                    return "LLVM_PROFILE_FILE=tmp\n"
                if arguments[:3] == ["cargo", "llvm-cov", "report"]:
                    return sample_llvm_cov_json(
                        kwargs["cwd"], [("src/main.rs", 7, 10, 7, 10, 1, 2)]
                    )
                return ""

            args = argparse.Namespace(
                measure_single=repo,
                out=out,
                write_base_cache=cache_path,
            )
            with mock.patch.dict(os.environ, {"GITHUB_SHA": "a" * 40}, clear=False), mock.patch.object(
                report, "command", side_effect=fake_command
            ), contextlib.redirect_stdout(io.StringIO()):
                report.measure_single(args)

            env_info = {
                "os": "Windows",
                "cpu": "CPU",
                "rustc": "rustc 1.99",
                "llvm_cov": "cargo-llvm-cov 0.6.15",
            }
            total, crates = report.load_base_cache(cache_path, "a" * 40, env_info)
            self.assertEqual(total, metric(7, 10, 7, 10, 1, 2))
            self.assertEqual(set(crates), {"harbor"})

    def test_command_timeout_kills_process_tree_and_preserves_partial_log(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            pid_file = root / "grandchild.pid"
            log_file = root / "cmd.log"
            script = (
                "import pathlib, subprocess, sys, time; "
                "gc = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
                f"pathlib.Path({str(pid_file)!r}).write_text(str(gc.pid), encoding='utf-8'); "
                "print('BEFORE_TIMEOUT_MARKER', flush=True); "
                "time.sleep(60)"
            )
            t0 = time.monotonic()
            with contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(subprocess.TimeoutExpired) as ctx:
                    report.command([sys.executable, "-c", script], timeout=1.5, log=log_file)
            elapsed = time.monotonic() - t0
            self.assertLess(elapsed, 10.0)
            self.assertIn("BEFORE_TIMEOUT_MARKER", log_file.read_text(encoding="utf-8"))
            self.assertIn("BEFORE_TIMEOUT_MARKER", ctx.exception.output)
            gc_pid = int(pid_file.read_text(encoding="utf-8"))
            if os.name == "nt":
                probe = subprocess.run(
                    ["tasklist", "/FI", f"PID eq {gc_pid}", "/NH"],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertNotIn(str(gc_pid), probe.stdout)


class PublisherTests(unittest.TestCase):
    def test_creates_updates_and_preserves_independent_performance_comment(self):
        api = FakeGitHub()
        # Existing PR performance comment must not be treated as a coverage comment.
        api.comments.append(
            {
                "id": 50,
                "user": {"login": "github-actions[bot]", "type": "Bot"},
                "body": "<!-- harbor-performance:v1 run=91 number=5 attempt=1 -->\nperf",
            }
        )
        api.publish()
        self.assertEqual(len(api.writes), 1)
        self.assertEqual(api.writes[0][1], "POST")
        self.assertIn("<!-- harbor-coverage:v1 run=91 number=5 attempt=1 -->", api.comments[1]["body"])
        self.assertEqual(api.comments[0]["body"], "<!-- harbor-performance:v1 run=91 number=5 attempt=1 -->\nperf")

        api.run["run_attempt"] = 2
        api.data["attempt"] = 2
        api.publish(attempt=2)
        self.assertEqual(api.writes[1][1], "PATCH")
        self.assertIn("<!-- harbor-coverage:v1 run=91 number=5 attempt=2 -->", api.comments[1]["body"])

    def test_rejects_stale_runs_attempts_and_pr_head_advances(self):
        api = FakeGitHub()
        api.comments.append(
            {
                "id": 100,
                "user": {"login": "github-actions[bot]", "type": "Bot"},
                "body": "<!-- harbor-coverage:v1 run=92 number=6 attempt=1 -->\nnewer",
            }
        )
        api.publish()
        self.assertEqual(api.writes, [])

        api = FakeGitHub()
        api.advance_on_read = 2
        api.publish()
        self.assertEqual(api.writes, [])

        api = FakeGitHub()
        api.run["pull_requests"] = []
        api.publish()
        self.assertEqual(len(api.writes), 1)

    def test_missing_or_invalid_artifact_publishes_unavailable_notice(self):
        for mutator in (
            lambda api: setattr(api, "no_artifact", True),
            lambda api: setattr(api, "raw", b"not a zip"),
            lambda api: setattr(api, "raw", archive({"bad": True})),
        ):
            api = FakeGitHub()
            mutator(api)
            api.publish()
            self.assertEqual(len(api.writes), 1)
            self.assertIn("Coverage data unavailable", api.comments[0]["body"])

    def test_redirect_blocks_http_and_strips_auth_cross_host(self):
        handler = publisher.SafeRedirect()
        req = urllib.request.Request(
            "https://api.github.com/repos/o/r/actions/artifacts/1/zip",
            headers={"Authorization": "Bearer secret"},
        )
        redirected = handler.redirect_request(
            req, io.BytesIO(), 302, "Found", {}, "https://objects.githubusercontent.com/blob"
        )
        self.assertNotIn("Authorization", redirected.headers)
        with self.assertRaises(ValueError):
            handler.redirect_request(
                req, io.BytesIO(), 302, "Found", {}, "http://insecure.example/blob"
            )

    def make_fork_api(self):
        api = FakeGitHub()
        api.run["pull_requests"] = []
        api.run["head_branch"] = "feat/fork-branch"
        api.run["head_repository"] = {
            "id": 42,
            "full_name": "contributor/harbor",
            "owner": {"login": "contributor"},
        }
        api.pr["head"] = {
            "sha": "2" * 40,
            "ref": "feat/fork-branch",
            "repo": {"id": 42, "full_name": "contributor/harbor"},
        }
        api.commit_pulls = []
        api.open_pulls = [copy.deepcopy(api.pr)]
        return api

    def test_fork_pr_fallback_resolves_open_pr_for_empty_404_and_422_commit_lookup(self):
        expected = "/pulls?" + urllib.parse.urlencode(
            {"state": "open", "head": "contributor:feat/fork-branch"}
        )
        for label, commit_pulls, no_artifact, expected_text in (
            ("empty_with_artifact", [], False, "Test coverage changes (advisory)"),
            ("empty_without_artifact", [], True, "Coverage data unavailable"),
            (
                "http_404",
                urllib.error.HTTPError("https://api.github.com", 404, "Not Found", {}, None),
                False,
                "Test coverage changes (advisory)",
            ),
            (
                "http_422",
                urllib.error.HTTPError("https://api.github.com", 422, "Unprocessable", {}, None),
                False,
                "Test coverage changes (advisory)",
            ),
            (
                "closed_commit_pr",
                [{"number": 6, "state": "closed"}],
                False,
                "Test coverage changes (advisory)",
            ),
        ):
            with self.subTest(label=label):
                api = self.make_fork_api()
                api.commit_pulls = commit_pulls
                api.no_artifact = no_artifact
                api.publish()
                self.assertEqual(len(api.writes), 1)
                self.assertEqual(api.writes[0][1], "POST")
                self.assertIn(expected_text, api.writes[0][2]["body"])
                self.assertIn(expected, api.seen_pages)

        api = self.make_fork_api()
        api.run["head_repository"] = {"id": 42, "full_name": "contributor/harbor"}
        api.publish()
        self.assertEqual(len(api.writes), 1)
        self.assertIn(expected, api.seen_pages)

    def test_fork_pr_fallback_rejects_mismatched_metadata_and_reraises_500(self):
        for case in ("repo_id", "head_sha", "head_ref", "base_repo", "no_head_repo", "no_head_branch"):
            with self.subTest(case=case):
                api = self.make_fork_api()
                if case == "repo_id":
                    api.open_pulls[0]["head"]["repo"]["id"] = 999
                elif case == "head_sha":
                    api.open_pulls[0]["head"]["sha"] = "5" * 40
                    api.open_pulls[0]["merge_commit_sha"] = "6" * 40
                elif case == "head_ref":
                    api.open_pulls[0]["head"]["ref"] = "other-branch"
                elif case == "base_repo":
                    api.open_pulls[0]["base"]["repo"]["full_name"] = "other/harbor"
                elif case == "no_head_repo":
                    api.run.pop("head_repository")
                elif case == "no_head_branch":
                    api.run.pop("head_branch")
                api.publish()
                self.assertEqual(api.writes, [])

        api = self.make_fork_api()
        api.commit_pulls = urllib.error.HTTPError(
            "https://api.github.com", 500, "Server Error", {}, None
        )
        with self.assertRaises(urllib.error.HTTPError):
            api.publish()
        self.assertEqual(api.writes, [])

    def test_github_request_retries_transient_5xx_for_idempotent_methods(self):
        env = {"GITHUB_REPOSITORY": "owner/repo", "GITHUB_TOKEN": "tok"}
        with mock.patch.dict(os.environ, env, clear=False), mock.patch.object(
            publisher.time, "sleep"
        ) as sleep:
            client = publisher.GitHub()

            class FakeResponse:
                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return False

                def read(self, *args):
                    return b'{"ok": true}'

            err_503 = urllib.error.HTTPError(
                "https://api.github.com", 503, "Service Unavailable", {}, None
            )
            with mock.patch.object(
                client.opener, "open", side_effect=[err_503, err_503, FakeResponse()]
            ) as mocked:
                self.assertEqual(client.request("/pulls/1"), {"ok": True})
                self.assertEqual(mocked.call_count, 3)
                self.assertEqual([c.args[0] for c in sleep.call_args_list], [1, 2])

            sleep.reset_mock()
            with mock.patch.object(
                client.opener, "open", side_effect=[err_503, FakeResponse()]
            ) as mocked:
                self.assertEqual(
                    client.request("/issues/comments/1", method="PATCH", data={"body": "hi"}),
                    {"ok": True},
                )
                self.assertEqual(mocked.call_count, 2)
                self.assertEqual([c.args[0] for c in sleep.call_args_list], [1])

            sleep.reset_mock()
            err_404 = urllib.error.HTTPError("https://api.github.com", 404, "Not Found", {}, None)
            with mock.patch.object(client.opener, "open", side_effect=err_404) as mocked:
                with self.assertRaises(urllib.error.HTTPError):
                    client.request("/pulls/1")
                self.assertEqual(mocked.call_count, 1)
                sleep.assert_not_called()

            err_post_503 = urllib.error.HTTPError(
                "https://api.github.com", 503, "Service Unavailable", {}, None
            )
            with mock.patch.object(client.opener, "open", side_effect=err_post_503) as mocked:
                with self.assertRaises(urllib.error.HTTPError):
                    client.request("/issues/1/comments", method="POST", data={"body": "hi"})
                self.assertEqual(mocked.call_count, 1)
                sleep.assert_not_called()


if __name__ == "__main__":
    unittest.main()
