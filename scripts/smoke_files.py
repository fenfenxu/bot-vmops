#!/usr/bin/env python3
"""Measure release-service RSS during isolated streamed 64 MiB file transfer."""
from datetime import datetime, timezone
import hashlib
import http.client
import json
from pathlib import Path
import platform
import queue
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit

from smoke_monitor import resources

ROOT = Path(__file__).resolve().parents[1]


def main():
    binary = ROOT / "target/release/bot-vm-ops"
    output = ROOT / ".artifacts/files" / datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    output.mkdir(parents=True)
    report = {"outcome": "fail", "platform": platform.platform(), "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
              "linux_runtime_verified": False, "transfer_bytes": 64 * 1024 * 1024, "buffer_bytes": 64 * 1024,
              "workload": "one 64 MiB upload then download; client buffers 64 KiB and throttles each chunk 2ms; no browser", "samples": []}
    with tempfile.TemporaryDirectory(prefix="bot-vm-files-smoke-") as temporary:
        root = Path(temporary)
        (root / "files").mkdir()
        child = subprocess.Popen([str(binary), "serve", "--bind", "127.0.0.1:0", "--token-file", str(root / "token"), "--file-root", str(root / "files")],
                                 cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        addresses = queue.Queue()

        def logs():
            with (output / "service.log").open("w") as log:
                for line in child.stderr:
                    log.write(line)
                    if line.startswith("listening on "):
                        addresses.put(line.removeprefix("listening on ").strip())

        reader = threading.Thread(target=logs, daemon=True)
        reader.start()
        try:
            url = urlsplit(addresses.get(timeout=15))
            credential = (root / "token").read_text().strip()
            time.sleep(3)
            baseline = resources(child.pid)
            failures = []

            def transfer():
                connection = http.client.HTTPConnection(url.hostname, url.port, timeout=15)
                try:
                    chunk = b"x" * report["buffer_bytes"]
                    count = report["transfer_bytes"] // len(chunk)
                    expected = hashlib.sha256()
                    connection.putrequest("POST", "/api/files/upload?path=transfer.bin")
                    connection.putheader("Authorization", "Bearer " + credential)
                    connection.putheader("Content-Length", str(report["transfer_bytes"]))
                    connection.endheaders()
                    for _ in range(count):
                        connection.send(chunk)
                        expected.update(chunk)
                        time.sleep(0.002)
                    response = connection.getresponse()
                    if response.status != 200:
                        raise RuntimeError(f"upload returned {response.status}")
                    response.read(4096)
                    connection.request("GET", "/api/files/download?path=transfer.bin", headers={"Authorization": "Bearer " + credential})
                    response = connection.getresponse()
                    if response.status != 200:
                        raise RuntimeError(f"download returned {response.status}")
                    digest = hashlib.sha256()
                    size = 0
                    while chunk := response.read(report["buffer_bytes"]):
                        size += len(chunk)
                        digest.update(chunk)
                        time.sleep(0.002)
                    if size != report["transfer_bytes"] or digest.digest() != expected.digest():
                        raise RuntimeError("download size/hash mismatch")
                    report["content_sha256"] = digest.hexdigest()
                except Exception as error:
                    failures.append(str(error))
                finally:
                    connection.close()

            worker = threading.Thread(target=transfer, daemon=True)
            worker.start()
            started = time.monotonic()
            while worker.is_alive() and time.monotonic() - started < 60:
                sample = resources(child.pid)
                sample["elapsed_seconds"] = time.monotonic() - started
                report["samples"].append(sample)
                time.sleep(0.05)
            worker.join(timeout=2)
            if worker.is_alive() or failures:
                raise RuntimeError("; ".join(failures) or "transfer timed out")
            report["summary"] = {"duration_seconds": time.monotonic() - started,
                                 "baseline_rss_bytes": baseline["rss_bytes"], "peak_rss_bytes": max(s["rss_bytes"] for s in report["samples"]),
                                 "rss_after_bytes": resources(child.pid)["rss_bytes"]}
            child.terminate()
            child.wait(timeout=8)
            if child.returncode != 0:
                raise RuntimeError("service did not shut down cleanly")
            report["outcome"] = "pass"
        except Exception as error:
            report["error"] = str(error)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)
            reader.join(timeout=2)
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"outcome": report["outcome"], "summary": report.get("summary"), "error": report.get("error"), "report": str(output / "report.json")}, indent=2))
    return 0 if report["outcome"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
