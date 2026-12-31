"""Release boundaries; these tests do not substitute for native Linux checks."""
import importlib.util
import io
from email.message import Message
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
import urllib.error

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("release_version", ROOT / "scripts/release_version.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
monitor_spec = importlib.util.spec_from_file_location("smoke_monitor", ROOT / "scripts/smoke_monitor.py")
monitor = importlib.util.module_from_spec(monitor_spec)
monitor_spec.loader.exec_module(monitor)


class FixtureOpener:
    def __init__(self, responses):
        self.responses = responses

    def open(self, url, timeout):
        if url not in self.responses:
            raise urllib.error.URLError("fixture asset missing")
        content_type, content = self.responses[url]
        result = io.BytesIO(content)
        result.headers = Message()
        result.headers["Content-Type"] = content_type
        return result


class DetachedWebTests(unittest.TestCase):
    def test_page_and_referenced_resources_are_required(self):
        base = "http://127.0.0.1:12345"
        page = b'<script type="module" src="/assets/app.js"></script><link rel="stylesheet" href="/assets/app.css">'
        responses = {base + "/": ("text/html", page), base + "/assets/app.js": ("text/javascript", b"app"),
                     base + "/assets/app.css": ("text/css", b"style")}
        self.assertEqual(monitor.check_embedded_web(FixtureOpener(responses), base), ["/assets/app.css", "/assets/app.js"])
        del responses[base + "/assets/app.js"]
        with self.assertRaises(urllib.error.URLError):
            monitor.check_embedded_web(FixtureOpener(responses), base)
        responses[base + "/assets/app.js"] = ("text/html", b"fallback page")
        with self.assertRaisesRegex(RuntimeError, "invalid embedded asset"):
            monitor.check_embedded_web(FixtureOpener(responses), base)

    def test_rejects_remote_assets_before_requesting_them(self):
        base = "http://127.0.0.1:12345"
        page = b'<script src="/assets/app.js"></script><script src="https://example.invalid/remote.js"></script>'
        with self.assertRaisesRegex(RuntimeError, "not remote"):
            monitor.check_embedded_web(FixtureOpener({base + "/": ("text/html", page),
                                                     base + "/assets/app.js": ("text/javascript", b"app")}), base)


class ReleaseVersionTests(unittest.TestCase):
    def test_exact_matching_tag(self):
        self.assertEqual(release.release_version("v0.1.0", {"package": {"version": "0.1.0"}}), "0.1.0")

    def test_wrong_version_cannot_label_a_different_binary(self):
        with self.assertRaisesRegex(ValueError, "does not match"):
            release.release_version("v0.2.0", {"package": {"version": "0.1.0"}})

    def test_rejects_unsupported_or_injected_tags(self):
        for tag in ("0.1.0", "v01.1.0", "v0.1.0-rc1", "v0.1.0\n", "v0.1.0\nversion=bad", "v０.1.0"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.release_version(tag, {"package": {"version": "0.1.0"}})

    def test_invalid_build_target_fails_before_toolchain_or_build(self):
        for arguments in (["--target", "../../other"], ["--target"], ["--other", "x86_64-unknown-linux-musl"]):
            with self.subTest(arguments=arguments):
                result = subprocess.run(["sh", str(ROOT / "scripts/build_linux.sh"), *arguments],
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 2)
                self.assertTrue(result.stderr)

    def test_build_selects_only_requested_target_and_default_selects_both(self):
        with tempfile.TemporaryDirectory(prefix="bot-vm-ops-build-test-") as temporary:
            root = Path(temporary)
            host = "test-host"
            linker = root / "lib/rustlib" / host / "bin/rust-lld"
            linker.parent.mkdir(parents=True)
            linker.write_text("#!/bin/sh\nexit 0\n")
            linker.chmod(0o755)
            rustc = root / "rustc"
            rustc.write_text('#!/bin/sh\ncase "$1" in --print) printf "%s\\n" "$TASK_SYSROOT" ;; -vV) echo "host: test-host" ;; esac\n')
            rustc.chmod(0o755)
            cargo = root / "cargo"
            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$TASK_BUILD_CALLS"\n')
            cargo.chmod(0o755)
            calls = root / "calls"
            env = dict(os.environ, PATH=f"{root}{os.pathsep}{os.environ['PATH']}",
                       TASK_SYSROOT=str(root), TASK_BUILD_CALLS=str(calls), BOT_VM_LEAN_BUILD="0",
                       CC_x86_64_unknown_linux_musl="fixture-x86_64-musl-cc",
                       CC_aarch64_unknown_linux_musl="fixture-aarch64-musl-cc")
            for arguments, targets in ((["--target", "aarch64-unknown-linux-musl"], ["aarch64-unknown-linux-musl"]),
                                       ([], ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"])):
                with self.subTest(arguments=arguments):
                    calls.unlink(missing_ok=True)
                    result = subprocess.run(["sh", str(ROOT / "scripts/build_linux.sh"), *arguments],
                                            env=env, capture_output=True, text=True, timeout=5)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(calls.read_text().splitlines(),
                                     [command for target in targets for command in
                                      (f"check --offline --locked --all-targets --target {target}",
                                       f"build --offline --locked --release --target {target}")])


if __name__ == "__main__":
    unittest.main()
