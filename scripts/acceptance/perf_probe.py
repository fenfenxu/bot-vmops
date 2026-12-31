#!/usr/bin/env python3
"""Sample a local Bot VM Ops service and its process under a fixed workload."""
import argparse
import csv
from datetime import datetime, timezone
import ipaddress
import io
import json
import math
import os
from pathlib import Path
import platform
import re
import signal
import stat
import subprocess
import time
import urllib.error
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[2]
MAX_DURATION_SECONDS = 24 * 60 * 60
MIN_INTERVAL_SECONDS = 0.1
MAX_INTERVAL_SECONDS = 60 * 60
DEFAULT_MAX_OUTPUT_BYTES = 64 * 1024 * 1024
MAX_OUTPUT_BYTES = 256 * 1024 * 1024
REPORT_RESERVE_BYTES = 64 * 1024
MAX_RESPONSE_BYTES = 1024 * 1024
CSV_FIELDS = (
    "sample_index", "sampled_at_utc", "elapsed_seconds", "pid",
    "process_start_time", "process_cpu_seconds", "process_cpu_ticks",
    "cpu_percent_one_core", "rss_bytes", "pss_bytes", "fd_count", "threads",
    "api_latency_ms", "history_db_bytes", "history_wal_bytes", "unavailable_json",
)


class ProbeError(RuntimeError):
    pass


class PidReuseError(ProbeError):
    pass


class OutputLimitError(ProbeError):
    pass


def validate_local_url(value):
    from urllib.parse import urlsplit

    try:
        parsed = urlsplit(value)
        host = parsed.hostname
        port = parsed.port
    except ValueError as error:
        raise ValueError("invalid service URL") from error
    if (parsed.scheme != "http" or not host or parsed.username or parsed.password
            or parsed.path not in ("", "/") or parsed.query or parsed.fragment):
        raise ValueError("service URL must be an http loopback origin")
    try:
        if not ipaddress.ip_address(host).is_loopback:
            raise ValueError("service URL must use a loopback address")
    except ValueError as error:
        raise ValueError("service URL must use a numeric loopback address") from error
    if port is not None and not 1 <= port <= 65535:
        raise ValueError("service URL port must be between 1 and 65535")
    return value.rstrip("/")


def parse_proc_stat(content):
    """Return (user+system CPU ticks, process start ticks) from /proc/PID/stat."""
    close = content.rfind(")")
    if close < 0:
        raise ValueError("malformed /proc stat")
    fields = content[close + 1:].split()
    # The tail starts at field 3 (state); utime/stime/starttime are 14/15/22.
    if len(fields) <= 19:
        raise ValueError("truncated /proc stat")
    try:
        return int(fields[11]) + int(fields[12]), int(fields[19])
    except ValueError as error:
        raise ValueError("invalid CPU or start-time field in /proc stat") from error


def parse_proc_status(content):
    values = {}
    for line in content.splitlines():
        key, separator, value = line.partition(":")
        if not separator:
            continue
        parts = value.split()
        if key == "VmRSS" and parts:
            values["rss_bytes"] = int(parts[0]) * 1024
        elif key == "Threads" and parts:
            values["threads"] = int(parts[0])
    return values


def parse_ps_cpu_seconds(value):
    """Parse ps time fields such as 01:02.30 or 2-01:02:03."""
    days_text, clock = value.strip().split("-", 1) if "-" in value else ("0", value.strip())
    parts = clock.split(":")
    if not 1 <= len(parts) <= 3:
        raise ValueError("invalid ps CPU time")
    seconds = float(parts[-1])
    if len(parts) >= 2:
        seconds += int(parts[-2]) * 60
    if len(parts) == 3:
        seconds += int(parts[-3]) * 3600
    return int(days_text) * 86400 + seconds


