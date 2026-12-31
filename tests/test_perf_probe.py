import contextlib
import csv
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import threading
import unittest
from unittest import mock
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("perf_probe", ROOT / "scripts/acceptance/perf_probe.py")
perf_probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(perf_probe)


@contextlib.contextmanager
def local_http_server(handler):
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def write_proc(root, pid=321, *, user_ticks=10, system_ticks=5, start_ticks=9876,
               status="VmRSS:\t24 kB\nThreads:\t2\n", smaps="Pss:\t12 kB\n", fd_count=3):
    process = Path(root) / str(pid)
    process.mkdir(parents=True, exist_ok=True)
    fields = [str(index) for index in range(50)]
    fields[10] = str(user_ticks)
    fields[11] = str(system_ticks)
    fields[18] = str(start_ticks)
    (process / "stat").write_text(f"{pid} (worker with spaces) S " + " ".join(fields))
    if status is not None:
        (process / "status").write_text(status)
    if smaps is not None:
        (process / "smaps_rollup").write_text(smaps)
    fd_dir = process / "fd"
    fd_dir.mkdir(exist_ok=True)
    for index in range(fd_count):
        (fd_dir / str(index)).touch()
    return process


class FakeClock:
    def __init__(self):
        self.value = 0.0

    def __call__(self):
        return self.value

    def sleep(self, seconds):
        self.value += seconds


