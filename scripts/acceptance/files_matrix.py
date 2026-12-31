#!/usr/bin/env python3
"""Run bounded Linux file-boundary acceptance scenarios and save evidence."""

from dataclasses import dataclass
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import uuid


ROOT = Path(__file__).resolve().parents[2]
DEFAULT_TIMEOUT_SECONDS = 300
EXIT_UNVERIFIED = 2
EXIT_FAILED = 1
ENVIRONMENT_EXIT = 77

IDENTITY_PROBE = """import os, pathlib, sys
probe = pathlib.Path(sys.argv[1]) / 'ordinary-user-probe'
probe.write_text('temporary', encoding='utf-8')
probe.unlink()
print(f'euid={os.geteuid()} temporary_write=ok')
"""

READ_ONLY_PROBE = """import os, pathlib, sys
directory = pathlib.Path(sys.argv[1]) / 'read-only'
directory.mkdir()
directory.chmod(0o555)
try:
    try:
        (directory / 'probe').write_text('must be denied', encoding='utf-8')
    except PermissionError:
        print('mode_bits_denied_write=ok')
    else:
        print('mode_bits_denied_write=unsupported')
        raise SystemExit(77)
finally:
    directory.chmod(0o755)
"""


@dataclass(frozen=True)
class Scenario:
    name: str
    description: str
    command: list[str]
    kind: str = "command"
    expected_test: str | None = None


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def default_report_path(root=ROOT):
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    suffix = uuid.uuid4().hex[:8]
    return root / ".artifacts" / "task-loop" / "V03" / f"files-matrix-{stamp}-{suffix}.json"


def within(path, parent):
    try:
        path.relative_to(parent)
        return True
    except ValueError:
        return False


def report_location(root, value):
    path = Path(value)
    if not path.is_absolute():
        path = root / path
    path = path.resolve()
    artifact_root = (root / ".artifacts").resolve()
    if not within(path, artifact_root):
        raise ValueError(f"report path must stay under {artifact_root}")
    return path


def build_scenarios(root, python, cargo, target_dir, probe_dir):
    cargo = cargo or "cargo"
    manifest = str((root / "Cargo.toml").resolve())

    def rust_test(name, test_name, description, target="files"):
        return Scenario(
            name,
            description,
            [
                cargo,
                "test",
                "--offline",
                "--locked",
                "--manifest-path",
                manifest,
                "--target-dir",
                str(target_dir),
                "--test",
                target,
                test_name,
                "--",
                "--exact",
            ],
            expected_test=test_name,
        )

    return [
        Scenario(
            "ordinary-user-context",
            "Confirm the matrix runs as an unprivileged user and can use its temporary directory.",
            [python, "-c", IDENTITY_PROBE, str(probe_dir)],
            "preflight",
        ),
        Scenario(
            "read-only-directory",
            "Confirm a mode-0555 temporary directory rejects writes for this user.",
            [python, "-c", READ_ONLY_PROBE, str(probe_dir)],
            "preflight",
        ),
        Scenario(
            "cargo-toolchain",
            "Confirm the installed Cargo toolchain is ready without installing one.",
            [cargo, "--version"],
            "preflight",
        ),
        Scenario(
            "rustc-toolchain",
            "Confirm the installed Rust compiler toolchain is ready without installing one.",
            ["rustc", "--version"],
            "preflight",
        ),
        rust_test(
            "cross-directory-move",
            "files_complete_workflow_and_audit_without_contents",
            "Move a file from a nested temporary directory to its parent through FileService.",
        ),
        rust_test(
            "symlink-and-hardlink-boundaries",
            "path_escapes_symlinks_both_move_ends_and_protected_names_are_denied",
            "Reject symlink traversal and a hard link to a file outside the authorized root.",
        ),
        rust_test(
            "symlink-replacement-race",
            "swapping_parent_to_outside_symlink_never_reads_outside",
            "Race a temporary parent directory against an outside symlink during reads.",
        ),
        rust_test(
            "interrupted-upload-cleanup",
            "file_api_upload_download_rejects_large_and_cleans_failed_stream",
            "Interrupt a streamed upload and verify its partial file is removed.",
        ),
        rust_test(
            "read-only-authorized-root",
            "readonly_root_allows_reads_and_rejects_http_writes_without_artifacts",
            "Read an authorized root with ordinary-user permissions and reject HTTP writes without changing files.",
            target="files_permissions",
        ),
    ]


