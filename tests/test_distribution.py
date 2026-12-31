"""Offline distribution tests; fake payloads do not prove Linux runtime support."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("prepare_release", ROOT / "scripts/prepare_release.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


def executable(path, content):
    path.write_text(content)
    path.chmod(0o755)


def elf(path, machine, interpreter=False):
    """Format-only fixture, deliberately not an executable application."""
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    header = struct.pack("<HHIQQQIHHHHHH", 2, machine, 1, 0, 64, 0, 0, 64, 56, 1, 0, 0, 0)
    segment = struct.pack("<IIQQQQQQ", 3 if interpreter else 1, 5, 0, 0, 0, 120, 120, 4096)
    path.write_bytes(ident + header + segment)


class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.assets = self.root / "assets"
        self.assets.mkdir()
        self.bin_dir = self.root / "install with spaces/bin"
        self.tools = self.root / "tools"
        self.tools.mkdir()
        executable(self.tools / "uname", '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac\n')
        self.env = dict(os.environ, PATH=f"{self.tools}{os.pathsep}{os.environ['PATH']}")
        self.asset = self.assets / "bot-vm-ops-v0.1.0-linux-x86_64"
        self.asset.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
        self.hash = hashlib.sha256(self.asset.read_bytes()).hexdigest()
        self.checksums = self.assets / "SHA256SUMS"
        self.checksums.write_text(f"{self.hash}  {self.asset.name}\n")

    def install(self, *extra):
        return subprocess.run(["sh", str(ROOT / "scripts/install.sh"), "--version", "0.1.0", "--asset-dir", str(self.assets), "--bin-dir", str(self.bin_dir), *extra], env=self.env, capture_output=True, text=True, timeout=15)

    def test_install_and_upgrade_preserve_data(self):
        config = self.root / "config.toml"
        config.write_text("keep me")
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        target = self.bin_dir / "bot-vm-ops"
        self.assertEqual(target.read_bytes(), self.asset.read_bytes())
        run = subprocess.run([str(target), "serve", "a path with spaces"], capture_output=True, text=True, timeout=10)
        self.assertEqual(run.stdout, "serve\na path with spaces\n")
        self.asset.write_text("#!/bin/sh\nexit 42\n")
        self.checksums.write_text(f"{hashlib.sha256(self.asset.read_bytes()).hexdigest()}  {self.asset.name}\n")
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(config.read_text(), "keep me")
        self.assertEqual(subprocess.run([str(target)], timeout=10).returncode, 42)
        self.assertEqual(list(self.bin_dir.glob(".bot-vm-ops-install.*")), [])

    def test_bad_checksum_keeps_previous_binary(self):
        self.assertEqual(self.install().returncode, 0)
        target = self.bin_dir / "bot-vm-ops"
        original = target.read_bytes()
        self.asset.write_text("corrupted download")
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertEqual(target.read_bytes(), original)

    def test_checksum_entry_must_be_unique_and_valid(self):
        for content in ("", f"{self.hash}  {self.asset.name}\n" * 2, f"{'z' * 64}  {self.asset.name}\n", f"{self.hash}  {self.asset.name} extra\n"):
            with self.subTest(content=content):
                self.checksums.write_text(content)
                self.assertNotEqual(self.install().returncode, 0)
                self.assertFalse(self.bin_dir.exists())

    def test_cannot_overwrite_npm_symlink(self):
        self.bin_dir.mkdir(parents=True)
        other = self.root / "other"
        other.write_text("untouched")
        (self.bin_dir / "bot-vm-ops").symlink_to(other)
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(other.read_text(), "untouched")

    def test_cannot_replace_directory(self):
        (self.bin_dir / "bot-vm-ops").mkdir(parents=True)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("not a regular file", result.stderr)

    def test_unsupported_host_and_invalid_version_do_not_install(self):
        for answer in ("Darwin", "mips"):
            executable(self.tools / "uname", f"#!/bin/sh\necho {answer}\n")
            self.assertNotEqual(self.install().returncode, 0)
            self.assertFalse(self.bin_dir.exists())
        self.assertNotEqual(self.install("--version", "../latest").returncode, 0)

    def test_arm64_asset_selection(self):
        executable(self.tools / "uname", '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo aarch64 ;; esac\n')
        arm = self.assets / "bot-vm-ops-v0.1.0-linux-aarch64"
        arm.write_text("ARM payload")
        self.checksums.write_text(f"{hashlib.sha256(arm.read_bytes()).hexdigest()}  {arm.name}\n")
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.bin_dir / "bot-vm-ops").read_text(), "ARM payload")

    def test_requires_https_for_network_install(self):
        result = subprocess.run(["sh", str(ROOT / "scripts/install.sh"), "--version", "0.1.0", "--base-url", "http://example.invalid", "--bin-dir", str(self.bin_dir)], env=self.env, capture_output=True, text=True, timeout=15)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("HTTPS", result.stderr)
        self.assertFalse(self.bin_dir.exists())

    def test_failed_download_keeps_previous_binary(self):
        self.assertEqual(self.install().returncode, 0)
        original = (self.bin_dir / "bot-vm-ops").read_bytes()
        executable(self.tools / "curl", "#!/bin/sh\nexit 7\n")
        result = subprocess.run(["sh", str(ROOT / "scripts/install.sh"), "--version", "0.1.0", "--base-url", "https://example.invalid", "--bin-dir", str(self.bin_dir)], env=self.env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 7)
        self.assertEqual((self.bin_dir / "bot-vm-ops").read_bytes(), original)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-release-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.x64 = self.root / "x64"
        self.arm = self.root / "arm"
        elf(self.x64, 62)
        elf(self.arm, 183)
        self.output = self.root / "release"

    def prepare(self, *extra):
        return subprocess.run([shutil.which("python3"), str(ROOT / "scripts/prepare_release.py"), "--version", "0.1.0", "--base-url", "https://example.invalid/releases/download", "--linux-x86_64", str(self.x64), "--linux-aarch64", str(self.arm), "--output", str(self.output), *extra], capture_output=True, text=True, timeout=15)

    def test_prepares_assets_exact_dependencies_and_private_packages(self):
        result = self.prepare("--package-name", "@example/bot-vm-ops")
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads((self.output / "npm/bot-vm-ops/package.json").read_text())
        self.assertEqual(manifest["optionalDependencies"], {"@example/bot-vm-ops-linux-x64": "0.1.0", "@example/bot-vm-ops-linux-arm64": "0.1.0"})
        self.assertTrue(manifest["private"])
        self.assertNotIn("scripts", manifest)
        for line in (self.output / "assets/SHA256SUMS").read_text().splitlines():
            digest, name = line.split()
            self.assertEqual(digest, hashlib.sha256((self.output / "assets" / name).read_bytes()).hexdigest())
        installer = (self.output / "assets/install.sh").read_text()
        self.assertIn("version='0.1.0'", installer)
        self.assertIn("base_url='https://example.invalid/releases/download'", installer)
        self.assertNotEqual(self.prepare().returncode, 0)

    def test_public_grok_instructions_copy_binary_out_of_node_modules(self):
        notices = self.root / "notices.txt"
        notices.write_text("Third-party licenses\n")
        result = self.prepare("--package-name", "@example/bot-vm-ops", "--npm-public",
                              "--repository", "https://github.com/example/bot-vm-ops",
                              "--notices", str(notices))
        self.assertEqual(result.returncode, 0, result.stderr)
        readme = (self.output / "npm/bot-vm-ops/README.md").read_text()
        self.assertIn("$HOME/.local/share/bot-vm-ops/bin/bot-vm-ops", readme)
        self.assertIn("node_modules/@example/bot-vm-ops/resolve-binary.cjs", readme)
        self.assertNotIn("$HOME/.local/share/bot-vm-ops/npm/bin/bot-vm-ops", readme)
        self.assertNotIn("/workspace/bot-vm-ops", readme)

    def test_rejects_wrong_architecture_and_dynamic_loader(self):
        for machine, interpreter in ((183, False), (62, True)):
            elf(self.x64, machine, interpreter)
            self.assertNotEqual(self.prepare().returncode, 0)
            self.assertFalse(self.output.exists())

    def test_rejects_truncated_binary_and_unsafe_url(self):
        self.x64.write_bytes(b"\x7fELF")
        self.assertNotEqual(self.prepare().returncode, 0)
        elf(self.x64, 62)
        for url in ("http://example.invalid", "https://example.invalid/'bad", "https://user:password@example.invalid"):
            self.assertNotEqual(self.prepare("--base-url", url).returncode, 0)
        self.assertFalse(self.output.exists())


@unittest.skipUnless(shutil.which("node"), "Node required for npm launcher tests")
class NpmLauncherTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-npm-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.main = self.root / "package with spaces"
        shutil.copytree(ROOT / "packaging/npm", self.main)
        self.dependency = self.main / "node_modules/bot-vm-ops-linux-x64"
        (self.dependency / "bin").mkdir(parents=True)
        (self.dependency / "package.json").write_text(json.dumps(dict(name="bot-vm-ops-linux-x64", version="0.0.0-development")))
        self.binary = self.dependency / "bin/bot-vm-ops"
        executable(self.binary, '#!/bin/sh\nprintf "%s\\n" "$@"\nexit 42\n')
        # Simulation is confined to the child Node process; no Linux claim.
        self.preload = self.root / "platform.cjs"
        self.preload.write_text("Object.defineProperty(process, 'platform', {value: 'linux'}); Object.defineProperty(process, 'arch', {value: 'x64'});\n")
        self.tools = self.root / "tools"
        self.tools.mkdir()
        executable(self.tools / "node", f'#!/bin/sh\nexec "{shutil.which("node")}" --require "{self.preload}" "$@"\n')
        self.env = dict(os.environ, PATH=f"{self.tools}{os.pathsep}{os.environ['PATH']}")

    def launch(self, *args):
        return subprocess.run(["sh", str(self.main / "bin/bot-vm-ops"), *args], env=self.env, capture_output=True, text=True, timeout=15)

    def test_argument_and_exit_code_passthrough(self):
        result = self.launch("serve", "space and 'quote'", "$(not-a-command)")
        self.assertEqual(result.returncode, 42, result.stderr)
        self.assertEqual(result.stdout, "serve\nspace and 'quote'\n$(not-a-command)\n")

    def test_symlink_and_signal_passthrough(self):
        link = self.tools / "bot-vm-ops"
        link.symlink_to(os.path.relpath(self.main / "bin/bot-vm-ops", self.tools))
        executable(self.binary, '#!/bin/sh\nkill -TERM "$$"\n')
        result = subprocess.run(["sh", str(link)], env=self.env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, -15)

    def test_missing_or_mismatched_platform_package_fails_clearly(self):
        (self.dependency / "package.json").write_text(json.dumps(dict(version="9.9.9")))
        result = self.launch()
        self.assertIn("version mismatch", result.stderr)
        self.assertEqual(result.returncode, 1)
        shutil.rmtree(self.dependency)
        result = self.launch()
        self.assertIn("optional dependencies", result.stderr)
        self.assertEqual(result.returncode, 1)

    def test_unsupported_os_is_reported(self):
        self.preload.write_text("Object.defineProperty(process, 'platform', {value: 'darwin'});\n")
        result = self.launch()
        self.assertIn("unsupported platform", result.stderr)
        self.assertEqual(result.returncode, 1)

    @unittest.skipUnless(shutil.which("npm"), "npm required for package installation smoke test")
    def test_real_offline_npm_pack_install_and_uninstall(self):
        manifest = json.loads((self.main / "package.json").read_text())
        manifest["optionalDependencies"] = {"bot-vm-ops-linux-x64": manifest["version"]}
        (self.main / "package.json").write_text(json.dumps(manifest))
        cache = self.root / "npm-cache"

        def npm(arguments, cwd):
            result = subprocess.run([shutil.which("npm"), *arguments, "--cache", str(cache)], cwd=cwd, capture_output=True, text=True, timeout=45)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            return result

        archives = []
        for package in (self.dependency, self.main):
            result = npm(["pack", "--json", "--offline", "--ignore-scripts", "--pack-destination", str(self.root)], package)
            archives.append(str(self.root / json.loads(result.stdout)[0]["filename"]))
        install = self.root / "npm installation"
        # --force only permits Linux package metadata on this macOS test host.
        npm(["install", "--prefix", str(install), "--offline", "--ignore-scripts", "--force", "--no-audit", "--no-fund", "--package-lock=false", *archives], self.root)
        command = install / "node_modules/.bin/bot-vm-ops"
        result = subprocess.run([str(command), "space argument"], env=self.env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 42, result.stderr)
        self.assertEqual(result.stdout, "space argument\n")
        history = install / "history.sqlite"
        history.write_text("preserve")
        npm(["uninstall", "--prefix", str(install), "--offline", "--ignore-scripts", "--no-audit", "--no-fund", "bot-vm-ops", "bot-vm-ops-linux-x64"], self.root)
        self.assertFalse(command.exists())
        self.assertEqual(history.read_text(), "preserve")


@unittest.skipUnless(shutil.which("node"), "Node required for workspace installer tests")
class WorkspaceInstallerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-workspace-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "bot-vm-ops with spaces"
        self.root.mkdir()
        for name in ("install-bin.sh", "run.sh"):
            shutil.copyfile(ROOT / name, self.root / name)
        self.npm = self.root / "tools/npm"
        self.npm.parent.mkdir()
        self.native = self.root / "native binary"
        executable(self.native, '#!/bin/sh\nprintf "%s\\n" "$@"\n')
        resolver = self.root / "resolver.cjs"
        resolver.write_text(f"process.stdout.write({json.dumps(str(self.native))});\n")
        self.npm.write_text(
            "#!/bin/sh\n"
            "set -eu\n"
            "[ \"$1\" = install ] || exit 8\n"
            "shift\n"
            "prefix=''\n"
            "while [ \"$#\" -gt 0 ]; do\n"
            "  case \"$1\" in\n"
            "    --prefix) prefix=$2; shift 2 ;;\n"
            "    *) shift ;;\n"
            "  esac\n"
            "done\n"
            "mkdir -p \"$prefix/node_modules/@chufa/bot-vm-ops\"\n"
            f"cp {json.dumps(str(resolver))} \"$prefix/node_modules/@chufa/bot-vm-ops/resolve-binary.cjs\"\n"
        )
        self.npm.chmod(0o755)
        self.env = dict(os.environ, PATH=f"{self.npm.parent}{os.pathsep}{os.environ['PATH']}")

    def test_copy_survives_node_modules_restore_and_run_forwards_arguments(self):
        installed = subprocess.run(["sh", str(self.root / "install-bin.sh")], env=self.env,
                                   capture_output=True, text=True, timeout=20)
        self.assertEqual(installed.returncode, 0, installed.stderr)
        stable_binary = self.root / "bin/bot-vm-ops"
        self.assertEqual(stable_binary.read_bytes(), self.native.read_bytes())

        shutil.rmtree(self.root / "npm/node_modules")
        launched = subprocess.run(["sh", str(self.root / "run.sh"), "--token-file", "path with spaces"],
                                  capture_output=True, text=True, timeout=10)
        self.assertEqual(launched.returncode, 0, launched.stderr)
        self.assertEqual(launched.stdout, "serve\n--token-file\npath with spaces\n")

    def test_install_failure_does_not_replace_existing_binary(self):
        installed = subprocess.run(["sh", str(self.root / "install-bin.sh")], env=self.env,
                                   capture_output=True, text=True, timeout=20)
        self.assertEqual(installed.returncode, 0, installed.stderr)
        stable_binary = self.root / "bin/bot-vm-ops"
        original = stable_binary.read_bytes()
        self.npm.write_text("#!/bin/sh\nexit 9\n")
        self.npm.chmod(0o755)
        failed = subprocess.run(["sh", str(self.root / "install-bin.sh"), "0.3.1"], env=self.env,
                                capture_output=True, text=True, timeout=20)
        self.assertEqual(failed.returncode, 9)
        self.assertEqual(stable_binary.read_bytes(), original)

    def test_run_reports_missing_durable_binary(self):
        result = subprocess.run(["sh", str(self.root / "run.sh")], capture_output=True, text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("install-bin.sh", result.stderr)


if __name__ == "__main__":
    unittest.main()