class PerfProbeTests(unittest.TestCase):
    def test_proc_fixture_parses_cpu_delta_and_optional_metrics(self):
        with tempfile.TemporaryDirectory() as temporary:
            proc_root = Path(temporary)
            process = write_proc(proc_root)
            first = perf_probe.process_snapshot(321, proc_root, system_name="Linux", clock_ticks=100)
            write_proc(proc_root, user_ticks=40, system_ticks=10, start_ticks=9876, fd_count=4)
            second = perf_probe.process_snapshot(321, proc_root, system_name="Linux", clock_ticks=100)

            self.assertEqual(first["cpu_ticks"], 15)
            self.assertEqual(second["cpu_ticks"] - first["cpu_ticks"], 35)
            self.assertAlmostEqual(second["cpu_seconds"] - first["cpu_seconds"], 0.35)
            self.assertEqual(first["rss_bytes"], 24 * 1024)
            self.assertEqual(first["pss_bytes"], 12 * 1024)
            self.assertEqual(first["fd_count"], 3)
            self.assertEqual(first["threads"], 2)

    def test_missing_proc_metrics_are_null_and_explained(self):
        with tempfile.TemporaryDirectory() as temporary:
            write_proc(temporary, status=None, smaps=None, fd_count=0)
            snapshot = perf_probe.process_snapshot(321, temporary, system_name="Linux", clock_ticks=100)

            self.assertIsNone(snapshot["rss_bytes"])
            self.assertIsNone(snapshot["pss_bytes"])
            self.assertIsNone(snapshot["threads"])
            self.assertIsNotNone(snapshot["unavailable"]["rss_bytes"])
            self.assertIsNotNone(snapshot["unavailable"]["pss_bytes"])
            self.assertIsNotNone(snapshot["unavailable"]["threads"])

    def test_pid_reuse_is_rejected_by_start_time(self):
        with tempfile.TemporaryDirectory() as temporary:
            write_proc(temporary, start_ticks=4321)
            with self.assertRaises(perf_probe.PidReuseError):
                perf_probe.process_snapshot(321, temporary, system_name="Linux",
                                            expected_start_time=9876, clock_ticks=100)

    def test_percentile_uses_nearest_rank_p95(self):
        self.assertEqual(perf_probe.percentile95(list(range(1, 21))), 19)
        self.assertIsNone(perf_probe.percentile95([]))

    def test_fake_http_service_receives_authenticated_read_only_get(self):
        requests = []
        body = json.dumps({"schema_version": 1, "data": {"cpu_percent": 1.5}}).encode()

        class FakeService:
            def open(self, request, timeout):
                requests.append((request.get_method(), urlsplit(request.full_url).path,
                                 request.get_header("Authorization"), timeout))
                return io.BytesIO(body)

        with mock.patch.object(perf_probe.urllib.request, "build_opener", return_value=FakeService()):
            response = perf_probe.fetch_current("http://127.0.0.1:9876", "fixture-token")

        self.assertEqual(response["data"]["cpu_percent"], 1.5)
        self.assertEqual(requests, [("GET", "/api/system/current", "Bearer fixture-token", 5)])

    def test_temporary_http_server_accepts_same_origin_authenticated_get(self):
        received = []
        body = json.dumps({"schema_version": 1, "data": {"cpu_percent": 2.5}}).encode()

        class ServiceHandler(BaseHTTPRequestHandler):
            def do_GET(self):
                received.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_args):
                pass

        with local_http_server(ServiceHandler) as server:
            origin = f"http://127.0.0.1:{server.server_port}"
            response = perf_probe.fetch_current(origin, "fake-same-origin-token")

        self.assertEqual(response["data"]["cpu_percent"], 2.5)
        self.assertEqual(received, [("/api/system/current", "Bearer fake-same-origin-token")])

    def test_temporary_http_server_redirect_is_rejected_without_second_origin_request(self):
        target_requests = []

        class TargetHandler(BaseHTTPRequestHandler):
            def do_GET(self):
                target_requests.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Length", "2")
                self.end_headers()
                self.wfile.write(b"{}")

            def log_message(self, *_args):
                pass

        with local_http_server(TargetHandler) as target:
            target_origin = f"http://127.0.0.1:{target.server_port}"

            class RedirectHandler(BaseHTTPRequestHandler):
                def do_GET(self):
                    self.send_response(302)
                    self.send_header("Location", target_origin + "/collect")
                    self.send_header("Content-Length", "0")
                    self.end_headers()

                def log_message(self, *_args):
                    pass

            with local_http_server(RedirectHandler) as source:
                source_origin = f"http://127.0.0.1:{source.server_port}"
                with self.assertRaisesRegex(perf_probe.ProbeError, "redirect refused"):
                    perf_probe.fetch_current(source_origin, "fake-sensitive-token")

        self.assertEqual(target_requests, [])

    def _args(self, root, *, duration=1, interval=1, max_output_bytes=65536):
        root = Path(root)
        token = root / "token"
        token.write_text("fixture-token\n")
        return type("Args", (), {
            "url": "http://127.0.0.1:9876", "token_file": token, "pid": 321,
            "workload": "fixture workload: 1 client, fixed sample", "duration": duration,
            "interval": interval, "max_output_bytes": max_output_bytes,
            "database": None, "output_dir": root / "runs",
        })()

    def test_probe_writes_cpu_delta_and_p95_from_controlled_clock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self._args(root)
            clock = FakeClock()
            cpu_seconds = iter((0.5, 1.5))

            def snapshotter(_pid, _proc_root, **_kwargs):
                value = next(cpu_seconds)
                return {"start_time": 777, "cpu_seconds": value, "cpu_ticks": int(value * 100),
                        "rss_bytes": 4096, "pss_bytes": 2048, "fd_count": 4, "threads": 2,
                        "unavailable": {}}

            latency = iter((0.01, 0.04))

            def fake_http(_url, _token):
                clock.value += next(latency)
                return {"schema_version": 1, "data": {}}

            with contextlib.redirect_stdout(io.StringIO()):
                result = perf_probe.run_probe(args, system_name="Linux", clock=clock,
                                              sleeper=clock.sleep, http_get=fake_http,
                                              snapshotter=snapshotter,
                                              wall_clock=lambda: datetime(2026, 1, 1, tzinfo=timezone.utc))
            report_path = next((root / "runs").glob("*/report.json"))
            report = json.loads(report_path.read_text())
            with report_path.with_name("samples.csv").open(newline="") as stream:
                rows = list(csv.DictReader(stream))

            self.assertEqual(result, 0)
            self.assertEqual(report["outcome"], "complete")
            self.assertEqual(report["process_start_time"], 777)
            self.assertAlmostEqual(report["summary"]["cpu_average_percent_one_core"], 100.0, places=4)
            self.assertAlmostEqual(report["summary"]["api_latency_p95_ms"], 40.0)
            self.assertEqual(rows[1]["process_cpu_ticks"], "150")
            self.assertAlmostEqual(float(rows[1]["cpu_percent_one_core"]), 100.0, places=5)
            self.assertTrue(report["resource_goals"]["purpose"].endswith("not a sampler pass/fail gate"))

    def test_slow_request_crossing_deadline_stops_without_an_extra_sample(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self._args(root, duration=1)
            clock = FakeClock()
            samples = []
            requests = []

            def snapshotter(*_args, **_kwargs):
                samples.append(clock())
                return {"start_time": 777, "cpu_seconds": 0.5, "cpu_ticks": 50,
                        "rss_bytes": 4096, "pss_bytes": 2048, "fd_count": 4, "threads": 2,
                        "unavailable": {}}

            def slow_http(*_args):
                requests.append(clock())
                clock.value += 1.5
                return {"schema_version": 1, "data": {}}

            with contextlib.redirect_stdout(io.StringIO()):
                result = perf_probe.run_probe(args, system_name="Linux", clock=clock,
                                              sleeper=clock.sleep, http_get=slow_http,
                                              snapshotter=snapshotter)
            report = json.loads(next((root / "runs").glob("*/report.json")).read_text())

            self.assertEqual(result, 1)
            self.assertEqual(report["outcome"], "fail")
            self.assertEqual(report["sample_count"], 1)
            self.assertEqual(len(samples), 1)
            self.assertEqual(len(requests), 1)
            self.assertIn("deadline", report["error"])

    def test_late_wakeup_checks_deadline_before_starting_more_work(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self._args(root, duration=1, interval=0.5)
            clock = FakeClock()
            samples = []
            requests = []

            def snapshotter(*_args, **_kwargs):
                samples.append(clock())
                return {"start_time": 777, "cpu_seconds": 0.5, "cpu_ticks": 50,
                        "rss_bytes": 4096, "pss_bytes": 2048, "fd_count": 4, "threads": 2,
                        "unavailable": {}}

            def delayed_sleep(seconds):
                self.assertEqual(seconds, 0.5)
                clock.value = 1.1

            def fake_http(*_args):
                requests.append(clock())
                clock.value += 0.01
                return {"schema_version": 1, "data": {}}

            with contextlib.redirect_stdout(io.StringIO()):
                result = perf_probe.run_probe(args, system_name="Linux", clock=clock,
                                              sleeper=delayed_sleep, http_get=fake_http,
                                              snapshotter=snapshotter)
            report = json.loads(next((root / "runs").glob("*/report.json")).read_text())

            self.assertEqual(result, 1)
            self.assertEqual(report["outcome"], "fail")
            self.assertEqual(report["sample_count"], 1)
            self.assertEqual(len(samples), 1)
            self.assertEqual(len(requests), 1)
            self.assertEqual(report["sampler_elapsed_seconds"], 1.1)
            self.assertIn("before covering", report["error"])

    def test_sampling_failure_and_interrupt_write_non_pass_reports(self):
        for failure, expected in ((RuntimeError("fixture failure"), "fail"),
                                  (KeyboardInterrupt(), "interrupted")):
            with self.subTest(outcome=expected), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                args = self._args(root)

                def fail_snapshot(*_args, **_kwargs):
                    raise failure

                with contextlib.redirect_stdout(io.StringIO()):
                    result = perf_probe.run_probe(args, system_name="Linux", snapshotter=fail_snapshot)
                report = json.loads(next((root / "runs").glob("*/report.json")).read_text())
                self.assertEqual(result, 1)
                self.assertEqual(report["outcome"], expected)
                self.assertIn("error", report)

    def test_output_and_duration_limits_are_enforced_with_report(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self._args(root, duration=200, max_output_bytes=16384)
            args.workload = "W" * 1024
            args.database = root / ("history-" + "d" * 255)
            clock = FakeClock()

            def snapshotter(_pid, _proc_root, **_kwargs):
                return {"start_time": 777, "cpu_seconds": clock(), "cpu_ticks": int(clock() * 100),
                        "rss_bytes": 4096, "pss_bytes": None, "fd_count": 4, "threads": 2,
                        "unavailable": {"pss_bytes": "fixture_missing"}}

            with contextlib.redirect_stdout(io.StringIO()):
                result = perf_probe.run_probe(args, system_name="Linux", clock=clock, sleeper=clock.sleep,
                                              snapshotter=snapshotter, http_get=lambda *_: {})
            report_path = next((root / "runs").glob("*/report.json"))
            report = json.loads(report_path.read_text())
            self.assertEqual(result, 1)
            self.assertEqual(report["outcome"], "fail")
            self.assertIn("--max-output-bytes", report["error"])
            self.assertLessEqual(report["csv_bytes"] + report_path.stat().st_size, 16384)

            args.duration = perf_probe.MAX_DURATION_SECONDS + 1
            with self.assertRaisesRegex(ValueError, "86400"):
                perf_probe.validate_options(args)

    def test_only_loopback_origins_are_accepted(self):
        self.assertEqual(perf_probe.validate_local_url("http://127.0.0.1:9876/"), "http://127.0.0.1:9876")
        for url in ("https://127.0.0.1:9876", "http://example.com:9876", "http://localhost:9876",
                    "http://127.0.0.1:9876/path"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                perf_probe.validate_local_url(url)


if __name__ == "__main__":
    unittest.main()