def _read_optional_metrics(proc_dir, unavailable):
    result = {"rss_bytes": None, "pss_bytes": None, "fd_count": None, "threads": None}
    try:
        result.update(parse_proc_status((proc_dir / "status").read_text()))
    except (OSError, ValueError) as error:
        unavailable["rss_bytes"] = f"status_unavailable:{type(error).__name__}"
        unavailable["threads"] = f"status_unavailable:{type(error).__name__}"
    for metric, path, pattern in (
        ("pss_bytes", proc_dir / "smaps_rollup", re.compile(r"^Pss:\s+(\d+)\s+kB$", re.M)),
    ):
        try:
            match = pattern.search(path.read_text())
            if not match:
                raise ValueError("Pss field not present")
            result[metric] = int(match.group(1)) * 1024
        except (OSError, ValueError) as error:
            unavailable[metric] = f"smaps_rollup_unavailable:{type(error).__name__}"
    try:
        result["fd_count"] = len(os.listdir(proc_dir / "fd"))
    except OSError as error:
        unavailable["fd_count"] = f"fd_directory_unavailable:{type(error).__name__}"
    for metric in ("rss_bytes", "threads"):
        if result[metric] is None and metric not in unavailable:
            unavailable[metric] = "field_not_present"
    return result


def process_snapshot(pid, proc_root="/proc", *, system_name=None, expected_start_time=None,
                     clock_ticks=None, ps_runner=subprocess.run):
    """Read process identity and counters. Optional metrics are null when inaccessible."""
    system_name = system_name or platform.system()
    unavailable = {}
    if system_name == "Linux":
        proc_dir = Path(proc_root) / str(pid)
        try:
            cpu_ticks, start_time = parse_proc_stat((proc_dir / "stat").read_text())
        except (OSError, ValueError) as error:
            raise ProbeError(f"cannot read process identity/counters for PID {pid}: {type(error).__name__}") from error
        if expected_start_time is not None and start_time != expected_start_time:
            raise PidReuseError(f"PID {pid} start time changed; refusing to sample a reused process")
        try:
            hz = clock_ticks if clock_ticks is not None else os.sysconf("SC_CLK_TCK")
            if hz <= 0:
                raise ValueError("invalid clock tick rate")
        except (ValueError, OSError, AttributeError) as error:
            raise ProbeError("cannot determine Linux process clock tick rate") from error
        metrics = _read_optional_metrics(proc_dir, unavailable)
        return {
            "start_time": start_time, "cpu_seconds": cpu_ticks / hz,
            "cpu_ticks": cpu_ticks, **metrics, "unavailable": unavailable,
        }
    if system_name == "Darwin":
        try:
            result = ps_runner(["ps", "-p", str(pid), "-o", "lstart=", "-o", "rss=", "-o", "time="],
                              check=True, capture_output=True, text=True, timeout=5)
            fields = result.stdout.split()
            if len(fields) < 7:
                raise ValueError("short ps output")
            start_time = " ".join(fields[:5])
            rss_bytes = int(fields[-2]) * 1024
            cpu_seconds = parse_ps_cpu_seconds(fields[-1])
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            raise ProbeError(f"cannot read process identity/counters for PID {pid}: {type(error).__name__}") from error
        if expected_start_time is not None and start_time != expected_start_time:
            raise PidReuseError(f"PID {pid} start time changed; refusing to sample a reused process")
        unavailable.update({
            "pss_bytes": "unsupported_on_darwin", "fd_count": "unsupported_on_darwin",
            "threads": "unsupported_on_darwin", "process_cpu_ticks": "unsupported_on_darwin",
        })
        return {
            "start_time": start_time, "cpu_seconds": cpu_seconds, "cpu_ticks": None,
            "rss_bytes": rss_bytes, "pss_bytes": None, "fd_count": None,
            "threads": None, "unavailable": unavailable,
        }
    raise ProbeError(f"unsupported platform for process sampling: {system_name}")


