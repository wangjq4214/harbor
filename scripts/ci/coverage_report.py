"""Measure default-workspace base vs candidate test coverage and render an advisory report."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import threading


SCHEMA = 1
BASE_CACHE_SCHEMA = 1
ERRORS = {"build failed", "measurement failed", "invalid measurement", "not measured"}
CRATE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,63}$")
ENV_KEY_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
MAX_CRATES = 64
MAX_COUNT = 10_000_000
METRIC_KEYS = (
    "lines_covered",
    "lines_count",
    "regions_covered",
    "regions_count",
    "functions_covered",
    "functions_count",
)


def empty_metric():
    return {key: 0 for key in METRIC_KEYS}


def validate_metric(metric):
    if not isinstance(metric, dict) or set(metric) != set(METRIC_KEYS):
        raise ValueError("invalid metric keys")
    for value in metric.values():
        if type(value) is not int or not 0 <= value <= MAX_COUNT:
            raise ValueError("invalid metric value")
    for kind in ("lines", "regions", "functions"):
        if metric[f"{kind}_covered"] > metric[f"{kind}_count"]:
            raise ValueError(f"invalid {kind} ratio")


def validate_report(report):
    """Validate bounded, untrusted JSON transport before trusted comment rendering."""
    if not isinstance(report, dict) or type(report.get("schema")) is not int or report["schema"] != SCHEMA:
        raise ValueError("invalid report schema")
    for key in ("pr", "run_id", "run_number", "attempt"):
        if type(report.get(key)) is not int or report[key] <= 0:
            raise ValueError(f"invalid {key}")
    for key in ("base_sha", "head_sha", "merge_sha"):
        value = report.get(key)
        if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{40}", value):
            raise ValueError(f"invalid {key}")
    environment = report.get("environment")
    if not isinstance(environment, dict) or set(environment) != {"os", "cpu", "rustc", "llvm_cov"}:
        raise ValueError("invalid environment")
    if any(not isinstance(value, str) or not 1 <= len(value) <= 300 for value in environment.values()):
        raise ValueError("invalid environment text")
    revisions = report.get("revisions")
    if not isinstance(revisions, dict) or set(revisions) != {"base", "candidate"}:
        raise ValueError("invalid revisions")
    for label, entry in revisions.items():
        if not isinstance(entry, dict) or set(entry) != {"error", "total", "crates"}:
            raise ValueError(f"invalid revision {label}")
        error = entry["error"]
        total = entry["total"]
        crates = entry["crates"]
        if error is not None:
            if not isinstance(error, str) or error not in ERRORS:
                raise ValueError("invalid revision error")
            if total is not None or crates != {}:
                raise ValueError("failed revision must not masquerade as complete")
            continue
        validate_metric(total)
        if not isinstance(crates, dict) or not 1 <= len(crates) <= MAX_CRATES:
            raise ValueError("invalid crates map")
        for crate_name, crate_metric in crates.items():
            if not isinstance(crate_name, str) or not CRATE_NAME_RE.fullmatch(crate_name):
                raise ValueError("invalid crate name")
            validate_metric(crate_metric)
    return report


def escaped(value):
    """Strip characters that could inject mentions, links, HTML, or Markdown tables."""
    return re.sub(r"[^a-zA-Z0-9 ._()+:/=,-]", "?", value)[:300]


def _normalize_path(path_text):
    return os.path.normcase(path_text).replace("\\", "/")


def classify_workspace_crate(filename, root_dir):
    """Map a workspace source file path to its crate name, or None if outside scope."""
    if not isinstance(filename, str) or not filename:
        return None
    normalized = _normalize_path(filename)
    root_norm = _normalize_path(os.path.abspath(str(root_dir))).rstrip("/")
    if normalized.startswith(root_norm + "/"):
        rel = normalized[len(root_norm) + 1 :]
    elif not os.path.isabs(filename) and not normalized.startswith("/"):
        rel = normalized.lstrip("./")
    else:
        return None

    parts = [part for part in rel.split("/") if part]
    if len(parts) >= 2 and parts[0] == "src":
        return "harbor"
    if (
        len(parts) >= 4
        and parts[0] == "crates"
        and parts[2] == "src"
        and CRATE_NAME_RE.fullmatch(parts[1])
    ):
        return parts[1]
    return None


def _extract_pair(summary, kind):
    section = summary.get(kind)
    if not isinstance(section, dict):
        raise ValueError(f"missing {kind} summary")
    covered = section.get("covered")
    count = section.get("count")
    if type(covered) is not int or type(count) is not int or not 0 <= covered <= count <= MAX_COUNT:
        raise ValueError(f"invalid {kind} counts")
    return covered, count


def parse_llvm_cov_json(raw_json, root_dir):
    """Parse `cargo llvm-cov report --json` into bounded workspace total and per-crate counts."""
    payload = json.loads(raw_json)
    if not isinstance(payload, dict) or not isinstance(payload.get("data"), list) or len(payload["data"]) != 1:
        raise ValueError("invalid llvm-cov export payload")
    files = payload["data"][0].get("files")
    if not isinstance(files, list):
        raise ValueError("missing llvm-cov files list")

    crates = {}
    total = empty_metric()
    for file_entry in files:
        if not isinstance(file_entry, dict):
            raise ValueError("invalid llvm-cov file entry")
        crate_name = classify_workspace_crate(file_entry.get("filename"), root_dir)
        if crate_name is None:
            continue
        summary = file_entry.get("summary")
        if not isinstance(summary, dict):
            raise ValueError("missing file summary")
        bucket = crates.setdefault(crate_name, empty_metric())
        for kind in ("lines", "regions", "functions"):
            covered, count = _extract_pair(summary, kind)
            bucket[f"{kind}_covered"] += covered
            bucket[f"{kind}_count"] += count
            total[f"{kind}_covered"] += covered
            total[f"{kind}_count"] += count

    if not crates or len(crates) > MAX_CRATES or total["lines_count"] == 0:
        raise ValueError("incomplete workspace coverage data")
    validate_metric(total)
    for metric in crates.values():
        validate_metric(metric)
    return total, crates


def pct(covered, count):
    if count == 0:
        return None
    return (covered / count) * 100.0


def fmt_pct(covered, count):
    ratio = pct(covered, count)
    if ratio is None:
        return "—"
    return f"{ratio:.2f}% ({covered}/{count})"


def fmt_pct_short(covered, count):
    ratio = pct(covered, count)
    if ratio is None:
        return "—"
    return f"{ratio:.2f}%"


def fmt_delta(base_metric, cand_metric, kind):
    before = pct(base_metric[f"{kind}_covered"], base_metric[f"{kind}_count"])
    after = pct(cand_metric[f"{kind}_covered"], cand_metric[f"{kind}_count"])
    if before is None or after is None:
        return "—"
    return f"{after - before:+.2f} pp"


def render_report(report):
    validate_report(report)
    lines = [
        "## Test coverage changes (advisory)",
        "",
        "**Informational only — coverage changes do not block merging or affect quality.**",
        "",
        f"Base: `{report['base_sha']}` · PR head: `{report['head_sha']}`",
        f"Measured candidate merge: `{report['merge_sha']}`",
        "",
    ]

    base = report["revisions"]["base"]
    cand = report["revisions"]["candidate"]
    if base["error"] or cand["error"]:
        lines += [
            "| Revision | Status |",
            "| --- | --- |",
            f"| Base | {base['error'] or 'measured'} |",
            f"| Candidate | {cand['error'] or 'measured'} |",
            "",
            "**Coverage comparison unavailable.** One or both revisions failed to complete coverage measurement.",
        ]
    else:
        bt, ct = base["total"], cand["total"]
        lines += [
            "| Scope | Base | Candidate | Delta |",
            "| --- | ---: | ---: | ---: |",
            f"| Workspace lines | {fmt_pct(bt['lines_covered'], bt['lines_count'])} | "
            f"{fmt_pct(ct['lines_covered'], ct['lines_count'])} | {fmt_delta(bt, ct, 'lines')} |",
            f"| Workspace regions | {fmt_pct(bt['regions_covered'], bt['regions_count'])} | "
            f"{fmt_pct(ct['regions_covered'], ct['regions_count'])} | {fmt_delta(bt, ct, 'regions')} |",
            f"| Workspace functions | {fmt_pct(bt['functions_covered'], bt['functions_count'])} | "
            f"{fmt_pct(ct['functions_covered'], ct['functions_count'])} | {fmt_delta(bt, ct, 'functions')} |",
            "",
            "<details><summary>Per-crate line, region, and function coverage</summary>",
            "",
            "| Crate | Base lines | Candidate lines | Line delta | Candidate regions | Candidate functions |",
            "| --- | ---: | ---: | ---: | ---: | ---: |",
        ]
        all_crates = sorted(set(base["crates"]) | set(cand["crates"]))
        for name in all_crates:
            bm = base["crates"].get(name)
            cm = cand["crates"].get(name)
            base_lines = fmt_pct_short(bm["lines_covered"], bm["lines_count"]) if bm else "—"
            cand_lines = fmt_pct_short(cm["lines_covered"], cm["lines_count"]) if cm else "—"
            delta_lines = fmt_delta(bm, cm, "lines") if (bm and cm) else "—"
            cand_regions = fmt_pct_short(cm["regions_covered"], cm["regions_count"]) if cm else "—"
            cand_funcs = fmt_pct_short(cm["functions_covered"], cm["functions_count"]) if cm else "—"
            lines.append(
                f"| `{name}` | {base_lines} | {cand_lines} | {delta_lines} | {cand_regions} | {cand_funcs} |"
            )
        lines += ["", "</details>"]

    environment = report["environment"]
    lines += [
        "",
        "Measured scope: default `--workspace` test suite on Windows (`scripts/dev/test_cargo.ps1`). No pass/fail threshold is applied.",
        "**Not measured:** `#[ignore]` `gpu::`, `pty::`, `native::`, and `perf::` suites.",
        "",
        f"OS: {escaped(environment['os'])}; CPU: {escaped(environment['cpu'])}; "
        f"Rust: {escaped(environment['rustc'])}; Tool: {escaped(environment['llvm_cov'])}.",
    ]
    return "\n".join(lines) + "\n"


def _terminate_process_tree(proc):
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
            capture_output=True,
            check=False,
            timeout=30,
        )
    if proc.poll() is None:
        proc.kill()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass


def _drain_stream(stream, chunks):
    if stream is None:
        return
    try:
        for chunk in iter(lambda: stream.read(4096), ""):
            chunks.append(chunk)
    except (OSError, ValueError):
        pass


def command(args, *, cwd=None, env=None, timeout=1800, log=None):
    merged_env = None if env is None else {**os.environ, **env}
    proc = subprocess.Popen(
        args,
        cwd=cwd,
        env=merged_env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    out_chunks = []
    err_chunks = []
    out_thread = threading.Thread(
        target=_drain_stream, args=(proc.stdout, out_chunks), daemon=True
    )
    err_thread = threading.Thread(
        target=_drain_stream, args=(proc.stderr, err_chunks), daemon=True
    )
    out_thread.start()
    err_thread.start()

    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        _terminate_process_tree(proc)
        out_thread.join(timeout=5)
        err_thread.join(timeout=5)
        for stream in (proc.stdout, proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        partial_out = "".join(out_chunks)
        partial_err = "".join(err_chunks)
        if log:
            log.write_text(partial_out + partial_err, encoding="utf-8")
        print(
            f"Command timed out after {timeout}s: {(partial_out + partial_err)[-8000:]!r}",
            file=sys.stderr,
        )
        raise subprocess.TimeoutExpired(
            args, timeout, output=partial_out, stderr=partial_err
        )

    out_thread.join(timeout=15)
    err_thread.join(timeout=15)
    for stream in (proc.stdout, proc.stderr):
        if stream is not None:
            try:
                stream.close()
            except OSError:
                pass
    stdout = "".join(out_chunks)
    stderr = "".join(err_chunks)
    if log:
        log.write_text(stdout + stderr, encoding="utf-8")
    if proc.returncode:
        print(f"Command diagnostic: {(stdout + stderr)[-8000:]!r}", file=sys.stderr)
        raise RuntimeError(f"command exited {proc.returncode}; see {log}")
    return stdout


def parse_llvm_cov_env(raw_env):
    """Parse `cargo llvm-cov show-env` KEY=VALUE lines into an environment mapping."""
    if not isinstance(raw_env, str):
        raise ValueError("invalid cargo llvm-cov show-env output")
    parsed = {}
    for line in raw_env.splitlines():
        if not line.strip():
            continue
        if "=" not in line:
            raise ValueError("invalid cargo llvm-cov show-env output")
        key, value = line.split("=", 1)
        if not ENV_KEY_RE.fullmatch(key):
            raise ValueError("invalid cargo llvm-cov show-env output")
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ('"', "'"):
            value = value[1:-1]
        parsed[key] = value
    if not parsed.get("LLVM_PROFILE_FILE"):
        raise ValueError("invalid cargo llvm-cov show-env output")
    return parsed


def measure_revision(root, out, label):
    build_dir = out / "build"
    build_dir.mkdir(parents=True, exist_ok=True)
    target_env = {"CARGO_TARGET_DIR": str(build_dir)}
    command(
        ["cargo", "llvm-cov", "clean", "--workspace"],
        cwd=root,
        env=target_env,
        log=out / f"clean-{label}.log",
    )
    command(
        ["cargo", "clean", "--locked", "--workspace"],
        cwd=root,
        env=target_env,
        log=out / f"clean-artifacts-{label}.log",
    )
    env_text = command(
        ["cargo", "llvm-cov", "show-env"],
        cwd=root,
        env=target_env,
        log=out / f"show-env-{label}.log",
    )
    llvm_env = parse_llvm_cov_env(env_text)
    run_env = {**target_env, **llvm_env}

    test_script = root / "scripts" / "dev" / "test_cargo.ps1"
    command(
        ["pwsh", "-NoLogo", "-NoProfile", "-File", str(test_script), "--locked", "--workspace"],
        cwd=root,
        env=run_env,
        timeout=2400,
        log=out / f"test-{label}.log",
    )
    cov_json = command(
        ["cargo", "llvm-cov", "report", "--json", "--workspace"],
        cwd=root,
        env=run_env,
        log=out / f"report-{label}.log",
    )
    return parse_llvm_cov_json(cov_json, root)


def validate_base_cache(data, expected_sha, expected_env):
    """Validate a cached base-revision coverage snapshot before skipping live measurement."""
    if not isinstance(data, dict) or type(data.get("schema")) is not int or data["schema"] != BASE_CACHE_SCHEMA:
        raise ValueError("invalid base cache schema")
    sha = data.get("sha")
    if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{40}", sha) or sha != expected_sha:
        raise ValueError("base cache SHA mismatch")
    environment = data.get("environment")
    if not isinstance(environment, dict) or set(environment) != {"os", "cpu", "rustc", "llvm_cov"}:
        raise ValueError("invalid base cache environment")
    if any(not isinstance(value, str) or not 1 <= len(value) <= 300 for value in environment.values()):
        raise ValueError("invalid base cache environment text")
    for key in ("rustc", "llvm_cov"):
        if environment[key] != expected_env[key]:
            raise ValueError(f"base cache {key} mismatch")
    total = data.get("total")
    validate_metric(total)
    crates = data.get("crates")
    if not isinstance(crates, dict) or not 1 <= len(crates) <= MAX_CRATES:
        raise ValueError("invalid base cache crates map")
    for crate_name, crate_metric in crates.items():
        if not isinstance(crate_name, str) or not CRATE_NAME_RE.fullmatch(crate_name):
            raise ValueError("invalid base cache crate name")
        validate_metric(crate_metric)
    return total, crates


def load_base_cache(path, expected_sha, expected_env):
    raw = path.read_text(encoding="utf-8")
    if len(raw.encode("utf-8")) > 256 * 1024:
        raise ValueError("base cache too large")
    return validate_base_cache(json.loads(raw), expected_sha, expected_env)


def save_base_cache(path, sha, environment, total, crates):
    payload = {
        "schema": BASE_CACHE_SCHEMA,
        "sha": sha,
        "environment": dict(environment),
        "total": total,
        "crates": crates,
    }
    validate_base_cache(payload, sha, environment)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(json.dumps(payload, allow_nan=False), encoding="utf-8")
    temporary.replace(path)


def collect_environment():
    return {
        "os": platform.platform(),
        "cpu": os.environ.get("PROCESSOR_IDENTIFIER", platform.machine()),
        "rustc": command(["rustc", "--version"]).strip(),
        "llvm_cov": command(["cargo", "llvm-cov", "--version"]).strip(),
    }


def measure_single(args):
    root = args.measure_single.resolve()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    sha = command(["git", "rev-parse", "HEAD"], cwd=root).strip()
    if expected := os.environ.get("GITHUB_SHA"):
        if sha != expected:
            raise ValueError("checkout does not match GITHUB_SHA")
    environment = collect_environment()
    total, crates = measure_revision(root, out, "base")
    cache_path = args.write_base_cache.resolve() if args.write_base_cache else (out / "base-cache.json")
    save_base_cache(cache_path, sha, environment, total, crates)
    print(
        f"Cached base coverage for {sha}: "
        f"lines={fmt_pct(total['lines_covered'], total['lines_count'])}, "
        f"regions={fmt_pct(total['regions_covered'], total['regions_count'])}, "
        f"functions={fmt_pct(total['functions_covered'], total['functions_count'])}."
    )


def measure(args):
    event = json.loads(args.event.read_text(encoding="utf-8"))
    pr = event["pull_request"]
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    report = {
        "schema": SCHEMA,
        "pr": event["number"],
        "run_id": int(os.environ["GITHUB_RUN_ID"]),
        "run_number": int(os.environ["GITHUB_RUN_NUMBER"]),
        "attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
        "base_sha": pr["base"]["sha"],
        "head_sha": pr["head"]["sha"],
        "merge_sha": os.environ["GITHUB_SHA"],
        "environment": collect_environment(),
        "revisions": {
            label: {"error": "not measured", "total": None, "crates": {}}
            for label in ("base", "candidate")
        },
    }

    def save():
        snapshot = json.loads(json.dumps(report, allow_nan=False))
        for entry in snapshot["revisions"].values():
            if entry["error"] is not None:
                entry["total"] = None
                entry["crates"] = {}
        temporary = out / "report.tmp"
        temporary.write_text(json.dumps(snapshot, allow_nan=False), encoding="utf-8")
        temporary.replace(out / "report.json")

    save()
    base_cache_path = getattr(args, "base_cache", None)
    write_base_cache_path = getattr(args, "write_base_cache", None)
    base_cached = False
    if base_cache_path and base_cache_path.is_file():
        try:
            total, crates = load_base_cache(base_cache_path, report["base_sha"], report["environment"])
            report["revisions"]["base"] = {"error": None, "total": total, "crates": crates}
            base_cached = True
            print(f"Reusing cached base coverage for {report['base_sha']}.", file=sys.stderr)
            save()
        except (OSError, ValueError, TypeError, json.JSONDecodeError) as error:
            print(f"Ignoring unusable base coverage cache: {error}", file=sys.stderr)

    revisions_to_measure = [("candidate", args.candidate.resolve())]
    if not base_cached:
        if args.base is None:
            print("base coverage cache missed and --base checkout was not provided", file=sys.stderr)
            report["revisions"]["base"] = {"error": "measurement failed", "total": None, "crates": {}}
            save()
        else:
            revisions_to_measure.insert(0, ("base", args.base.resolve()))

    for label, root in revisions_to_measure:
        try:
            sha = command(["git", "rev-parse", "HEAD"], cwd=root).strip()
            expected_sha = report["base_sha" if label == "base" else "merge_sha"]
            if sha != expected_sha:
                raise ValueError("checkout does not match event SHA")
            total, crates = measure_revision(root, out, label)
            report["revisions"][label] = {"error": None, "total": total, "crates": crates}
            if label == "base" and write_base_cache_path:
                try:
                    save_base_cache(write_base_cache_path, sha, report["environment"], total, crates)
                except (OSError, ValueError) as error:
                    print(f"Failed to write base coverage cache: {error}", file=sys.stderr)
        except ValueError as error:
            print(f"{label} invalid coverage measurement: {error}", file=sys.stderr)
            report["revisions"][label] = {"error": "invalid measurement", "total": None, "crates": {}}
        except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
            print(f"{label} coverage measurement failed: {error}", file=sys.stderr)
            report["revisions"][label] = {"error": "measurement failed", "total": None, "crates": {}}
        save()

    body = render_report(report)
    print(body)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(summary).open("a", encoding="utf-8") as stream:
            stream.write(body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--measure-single", type=Path)
    parser.add_argument("--base-cache", type=Path)
    parser.add_argument("--write-base-cache", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--event", type=Path)
    args = parser.parse_args()
    if args.measure_single is not None:
        measure_single(args)
        return
    if args.candidate is None or args.event is None:
        parser.error("--candidate and --event are required unless --measure-single is used")
    if args.base is None and args.base_cache is None:
        parser.error("--base or --base-cache is required")
    measure(args)


if __name__ == "__main__":
    main()
