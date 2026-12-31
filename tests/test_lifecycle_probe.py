import importlib.util
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "lifecycle_probe", ROOT / "scripts" / "acceptance" / "lifecycle_probe.py"
)
probe = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = probe
SPEC.loader.exec_module(probe)


class FakeUploadServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, address, file_root):
        self.file_root = Path(file_root)
        super().__init__(address, FakeUploadHandler)


class FakeUploadHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        temporary = self.server.file_root / ".bot-vm-upload-fake.tmp"
        try:
            with temporary.open("wb") as target:
                remaining = probe.UPLOAD_PREFIX_BYTES
                while remaining:
                    chunk = self.rfile.read(min(8192, remaining))
                    if not chunk:
                        break
                    target.write(chunk)
                    remaining -= len(chunk)
                target.flush()
                # The client keeps the declared request body incomplete until the probe
                # observes this partial file and closes its socket.
                while self.rfile.read(1):
                    pass
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            temporary.unlink(missing_ok=True)

    def log_message(self, *_args):
        pass


class FakeWs:
    def __init__(self, timestamps=None, *, close=False):
        self.timestamps = list(timestamps or [])
        self.close = close
        self.frames_read = 0
        self.bytes_read = 0

    def recv_json(self, _timeout):
        if self.close:
            self.close = False
            raise probe.PeerClosed("fake peer closed")
        if not self.timestamps:
            return None
        sample = self.timestamps.pop(0)
        self.frames_read += 1
        self.bytes_read += 1
        return {"data": {"system": {"sampled_at_unix_ms": sample}}}