def stat_file_bytes(path):
    if path is None:
        return None, "not_configured"
    try:
        metadata = Path(path).lstat()
        if stat.S_ISLNK(metadata.st_mode):
            return None, "symlink_not_followed"
        if not stat.S_ISREG(metadata.st_mode):
            return None, "not_a_regular_file"
        return metadata.st_size, None
    except FileNotFoundError:
        return None, "missing"
    except OSError as error:
        return None, f"stat_unavailable:{type(error).__name__}"


def fetch_current(url, token, timeout=5):
    request = urllib.request.Request(
        url + "/api/system/current", headers={"Authorization": "Bearer " + token}, method="GET")
    class RejectRedirects(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, request, response, code, message, headers, new_url):
            return None

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), RejectRedirects())
    try:
        with opener.open(request, timeout=timeout) as response:
            body = response.read(MAX_RESPONSE_BYTES + 1)
    except urllib.error.HTTPError as error:
        if 300 <= error.code < 400:
            raise ProbeError(f"system API redirect refused: HTTP {error.code}") from error
        raise ProbeError(f"system API request failed: HTTP {error.code}") from error
    except (urllib.error.URLError, TimeoutError, OSError) as error:
        raise ProbeError(f"system API request failed: {type(error).__name__}") from error
    if len(body) > MAX_RESPONSE_BYTES:
        raise ProbeError("system API response exceeded 1 MiB")
    try:
        payload = json.loads(body)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ProbeError("system API returned invalid JSON") from error
    if not isinstance(payload, dict) or payload.get("schema_version") != 1 or not isinstance(payload.get("data"), dict):
        raise ProbeError("system API response schema is invalid")
    return payload


def percentile95(values):
    """Nearest-rank p95, with the rank rounded up as defined for percentile data."""
    if not values:
        return None
    ordered = sorted(values)
    rank = max(1, math.ceil(0.95 * len(ordered)))
    return ordered[rank - 1]


def _csv_line(row):
    buffer = io.StringIO(newline="")
    writer = csv.DictWriter(buffer, fieldnames=CSV_FIELDS, lineterminator="\n")
    writer.writerow(row)
    return buffer.getvalue()


def _write_report(path, report, csv_bytes, max_bytes):
    serialized = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if csv_bytes + len(serialized.encode("utf-8")) > max_bytes:
        report["outcome"] = "fail"
        report["error"] = "total output byte limit exceeded while writing report"
        report["workload"] = report.get("workload", "")[:128]
        serialized = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if csv_bytes + len(serialized.encode("utf-8")) > max_bytes:
        # Keep a bounded failure record even if a platform-specific field expands unexpectedly.
        compact = {key: report[key] for key in (
            "schema_version", "outcome", "created_at", "platform", "system", "architecture",
            "pid", "process_start_time", "duration_requested_seconds", "sample_interval_seconds",
            "max_output_bytes", "sample_count", "csv_path", "csv_bytes", "error",
        ) if key in report}
        compact["workload"] = report.get("workload", "")[:64]
        serialized = json.dumps(compact, ensure_ascii=False, indent=2) + "\n"
    if csv_bytes + len(serialized.encode("utf-8")) > max_bytes:
        raise OutputLimitError("cannot fit failure report within --max-output-bytes")
    path.write_text(serialized, encoding="utf-8")
    return len(serialized.encode("utf-8"))


def validate_options(args):
    args.url = validate_local_url(args.url)
    if args.pid <= 0:
        raise ValueError("PID must be positive")
    if (not args.workload.strip() or not args.workload.isprintable()
            or len(args.workload.encode("utf-8")) > 1024):
        raise ValueError("workload must be printable and contain 1 to 1024 UTF-8 bytes")
    if not math.isfinite(args.duration) or not 1 <= args.duration <= MAX_DURATION_SECONDS:
        raise ValueError("duration must be between 1 second and 86400 seconds")
    if not math.isfinite(args.interval) or not MIN_INTERVAL_SECONDS <= args.interval <= MAX_INTERVAL_SECONDS:
        raise ValueError("interval must be between 0.1 and 3600 seconds")
    if not 16384 <= args.max_output_bytes <= MAX_OUTPUT_BYTES:
        raise ValueError("max-output-bytes must be between 16384 and 268435456")
    if not args.token_file.is_file():
        raise ValueError("token file does not exist")


