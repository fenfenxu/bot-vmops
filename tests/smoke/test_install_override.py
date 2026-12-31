"""Installer override for local smoke tests. Does not download a real release."""
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import hashlib
import os
import subprocess
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[2]
INSTALL = ROOT / "scripts" / "install.sh"


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        return


class InstallOverrideTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-install-override-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin_dir = self.root / "bin"
        self.assets = self.root / "release" / "v0.1.0"
        self.assets.mkdir(parents=True)
        self.asset = self.assets / "bot-vm-ops-v0.1.0-linux-x86_64"
        self.asset.write_text("#!/bin/sh\nprintf 'override-ok\\n'\n")
        digest = hashlib.sha256(self.asset.read_bytes()).hexdigest()
        (self.assets / "SHA256SUMS").write_text(f"{digest}  {self.asset.name}\n")
        handler = lambda *args, **kwargs: QuietHandler(
            *args, directory=str(self.root / "release"), **kwargs
        )
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self._stop_server)
        host, port = self.httpd.server_address
        self.base = f"http://{host}:{port}"

    def _stop_server(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)

    def install(self, extra_env=None, extra_args=None):
        env = dict(os.environ)
        env.pop("BOT_VM_OPS_RELEASE_BASE", None)
        if extra_env:
            env.update(extra_env)
        command = [
            "sh",
            str(INSTALL),
            "--version",
            "0.1.0",
            "--bin-dir",
            str(self.bin_dir),
        ]
        if extra_args:
            command.extend(extra_args)
        return subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)

    def test_http_base_url_still_requires_https_without_override(self):
        result = self.install(extra_args=["--base-url", self.base])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("HTTPS", result.stderr)
        self.assertFalse((self.bin_dir / "bot-vm-ops").exists())

    def test_non_loopback_http_override_is_rejected(self):
        result = self.install(extra_env={"BOT_VM_OPS_RELEASE_BASE": "http://example.invalid"})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("HTTPS", result.stderr)

    @unittest.skipUnless(os.uname().sysname == "Linux", "install.sh is Linux-only")
    def test_loopback_http_override_installs_from_local_server(self):
        machine = os.uname().machine
        if machine not in {"x86_64", "amd64"}:
            self.skipTest("fixture asset is linux-x86_64")
        result = self.install(extra_env={"BOT_VM_OPS_RELEASE_BASE": self.base})
        self.assertEqual(result.returncode, 0, result.stderr)
        installed = self.bin_dir / "bot-vm-ops"
        self.assertTrue(installed.is_file())
        run = subprocess.run([str(installed)], capture_output=True, text=True, timeout=5)
        self.assertEqual(run.stdout, "override-ok\n")


if __name__ == "__main__":
    unittest.main()