class LifecycleProbeTests(unittest.TestCase):
    def fake_program(self, root, source):
        path = Path(root) / "fake-service.py"
        path.write_text(source, encoding="utf-8")
        return path

    def test_fake_service_startup_timeout_kills_child(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = self.fake_program(directory, "import time\ntime.sleep(30)\n")
            service = probe.ServiceProcess(
                [sys.executable, str(fake)], cwd=directory, env=None,
            )
            with self.assertRaisesRegex(probe.ProbeError, "startup timed out"):
                service.wait_for_listening(0.15)
            self.assertIsNotNone(service.child.poll())

    def test_fake_service_nonzero_exit_propagates_with_stderr_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = self.fake_program(
                directory,
                "import sys\nprint('synthetic startup failure', file=sys.stderr)\nsys.exit(23)\n",
            )
            log = Path(directory) / "fake.log"
            service = probe.ServiceProcess(
                [sys.executable, str(fake)], cwd=directory, env=None, log_path=log,
            )
            with self.assertRaisesRegex(probe.ProbeError, "exit 23.*synthetic startup failure"):
                service.wait_for_listening(2)
            self.assertEqual(service.child.returncode, 23)
            service.stop(force=True)
            self.assertIn("synthetic startup failure", log.read_text(encoding="utf-8"))

    def test_fake_service_listening_line_is_detected_and_stoppable(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = self.fake_program(
                directory,
                "import time\nprint('listening on http://127.0.0.1:43210', file=__import__('sys').stderr, flush=True)\ntime.sleep(30)\n",
            )
            service = probe.ServiceProcess(
                [sys.executable, str(fake)], cwd=directory, env=None,
            )
            self.assertEqual(service.wait_for_listening(2), "http://127.0.0.1:43210")
            status = service.stop(force=True)
            self.assertIsNotNone(status)

    def test_slow_client_accepts_old_update_drop_or_peer_disconnect(self):
        now_ms = int(time.time() * 1000)
        dropped = probe._drain_slow_client(
            FakeWs([now_ms - 10000, now_ms - 5000, now_ms]),
            expected_updates=40,
            newest_sample=now_ms,
        )
        self.assertTrue(dropped["fresh_sample_observed"])
        self.assertTrue(dropped["old_updates_dropped_observed"])
        self.assertEqual(dropped["action"], "dropped_old_updates")

        disconnected = probe._drain_slow_client(
            FakeWs(close=True), expected_updates=40, newest_sample=now_ms,
        )
        self.assertTrue(disconnected["peer_closed"])
        self.assertEqual(disconnected["action"], "disconnected")

    def test_total_work_budget_interrupts_slow_stage(self):
        budget = probe.WallClockBudget(0.05)
        with self.assertRaisesRegex(probe.BudgetExceeded, "watchdog"):
            budget.start()
            try:
                time.sleep(0.2)
            finally:
                budget.stop()

    def test_retry_helpers_propagate_budget_expiration(self):
        with mock.patch.object(
            probe, "current_sample", side_effect=probe.BudgetExceeded("expired"),
        ):
            with self.assertRaisesRegex(probe.BudgetExceeded, "expired"):
                probe.await_current_sample(None, "http://127.0.0.1:1", "token", timeout=0.1)
        with mock.patch.object(
            probe, "request_json", side_effect=probe.BudgetExceeded("expired"),
        ):
            with self.assertRaisesRegex(probe.BudgetExceeded, "expired"):
                probe._await_history_point(None, "http://127.0.0.1:1", "token", duration=0.1)

    def test_restart_history_must_include_pre_crash_bucket(self):
        retained = [{"from_unix_ms": 123}, {"from_unix_ms": 456}]
        self.assertTrue(probe._history_contains_bucket(retained, 123))
        self.assertFalse(probe._history_contains_bucket([retained[-1]], 123))
        self.assertFalse(probe._history_contains_bucket(retained, None))

    def test_crash_database_must_retain_pre_crash_history_rows(self):
        before = {
            "system_history_rows": 4,
            "base_history_resolution_ms": 10000,
            "base_history_rows": 2,
            "base_history_fingerprint_rows": 2,
            "base_history_sha256": "before",
        }
        matching = {
            **before,
            "system_history_rows": 5,
            "base_history_rows": 3,
        }
        self.assertTrue(probe._history_rows_preserved(before, matching))
        missing_rows = {**matching, "system_history_rows": 0}
        self.assertFalse(probe._history_rows_preserved(before, missing_rows))
        replaced_payload = {**matching, "base_history_sha256": "after"}
        self.assertFalse(probe._history_rows_preserved(before, replaced_payload))
        self.assertFalse(probe._history_rows_preserved({**before, "base_history_rows": 0}, matching))

    def test_temporary_root_cleanup_failure_is_recorded(self):
        class FailingCleanup:
            def cleanup(self):
                raise PermissionError("fixture cleanup denied")

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "temporary-root"
            path.mkdir()
            cleanup = {"temporary_root_removed": None}
            self.assertFalse(probe.cleanup_temporary_root(FailingCleanup(), path, cleanup))
            self.assertFalse(cleanup["temporary_root_removed"])
            self.assertIn("PermissionError", cleanup["temporary_root_cleanup_error"])

    def test_cleanup_records_nonzero_normal_shutdown_status(self):
        report = {"cleanup": {"service_processes_stopped": []}}
        service = SimpleNamespace(pid=987, child=SimpleNamespace(poll=lambda: 7))
        record = probe._record_service_exit(report, service, forced_crash=False)
        self.assertEqual(record["exit_code"], 7)
        self.assertFalse(record["forced_crash"])
        probe._record_service_exit(report, service, shutdown_failed=True)
        self.assertEqual(len(report["cleanup"]["service_processes_stopped"]), 1)
        self.assertTrue(report["cleanup"]["service_processes_stopped"][0]["shutdown_failed"])

    def test_interrupted_upload_records_partial_file_and_confirms_cleanup(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "files"
            root.mkdir()
            server = FakeUploadServer(("127.0.0.1", 0), root)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                result = probe.interrupt_upload(
                    f"http://127.0.0.1:{server.server_port}", "fake-token", root,
                )
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)
            self.assertTrue(result["temporary_file_seen_before_abort"])
            self.assertEqual(result["temporary_files_after_cleanup"], [])
            self.assertFalse(result["final_destination_exists"])
            self.assertEqual(list(root.iterdir()), [])

    def test_sqlite_database_snapshot_survives_fake_service_crash_and_reopen(self):
        with tempfile.TemporaryDirectory() as directory:
            db = Path(directory) / "history.sqlite"
            with sqlite3.connect(db) as connection:
                connection.execute("PRAGMA journal_mode=WAL")
                connection.execute(
                    "CREATE TABLE system_history (resolution_ms INTEGER NOT NULL, "
                    "bucket_unix_ms INTEGER NOT NULL, data TEXT NOT NULL, "
                    "PRIMARY KEY (resolution_ms, bucket_unix_ms))"
                )
                connection.execute("INSERT INTO system_history VALUES (10000, 1230000, '{\"samples\":1}')")
            fake = self.fake_program(
                directory,
                "import sqlite3, sys, time\n"
                "db = sqlite3.connect(sys.argv[1])\n"
                "db.execute('SELECT COUNT(*) FROM system_history').fetchone()\n"
                "print('listening on http://127.0.0.1:43211', file=sys.stderr, flush=True)\n"
                "time.sleep(30)\n",
            )
            service = probe.ServiceProcess(
                [sys.executable, str(fake), str(db)], cwd=directory, env=None,
            )
            service.wait_for_listening(2)
            service.crash()
            after_crash = probe.database_snapshot(db)
            with sqlite3.connect(db) as connection:
                value = connection.execute("SELECT data FROM system_history").fetchone()[0]
            self.assertEqual(after_crash["integrity_check"], "ok")
            self.assertEqual(after_crash["system_history_rows"], 1)
            self.assertEqual(after_crash["base_history_rows"], 1)
            self.assertEqual(after_crash["base_history_fingerprint_rows"], 1)
            self.assertEqual(value, '{"samples":1}')

    def test_failure_report_contains_cleanup_evidence_and_nonzero_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = self.fake_program(
                directory,
                "#!/usr/bin/env python3\nimport sys\nprint('controlled exit', file=sys.stderr)\nsys.exit(23)\n",
            )
            fake.chmod(0o755)
            report_path = root / ".artifacts" / "task-loop" / "V02" / "failure.json"
            exit_code, report = probe.run_probe(
                fake,
                report_path,
                slow_seconds=1,
                startup_timeout=2,
                root=root,
            )
            probe.write_report(report_path, report)
            saved = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(exit_code, probe.EXIT_FAILED)
            self.assertEqual(saved["outcome"], "fail")
            self.assertTrue(saved["cleanup"]["temporary_root_removed"])
            self.assertEqual(saved["cleanup"]["service_processes_started"], 1)
            self.assertEqual(saved["cleanup"]["service_processes_stopped"][0]["exit_code"], 23)
            self.assertEqual(saved["scenarios"][-1]["result"], "fail")
            self.assertIn("exit 23", saved["error"])

    def test_default_report_must_remain_under_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            accepted = probe.report_location(".artifacts/task-loop/V02/probe.json", root)
            self.assertTrue(accepted.is_relative_to((root / ".artifacts").resolve()))
            with self.assertRaisesRegex(ValueError, "must stay under"):
                probe.report_location("../outside.json", root)


if __name__ == "__main__":
    unittest.main()