def _summary(report, first_snapshot, last_snapshot, first_elapsed, last_elapsed, latencies,
             cpu_values, interval):
    duration = max(0.0, last_elapsed - first_elapsed)
    scheduled_coverage = min(
        report["duration_requested_seconds"],
        max(0.0, last_elapsed) + min(interval, report["duration_requested_seconds"]),
    ) if last_snapshot else 0.0
    cpu = None
    if first_snapshot and last_snapshot and duration > 0 and last_snapshot["cpu_seconds"] >= first_snapshot["cpu_seconds"]:
        cpu = (last_snapshot["cpu_seconds"] - first_snapshot["cpu_seconds"]) / duration * 100
    rss_values = report.pop("_rss_values", [])
    rss_peak = max(rss_values) if rss_values else None
    report["summary"] = {
        "sampled_duration_seconds": round(duration, 3),
        "scheduled_coverage_seconds": round(scheduled_coverage, 3),
        "sample_count": report["sample_count"],
        "rss_min_bytes": min(rss_values) if rss_values else None,
        "rss_max_bytes": rss_peak,
        "cpu_average_percent_one_core": round(cpu, 4) if cpu is not None else None,
        "api_latency_p95_ms": round(percentile95(latencies), 3) if latencies else None,
        "cpu_sample_count": len(cpu_values),
    }
    report["resource_goals"] = {
        "purpose": "design targets for comparison only; not a sampler pass/fail gate",
        "manual_comparison_required": True,
        "idle_rss_lt_bytes": 30 * 1024 * 1024,
        "monitoring_rss_lt_bytes": 50 * 1024 * 1024,
        "cpu_average_lt_percent_one_core": 1.0,
    }