def _stop_process_tree(process):
    if os.name == "posix":
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            output, _ = process.communicate(timeout=1)
        except subprocess.TimeoutExpired:
            output = ""
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    else:
        process.kill()
        output, _ = process.communicate()
    if process.poll() is None:
        extra, _ = process.communicate()
        output = (output or "") + (extra or "")
    return output or ""


def execute_command(command, cwd, timeout_seconds, log_path):
    started = time.monotonic()
    log_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        process = subprocess.Popen(
            command,
            cwd=cwd,
            env={**os.environ, "RUSTUP_AUTO_INSTALL": "0"},
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            start_new_session=(os.name == "posix"),
        )
    except OSError as error:
        output = f"could not start command: {error}\n"
        log_path.write_text(output, encoding="utf-8")
        return {
            "exit_code": 127,
            "timed_out": False,
            "elapsed_seconds": round(time.monotonic() - started, 3),
            "output": output,
        }

    timed_out = False
    try:
        output, _ = process.communicate(timeout=timeout_seconds)
        exit_code = process.returncode
    except subprocess.TimeoutExpired as timeout_error:
        timed_out = True
        output = _stop_process_tree(process)
        if not output:
            output = timeout_error.output or ""
        if isinstance(output, bytes):
            output = output.decode("utf-8", errors="replace")
        output += "\ncommand timed out; process group was terminated\n"
        exit_code = 124
    log_path.write_text(output or "", encoding="utf-8")
    return {
        "exit_code": exit_code,
        "timed_out": timed_out,
        "elapsed_seconds": round(time.monotonic() - started, 3),
        "output": output or "",
    }


def write_report(path, report):
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
    temporary.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(temporary, path)


def verify_rust_test_output(output, expected_test):
    summaries = re.findall(
        r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
        r"(\d+) measured; (\d+) filtered out(?:;.*)?$",
        output,
        re.MULTILINE,
    )
    expected_line = re.search(
        rf"^test {re.escape(expected_test)} \.\.\. ok$", output, re.MULTILINE
    )
    if len(summaries) != 1:
        return False, "expected exactly one Rust test result summary", None
    counts = tuple(int(value) for value in summaries[0])
    if counts[:4] != (1, 0, 0, 0):
        return False, f"Rust test summary must show one pass and no failures, ignored or measured tests: {counts}", counts
    if not expected_line:
        return False, f"expected Rust test {expected_test!r} did not report ok", counts
    return True, None, counts


