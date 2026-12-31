"""Skill-bundled installer: SHA-256, no sudo, local assets / loopback override."""
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import hashlib
import os
import subprocess
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[2]
INSTALL = ROOT / "skills" / "bot-vm-ops" / "scripts" / "install.sh"
SKILL = ROOT / "skills" / "bot-vm-ops" / "SKILL.md"


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        return


class SkillInstallerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-skill-install-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin_dir = self.root / "bin"
        self.assets = self.root / "release" / "v0.1.0"
        self.assets.mkdir(parents=True)
        machine = os.uname().machine
        architecture = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
        self.asset = self.assets / f"bot-vm-ops-v0.1.0-linux-{architecture}"
        self.asset.write_text("#!/bin/sh\nprintf 'skill-install-ok\\n'\n")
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
        command = ["sh", str(INSTALL), "--bin-dir", str(self.bin_dir)]
        if extra_args:
            command.extend(extra_args)
        return subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)

    def test_skill_docs_tell_setup_to_run_the_bundled_installer(self):
        skill = SKILL.read_text(encoding="utf-8")
        self.assertTrue(INSTALL.is_file())
        self.assertIn("scripts/install.sh", skill)
        self.assertIn("install it with this Skill", skill)
        self.assertNotIn("tell the user to install the CLI first", skill)
        text = INSTALL.read_text(encoding="utf-8")
        self.assertIn("fenfenxu/bot-vmops", text)
        self.assertNotIn("fenfenxu/bot-vm-ops", text)
        self.assertNotRegex(text, r"(?m)^\s*sudo\b")

    def test_http_base_url_still_requires_https_without_override(self):
        result = self.install(extra_args=["--version", "0.1.0", "--base-url", self.base])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("HTTPS", result.stderr)
        self.assertFalse((self.bin_dir / "bot-vm-ops").exists())

    @unittest.skipUnless(os.uname().sysname == "Linux", "install.sh is Linux-only")
    def test_asset_dir_installs_when_binary_is_absent(self):
        result = self.install(
            extra_args=["--version", "0.1.0", "--asset-dir", str(self.assets)]
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        installed = self.bin_dir / "bot-vm-ops"
        self.assertTrue(installed.is_file())
        run = subprocess.run([str(installed)], capture_output=True, text=True, timeout=5)
        self.assertEqual(run.stdout, "skill-install-ok\n")

    @unittest.skipUnless(os.uname().sysname == "Linux", "install.sh is Linux-only")
    def test_loopback_http_override_installs_from_local_server(self):
        result = self.install(
            extra_env={"BOT_VM_OPS_RELEASE_BASE": self.base},
            extra_args=["--version", "0.1.0"],
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        installed = self.bin_dir / "bot-vm-ops"
        self.assertTrue(installed.is_file())
        run = subprocess.run([str(installed)], capture_output=True, text=True, timeout=5)
        self.assertEqual(run.stdout, "skill-install-ok\n")

    def test_checksum_mismatch_does_not_install(self):
        (self.assets / "SHA256SUMS").write_text(f"{'0' * 64}  {self.asset.name}\n")
        result = self.install(
            extra_args=["--version", "0.1.0", "--asset-dir", str(self.assets)]
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.bin_dir / "bot-vm-ops").exists())


if __name__ == "__main__":
    unittest.main()