def run_probe(args, *, proc_root="/proc", system_name=None, clock=time.monotonic,
              sleeper=time.sleep, http_get=fetch_current, snapshotter=process_snapshot,
              wall_clock=lambda: datetime.now(timezone.utc)):
    """Run an injected-friendly sampling loop and always retain a non-pass report on failure."""
    validate_options(args)
    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8]
    output = args.output_dir / run_id
    output.mkdir(parents=True, exist_ok=False)
    csv_path = output / "samples.csv"
    report_path = output / "report.json"
    system_name = system_name or platform.system()
    report = {
        "schema_version": 1, "outcome": "fail", "created_at": wall_clock().isoformat(),
        "platform": platform.platform(), "system": system_name, "architecture": platform.machine(),
        "pid": args.pid, "process_start_time": None, "workload": args.workload,
        "service_origin": args.url, "duration_requested_seconds": args.duration,
        "sample_interval_seconds": args.interval, "max_output_bytes": args.max_output_bytes,
        "history_db": "".join(character for character in args.database.name if character.isprintable())[:255]
        if args.database else None,
        "linux_24h_sampling_completed": False, "sample_count": 0, "_rss_values": [],
    }
    csv_bytes = 0
    report_reserve = min(REPORT_RESERVE_BYTES, max(8192, args.max_output_bytes // 4))
    latencies, cpu_values = [], []
    first_snapshot = last_snapshot = None
    first_elapsed = last_elapsed = 0.0
    start = None
    error = None
    interrupted = False
    try:
        token = args.token_file.read_text(encoding="utf-8").strip()
        if not token:
            raise ProbeError("token file is empty")
        header = _csv_line({field: field for field in CSV_FIELDS})
        csv_bytes = len(header.encode("utf-8"))
        if csv_bytes + report_reserve > args.max_output_bytes:
            raise OutputLimitError("output byte limit is too small for report and CSV header")
        with csv_path.open("w", encoding="utf-8", newline="") as stream:
            stream.write(header)
            start = clock()
            deadline = start + args.duration
            expected_start = None
            previous_snapshot = None
            previous_snapshot_time = None
            sample_index = 0
            while True:
                if sample_index and clock() > deadline:
                    break
                snapshot = snapshotter(args.pid, proc_root, system_name=system_name,
                                      expected_start_time=expected_start)
                snapshot_time = clock()
                sampled_at_utc = wall_clock().isoformat()
                expected_start = snapshot["start_time"]
                if report["process_start_time"] is None:
                    report["process_start_time"] = expected_start
                request_started = clock()
                http_get(args.url, token)
                request_finished = clock()
                latency_ms = max(0.0, request_finished - request_started) * 1000
                elapsed = max(0.0, snapshot_time - start)
                unavailable = dict(snapshot["unavailable"])
                cpu_percent = None
                if previous_snapshot is None:
                    unavailable["cpu_percent_one_core"] = "no_previous_sample"
                else:
                    interval = snapshot_time - previous_snapshot_time
                    cpu_diff = snapshot["cpu_seconds"] - previous_snapshot["cpu_seconds"]
                    if interval <= 0:
                        unavailable["cpu_percent_one_core"] = "non_positive_sample_interval"
                    elif cpu_diff < 0:
                        unavailable["cpu_percent_one_core"] = "cpu_counter_regressed"
                    else:
                        cpu_percent = cpu_diff / interval * 100
                        cpu_values.append(cpu_percent)
                db_bytes, db_reason = stat_file_bytes(args.database)
                wal_path = Path(str(args.database) + "-wal") if args.database else None
                wal_bytes, wal_reason = stat_file_bytes(wal_path)
                if db_reason:
                    unavailable["history_db_bytes"] = db_reason
                if wal_reason:
                    unavailable["history_wal_bytes"] = wal_reason
                row = {
                    "sample_index": sample_index, "sampled_at_utc": sampled_at_utc,
                    "elapsed_seconds": round(elapsed, 6), "pid": args.pid,
                    "process_start_time": expected_start,
                    "process_cpu_seconds": round(snapshot["cpu_seconds"], 6),
                    "process_cpu_ticks": snapshot["cpu_ticks"],
                    "cpu_percent_one_core": round(cpu_percent, 6) if cpu_percent is not None else "",
                    "rss_bytes": snapshot["rss_bytes"] if snapshot["rss_bytes"] is not None else "",
                    "pss_bytes": snapshot["pss_bytes"] if snapshot["pss_bytes"] is not None else "",
                    "fd_count": snapshot["fd_count"] if snapshot["fd_count"] is not None else "",
                    "threads": snapshot["threads"] if snapshot["threads"] is not None else "",
                    "api_latency_ms": round(latency_ms, 6),
                    "history_db_bytes": db_bytes if db_bytes is not None else "",
                    "history_wal_bytes": wal_bytes if wal_bytes is not None else "",
                    "unavailable_json": json.dumps(unavailable, sort_keys=True, separators=(",", ":")),
                }
                line = _csv_line(row)
                line_bytes = len(line.encode("utf-8"))
                if csv_bytes + line_bytes + report_reserve > args.max_output_bytes:
                    raise OutputLimitError("sample output reached --max-output-bytes limit")
                stream.write(line)
                stream.flush()
                csv_bytes += line_bytes
                report["sample_count"] += 1
                if snapshot["rss_bytes"] is not None:
                    report["_rss_values"].append(snapshot["rss_bytes"])
                latencies.append(latency_ms)
                if first_snapshot is None:
                    first_snapshot, first_elapsed = snapshot, elapsed
                last_snapshot, last_elapsed = snapshot, elapsed
                previous_snapshot, previous_snapshot_time = snapshot, snapshot_time
                sample_index += 1
                if request_finished >= deadline and snapshot_time < deadline:
                    error = "sampling request crossed the deadline before a final duration sample"
                    break
                # A slow request can outlast the window. Record it, but never
                # let its stale pre-request timestamp schedule another sample.
                if snapshot_time >= deadline or request_finished >= deadline or clock() >= deadline:
                    break
                sleeper(min(args.interval, max(0.0, deadline - clock())))
    except KeyboardInterrupt:
        interrupted = True
        error = "sampling interrupted by SIGINT/SIGTERM or keyboard interrupt"
    except Exception as caught:
        error = "".join(character for character in " ".join(str(caught).split())
                        if character.isprintable())[:512]
    report["sampler_elapsed_seconds"] = round(max(0.0, clock() - start), 3) if start is not None else None
    _summary(report, first_snapshot, last_snapshot, first_elapsed, last_elapsed,
             latencies, cpu_values, args.interval)
    if (not error and not interrupted
            and report["summary"]["scheduled_coverage_seconds"] < args.duration):
        error = "sampling stopped before covering the requested duration"
    report["csv_path"] = csv_path.name
    report["csv_bytes"] = csv_bytes
    if interrupted:
        report["outcome"] = "interrupted"
        report["error"] = error
    elif error:
        report["outcome"] = "fail"
        report["error"] = error
    elif system_name != "Linux":
        report["outcome"] = "complete_non_linux"
        report["note"] = "Sampling completed on a non-Linux platform; this is not Linux acceptance evidence."
    else:
        report["outcome"] = "complete"
        report["linux_24h_sampling_completed"] = (
            args.duration == MAX_DURATION_SECONDS
            and report["sampler_elapsed_seconds"] >= MAX_DURATION_SECONDS
            and report["summary"]["scheduled_coverage_seconds"] >= MAX_DURATION_SECONDS
        )
    report_bytes = _write_report(report_path, report, csv_bytes, args.max_output_bytes)
    total_bytes = csv_bytes + report_bytes
    print(json.dumps({"outcome": report["outcome"], "sample_count": report["sample_count"],
                      "summary": report["summary"], "report": str(report_path), "output_bytes": total_bytes},
                     ensure_ascii=False, indent=2))
    return 0 if report["outcome"] in ("complete", "complete_non_linux") else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", required=True, help="loopback service origin, such as http://127.0.0.1:9876")
    parser.add_argument("--token-file", type=Path, required=True, help="local service token file")
    parser.add_argument("--pid", type=int, required=True, help="PID of the local service")
    parser.add_argument("--workload", required=True, help="fixed workload description to record in the report")
    parser.add_argument("--duration", type=float, default=60, help="sampling duration in seconds (1..86400)")
    parser.add_argument("--interval", type=float, default=1, help="sampling interval in seconds (0.1..3600)")
    parser.add_argument("--database", type=Path, help="optional SQLite history database; size is read only")
    parser.add_argument("--output-dir", type=Path, default=ROOT / ".artifacts/performance",
                        help="parent directory for a unique report folder")
    parser.add_argument("--max-output-bytes", type=int, default=DEFAULT_MAX_OUTPUT_BYTES,
                        help="combined CSV/JSON output limit (16384..268435456 bytes)")
    args = parser.parse_args(argv)
    try:
        validate_options(args)
    except ValueError as error:
        parser.error(str(error))
    previous_handlers = {}

    def interrupt_handler(_signum, _frame):
        raise KeyboardInterrupt

    for signum in (signal.SIGINT, getattr(signal, "SIGTERM", None)):
        if signum is not None:
            previous_handlers[signum] = signal.signal(signum, interrupt_handler)
    try:
        return run_probe(args)
    finally:
        for signum, handler in previous_handlers.items():
            signal.signal(signum, handler)


if __name__ == "__main__":
    raise SystemExit(main())
