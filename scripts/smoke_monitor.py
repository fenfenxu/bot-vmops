#!/usr/bin/env python3
"""Run an isolated release service, exercise its CLI and retain resource samples."""
import argparse
from datetime import datetime, timezone
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import platform
import queue
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
from urllib.parse import urlsplit
import uuid

ROOT = Path(__file__).resolve().parents[1]


class PageAssets(HTMLParser):
    def __init__(self):
        super().__init__()
        self.assets = set()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "script" and attrs.get("src"):
            self.assets.add(attrs["src"])
        if tag == "link" and attrs.get("href") and attrs.get("rel") in ("stylesheet", "modulepreload", "icon"):
            self.assets.add(attrs["href"])


def check_embedded_web(opener, base):
    with opener.open(base + "/", timeout=5) as response:
        if response.headers.get_content_type() != "text/html":
            raise RuntimeError("embedded page did not return HTML")
        page = response.read(1024 * 1024).decode("utf-8")
    parser = PageAssets()
    parser.feed(page)
    if not any(asset.startswith("/assets/") for asset in parser.assets):
        raise RuntimeError("embedded page has no built frontend assets")
    for asset in sorted(parser.assets):
        url = urlsplit(asset)
        if url.scheme or url.netloc or not url.path.startswith("/") or url.path.startswith("//"):
            raise RuntimeError("frontend asset must be embedded, not remote or relative")
        with opener.open(base + asset, timeout=5) as response:
            if response.headers.get_content_type() == "text/html" or not response.read(1):
                raise RuntimeError(f"missing or invalid embedded asset: {asset}")
    return sorted(parser.assets)


def cpu_seconds(value):
    days, clock = (value.split("-", 1) if "-" in value else ("0", value))
    seconds = 0.0
    for part in clock.split(":"):
        seconds = seconds * 60 + float(part)
    return int(days) * 86400 + seconds


def resources(pid):
    result = subprocess.run(["ps", "-p", str(pid), "-o", "rss=", "-o", "time="],
                            check=True, capture_output=True, text=True, timeout=5)
    rss, cpu = result.stdout.split()
    sample = {"rss_bytes": int(rss) * 1024, "cpu_seconds": cpu_seconds(cpu),
              "pss_bytes": None, "fd_count": None, "threads": None}
    if platform.system() == "Linux":
        proc = Path(f"/proc/{pid}")
        try:
            sample["fd_count"] = len(list((proc / "fd").iterdir()))
            for line in (proc / "status").read_text().splitlines():
                if line.startswith("Threads:"):
                    sample["threads"] = int(line.split()[1])
            for line in (proc / "smaps_rollup").read_text().splitlines():
                if line.startswith("Pss:"):
                    sample["pss_bytes"] = int(line.split()[1]) * 1024
        except (OSError, ValueError):
            pass
    return sample


def run(args):
    binary = args.binary.resolve()
    output = ROOT / ".artifacts/monitor" / (datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8])
    output.mkdir(parents=True)
    report = {"schema_version": 1, "platform": platform.platform(), "architecture": platform.machine(),
              "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(), "duration_requested_seconds": args.duration,
              "workload": "no browser; one current-system API request per second; one process-list CLI request after warmup",
              "sample_interval_ms": 2000, "process_interval_ms": 10000, "disk_interval_ms": 10000,
              "long_term_verified": False, "outcome": "fail", "samples": []}
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix="bot-vm-ops-smoke-") as temporary:
        detached = Path(temporary) / "bot-vm-ops"
        shutil.copyfile(binary, detached)
        detached.chmod(0o755)
        binary = detached
        token = Path(temporary) / "token"
        child = subprocess.Popen([str(binary), "serve", "--bind", "127.0.0.1:0", "--token-file", str(token)],
                                 cwd=temporary, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        addresses = queue.Queue()

        def read_log():
            with (output / "service.log").open("w") as log:
                for line in child.stderr:
                    log.write(line)
                    log.flush()
                    if line.startswith("listening on "):
                        addresses.put(line.removeprefix("listening on ").strip())

        reader = threading.Thread(target=read_log, daemon=True)
        reader.start()
        try:
            base = addresses.get(timeout=15)
            report["embedded_assets"] = check_embedded_web(opener, base)
            report["detached_binary"] = True
            deadline = time.monotonic() + 35
            # Wait for both system and process CPU measurements, not only HTTP readiness.
            while True:
                if child.poll() is not None:
                    raise RuntimeError("service exited during warmup")
                try:
                    credential = token.read_text().strip()
                    request = urllib.request.Request(base + f"/api/processes/{child.pid}",
                                                     headers={"Authorization": "Bearer " + credential})
                    with opener.open(request, timeout=5) as response:
                        process = json.load(response)["data"]["process"]
                    if process["cpu_percent"] is not None:
                        break
                except (OSError, ValueError, KeyError):
                    pass
                if time.monotonic() > deadline:
                    raise RuntimeError("service/process metrics never warmed up")
                time.sleep(0.2)
            cli = subprocess.run([str(binary), "processes", "list", "--json", "--limit", "5", "--server", base,
                                  "--token-file", str(token)], cwd=temporary, check=True, capture_output=True, text=True, timeout=10)
            result = json.loads(cli.stdout)
            if result["schema_version"] != 1 or cli.stderr:
                raise RuntimeError("CLI result/log contract failed")
            report["visible_process_count"] = result["data"]["total_visible"]
            started = time.monotonic()
            before = resources(child.pid)
            while time.monotonic() - started < args.duration:
                sample = resources(child.pid)
                request = urllib.request.Request(base + "/api/system/current", headers={"Authorization": "Bearer " + credential})
                request_started = time.monotonic()
                with opener.open(request, timeout=5) as response:
                    metrics = json.load(response)
                if metrics["schema_version"] != 1 or metrics["data"]["cpu_percent"] is None:
                    raise RuntimeError("invalid current-system response")
                sample["api_latency_ms"] = (time.monotonic() - request_started) * 1000
                sample["elapsed_seconds"] = time.monotonic() - started
                report["samples"].append(sample)
                time.sleep(min(1, max(0, args.duration - (time.monotonic() - started))))
            after = resources(child.pid)
            elapsed = time.monotonic() - started
            samples = report["samples"]
            latencies = sorted(sample["api_latency_ms"] for sample in samples)
            report["summary"] = {
                "duration_seconds": elapsed,
                "rss_min_bytes": min(sample["rss_bytes"] for sample in samples),
                "rss_max_bytes": max(sample["rss_bytes"] for sample in samples),
                "rss_start_bytes": before["rss_bytes"], "rss_end_bytes": after["rss_bytes"],
                "cpu_percent_of_one_core": max(0, after["cpu_seconds"] - before["cpu_seconds"]) / elapsed * 100,
                "api_latency_p95_ms": latencies[min(len(latencies) - 1, int(len(latencies) * 0.95))],
            }
            child.terminate()
            child.wait(timeout=8)
            if child.returncode != 0:
                raise RuntimeError(f"service shutdown returned {child.returncode}")
            report["outcome"] = "pass"
        except (OSError, ValueError, RuntimeError, KeyError, queue.Empty, subprocess.SubprocessError) as error:
            report["error"] = str(error)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)
            reader.join(timeout=2)
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"outcome": report["outcome"], "summary": report.get("summary"), "report": str(output / "report.json")}, indent=2))
    return 0 if report["outcome"] == "pass" else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/bot-vm-ops")
    parser.add_argument("--duration", type=int, default=30)
    args = parser.parse_args()
    if args.duration < 1:
        parser.error("duration must be positive")
    raise SystemExit(run(args))
