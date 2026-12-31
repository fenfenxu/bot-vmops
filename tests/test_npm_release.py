"""Offline publication and update boundaries; native runtime checks belong in CI."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


release = load("prepare_release")
npm_release = load("npm_release")


@unittest.skipUnless(shutil.which("npm"), "npm required for release archive checks")
class PublicationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-publication-")
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.root = Path(cls.temporary.name)
        for name, machine in (("x64", 62), ("arm", 183)):
            (cls.root / name).write_bytes(b"\x7fELF\x02\x01\x01" + bytes(9) +
                struct.pack("<HHIQQQIHHHHHH", 2, machine, 1, 0, 64, 0, 0, 64, 56, 1, 0, 0, 0) +
                struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, 120, 120, 4096))
        notices = cls.root / "notices"
        notices.write_text("Fixture license notices; not a product binary.\n")
        cls.prepared = cls.root / "release"
        release.prepare(argparse.Namespace(version="0.1.0", package_name="@fixture/bot-vm-ops", npm_public=True,
            repository="https://github.com/fixture/bot-vm-ops", notices=notices, base_url="https://example.invalid/releases",
            linux_x86_64=cls.root / "x64", linux_aarch64=cls.root / "arm", output=cls.prepared,
            workspace_prefix="$HOME/.local/share/bot-vm-ops"))
        with patch.dict(os.environ, {"npm_config_cache": str(cls.root / "cache")}):
            cls.plan = npm_release.pack(cls.prepared)

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-publish-test-")
        self.addCleanup(temporary.cleanup)
        self.output = Path(temporary.name) / "npm-tarballs"
        shutil.copytree(self.prepared / "npm-tarballs", self.output)

    def test_public_manifests_and_readme_use_selected_project_license(self):
        for package in self.prepared.joinpath("npm").iterdir():
            self.assertEqual(json.loads((package / "package.json").read_text())["license"], "Apache-2.0")
        self.assertIn("licensed under Apache-2.0", (self.prepared / "npm/bot-vm-ops/README.md").read_text())

    def test_publish_waits_for_native_packages_then_launcher_and_retry_is_idempotent(self):
        current, calls, waiting = {}, [], []
        packages = self.plan["packages"]
        def lookup(name, _version):
            return current.get(name)
        def run(command, **_kwargs):
            package = next(p for p in packages if p["filename"] == Path(command[2]).name)
            if package["name"] == self.plan["package_name"]:
                self.assertTrue(all(p["name"] in current for p in packages[:2]))
            calls.append(package["name"])
            current[package["name"]] = {"dist": {"integrity": package["integrity"]}}
        npm_release.publish(self.output, lookup, run, waiting.append)
        self.assertEqual(calls, [p["name"] for p in packages])
        self.assertEqual(waiting, [])
        self.assertTrue((self.output / "published.json").exists())
        calls.clear()
        npm_release.publish(self.output, lookup, run, waiting.append)
        self.assertEqual(calls, [])

    def test_existing_conflict_aborts_before_any_upload(self):
        calls = []
        def lookup(name, _version):
            return {"dist": {"integrity": "wrong"}} if name == self.plan["package_name"] else None
        with self.assertRaisesRegex(ValueError, "different contents"):
            npm_release.publish(self.output, lookup, lambda *args, **kwargs: calls.append(args))
        self.assertEqual(calls, [])

    def test_unavailable_native_package_never_publishes_launcher(self):
        calls, waiting = [], []
        with self.assertRaisesRegex(ValueError, "not visible"):
            npm_release.publish(self.output, lambda *_: None,
                                lambda *args, **kwargs: calls.append(args), waiting.append)
        self.assertEqual(len(calls), 1)
        self.assertEqual(waiting, [10] * 35)

    def test_changed_archive_aborts_before_upload(self):
        (self.output / self.plan["packages"][0]["filename"]).write_bytes(b"changed")
        calls = []
        with self.assertRaisesRegex(ValueError, "tarball changed"):
            npm_release.publish(self.output, lambda *_: None, lambda *args, **kwargs: calls.append(args))
        self.assertEqual(calls, [])


@unittest.skipUnless(shutil.which("node"), "Node required for update checks")
class UpdateTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-update-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.prefix = self.root / "installation with spaces"
        self.main = self.prefix / "lib/node_modules/@fixture/bot-vm-ops"
        shutil.copytree(ROOT / "packaging/npm", self.main)
        manifest = json.loads((self.main / "package.json").read_text())
        manifest.update(name="@fixture/bot-vm-ops", version="0.1.0")
        (self.main / "package.json").write_text(json.dumps(manifest))
        self.native = self.main / "node_modules/@fixture/bot-vm-ops-linux-x64"
        (self.native / "bin").mkdir(parents=True)
        (self.native / "package.json").write_text(json.dumps({"version": "0.1.0"}))
        (self.native / "bin/bot-vm-ops").write_text("#!/bin/sh\nexit 0\n")
        (self.native / "bin/bot-vm-ops").chmod(0o755)
        tools = self.root / "tools"
        tools.mkdir()
        fake = tools / "npm"
        fake.write_text(f"#!{sys.executable}\n" + '''import json, os, pathlib, sys
args = sys.argv[1:]
with open(os.environ['TASK_CALLS'], 'a') as log: log.write(json.dumps(args) + '\\n')
if args[0] == 'view': print(json.dumps(os.environ.get('TASK_LATEST', '0.2.0')))
else:
    if os.environ.get('TASK_FAIL'):
        print('fixture installation failure', file=sys.stderr)
        sys.exit(1)
    version = args[-1].rsplit('@', 1)[1]
    for name in ('TASK_MANIFEST', 'TASK_NATIVE'):
        file = pathlib.Path(os.environ[name]); data = json.loads(file.read_text())
        data['version'] = version; file.write_text(json.dumps(data))
    print('npm installation log')
''')
        fake.chmod(0o755)
        preload = self.root / "platform.cjs"
        preload.write_text("Object.defineProperty(process, 'platform', {value: 'linux'}); Object.defineProperty(process, 'arch', {value: 'x64'});\n")
        self.calls = self.root / "calls"
        self.env = dict(os.environ, PATH=f"{tools}{os.pathsep}{os.environ['PATH']}", NODE_OPTIONS=f"--require={preload}",
                        TASK_CALLS=str(self.calls), TASK_MANIFEST=str(self.main / "package.json"),
                        TASK_NATIVE=str(self.native / "package.json"))

    def update(self, *args):
        return subprocess.run(["sh", str(self.main / "bin/bot-vm-ops"), "update", *args, "--json"],
                              env=self.env, capture_output=True, text=True, timeout=15)

    def test_check_does_not_install_and_update_uses_same_prefix_and_exact_version(self):
        sentinel = self.root / "history.fixture"
        sentinel.write_text("keep")
        check = self.update("--check")
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertTrue(json.loads(check.stdout)["data"]["update_available"])
        self.assertEqual(json.loads((self.main / "package.json").read_text())["version"], "0.1.0")
        result = self.update()
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)["data"]
        self.assertTrue(data["updated"])
        self.assertTrue(data["restart_required"])
        self.assertEqual(sentinel.read_text(), "keep")
        command = json.loads(self.calls.read_text().splitlines()[-1])
        self.assertEqual(command, ["install", "--global", "--prefix", str(self.prefix), "--include=optional",
                                  "--ignore-scripts", "--no-audit", "--no-fund", "@fixture/bot-vm-ops@0.2.0"])
        self.assertIn("npm installation log", result.stderr)

    def test_equal_or_older_latest_never_downgrades(self):
        for version in ("0.1.0", "0.0.9"):
            self.env["TASK_LATEST"] = version
            result = self.update()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(json.loads(result.stdout)["data"]["updated"])
        self.assertTrue(all(json.loads(line)[0] == "view" for line in self.calls.read_text().splitlines()))

    def test_failure_has_json_error_and_does_not_claim_update(self):
        self.env["TASK_FAIL"] = "1"
        result = self.update("--version", "0.2.0")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertEqual(json.loads(result.stderr)["error"]["code"], "update_failed")
        self.assertEqual(json.loads((self.main / "package.json").read_text())["version"], "0.1.0")

    def test_invalid_version_never_invokes_npm(self):
        for version in ("latest;touch file", "../other", "0.2.0-rc1", "--json"):
            result = self.update("--version", version)
            self.assertEqual(result.returncode, 1)
            self.assertFalse(self.calls.exists())


if __name__ == "__main__":
    unittest.main()