def run_matrix(
    root=ROOT,
    report_path=None,
    timeout_seconds=DEFAULT_TIMEOUT_SECONDS,
    *,
    system=None,
    machine=None,
    effective_uid=None,
    which=shutil.which,
    scenario_factory=build_scenarios,
):
    root = Path(root).resolve()
    if timeout_seconds <= 0:
        raise ValueError("timeout must be positive")
    report_path = report_location(root, report_path or default_report_path(root))
    system = system or platform.system()
    machine = machine or platform.machine()
    if effective_uid is None:
        effective_uid = os.geteuid() if hasattr(os, "geteuid") else None
    cargo = which("cargo")
    rustc = which("rustc")
    report = {
        "schema_version": 1,
        "created_at": utc_now(),
        "platform": {"system": system, "machine": machine, "effective_uid": effective_uid},
        "outcome": "unverified",
        "report": str(report_path),
        "timeout_seconds_per_scenario": timeout_seconds,
        "preflight": {"missing_tools": [], "reason": None},
        "scenarios": [],
        "cleanup": {"temporary_workdir_removed": None, "service_processes_started": 0},
    }

    with tempfile.TemporaryDirectory(prefix="bot-vm-ops-files-matrix-") as raw_workdir:
        workdir = Path(raw_workdir)
        target_dir = workdir / "cargo-target"
        probe_dir = workdir / "probes"
        probe_dir.mkdir()
        scenarios = scenario_factory(root, sys.executable, cargo, target_dir, probe_dir)
        report["scenarios"] = [
            {
                "name": item.name,
                "description": item.description,
                "command": item.command,
                "expected_test": item.expected_test,
                "platform": system,
                "result": "unverified",
                "report": str(report_path),
                "log": None,
                "exit_code": None,
                "reason": None,
                "elapsed_seconds": None,
            }
            for item in scenarios
        ]

        unavailable_reason = None
        if system != "Linux":
            unavailable_reason = f"native Linux execution required; current platform is {system}"
        elif effective_uid is None:
            unavailable_reason = "cannot determine effective user ID"
        elif effective_uid == 0:
            unavailable_reason = "matrix requires an ordinary unprivileged user; effective UID is 0"
        elif not (root / "Cargo.toml").is_file():
            unavailable_reason = "project Cargo.toml is missing"
        else:
            report["preflight"]["missing_tools"] = [name for name, path in (("cargo", cargo), ("rustc", rustc)) if not path]
            if report["preflight"]["missing_tools"]:
                unavailable_reason = "required Rust tools are unavailable: " + ", ".join(report["preflight"]["missing_tools"])

        if unavailable_reason:
            report["preflight"]["reason"] = unavailable_reason
            for item in report["scenarios"]:
                item["reason"] = unavailable_reason
        else:
            logs_dir = report_path.with_suffix(".logs")
            preflight_succeeded = True
            for scenario, record in zip(scenarios, report["scenarios"]):
                if scenario.kind == "command" and not preflight_succeeded:
                    record["reason"] = "preflight permissions were not established"
                    continue
                log_path = logs_dir / f"{scenario.name}.log"
                record["log"] = str(log_path)
                result = execute_command(scenario.command, root, timeout_seconds, log_path)
                record["exit_code"] = result["exit_code"]
                record["elapsed_seconds"] = result["elapsed_seconds"]
                if result["timed_out"]:
                    record["result"] = "fail"
                    record["reason"] = f"timed out after {timeout_seconds} seconds; process group terminated"
                elif result["exit_code"] == 0:
                    if scenario.expected_test:
                        passed, reason, counts = verify_rust_test_output(
                            result["output"], scenario.expected_test
                        )
                        record["test_execution"] = {
                            "expected_test": scenario.expected_test,
                            "passed": passed,
                            "summary_counts": counts,
                        }
                        if passed:
                            record["result"] = "pass"
                        else:
                            record["result"] = "fail"
                            record["reason"] = reason
                    else:
                        record["result"] = "pass"
                elif result["exit_code"] == ENVIRONMENT_EXIT:
                    record["result"] = "unverified"
                    record["reason"] = "filesystem permissions do not satisfy the scenario precondition"
                    if scenario.kind == "preflight":
                        preflight_succeeded = False
                elif scenario.kind == "preflight":
                    record["result"] = "unverified"
                    record["reason"] = f"preflight could not establish environment permissions (exit {result['exit_code']})"
                    preflight_succeeded = False
                else:
                    record["result"] = "fail"
                    tail = result["output"].strip().splitlines()[-1:] or ["command failed"]
                    record["reason"] = f"command exited {result['exit_code']}: {tail[0][:300]}"

        temporary_workdir = workdir

    report["cleanup"]["temporary_workdir_removed"] = not temporary_workdir.exists()

    results = [item["result"] for item in report["scenarios"]]
    if "fail" in results:
        report["outcome"] = "fail"
        exit_code = EXIT_FAILED
    elif not results or any(result != "pass" for result in results):
        report["outcome"] = "unverified"
        exit_code = EXIT_UNVERIFIED
    else:
        report["outcome"] = "pass"
        exit_code = 0
    write_report(report_path, report)
    return exit_code, report


def parser():
    import argparse

    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--report", type=Path, help="JSON report path under the repository .artifacts directory")
    result.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_SECONDS, help="per-scenario timeout in seconds")
    result.add_argument("--root", type=Path, default=ROOT, help=argparse.SUPPRESS)
    return result


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        exit_code, report = run_matrix(args.root, args.report, args.timeout)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"files matrix could not complete: {error}", file=sys.stderr)
        return EXIT_FAILED
    print(json.dumps({"outcome": report["outcome"], "report": report["report"]}, ensure_ascii=False))
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
