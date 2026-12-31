"""CI runner selection and host-tool bootstrap. These tests do not install packages."""
from pathlib import Path
import os
import stat
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github/workflows"
SELF_HOSTED = "self-hosted"
HOSTED_X64 = "ubuntu-latest"
HOSTED_ARM = "ubuntu-24.04-arm"


def executable(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)
    path.chmod(0o755)


class WorkflowTests(unittest.TestCase):
    def test_ci_and_release_do_not_use_self_hosted_runners(self):
        for name in ("check.yml", "linux.yml", "release.yml"):
            text = (WORKFLOWS / name).read_text()
            with self.subTest(name=name):
                self.assertNotIn(SELF_HOSTED, text)
                self.assertNotIn("grokbot", text)
                self.assertIn(HOSTED_X64, text)

    def test_linux_matrix_uses_github_hosted_native_runners(self):
        text = (WORKFLOWS / "linux.yml").read_text()
        self.assertIn("architecture: x86_64", text)
        self.assertIn("target: x86_64-unknown-linux-musl", text)
        self.assertIn("architecture: aarch64", text)
        self.assertIn("target: aarch64-unknown-linux-musl", text)
        self.assertIn(f"runner: {HOSTED_X64}", text)
        self.assertIn(f"runner: {HOSTED_ARM}", text)
        self.assertIn("runs-on: ${{ matrix.runner }}", text)
        self.assertIn("--elf-only", text)
        self.assertIn("scripts/ensure_linux_cc.sh --host-cc", text)
        self.assertIn("actions/cache@v4", text)

    def test_check_keeps_pull_request_dispatch_and_main_push_only(self):
        text = (WORKFLOWS / "check.yml").read_text()
        self.assertIn("pull_request:", text)
        self.assertIn("workflow_dispatch:", text)
        self.assertIn("branches: [main]", text)
        self.assertNotIn("branches: ['**']", text)
        self.assertIn("github.head_ref || github.ref_name", text)
        self.assertIn("cancel-in-progress: true", text)
        self.assertIn("github.ref == 'refs/heads/main'", text)
        self.assertIn("scripts/ensure_linux_cc.sh --target x86_64-unknown-linux-musl", text)
        self.assertNotIn(SELF_HOSTED, text)
        self.assertIn(f"runs-on: {HOSTED_X64}", text)

    def test_reusable_linux_workflow_does_not_cancel_callers(self):
        text = (WORKFLOWS / "linux.yml").read_text()
        self.assertNotIn("\nconcurrency:", "\n" + text)

    def test_release_keeps_tag_trusted_publishing_and_github_release(self):
        text = (WORKFLOWS / "release.yml").read_text()
        self.assertIn("tags: ['v*']", text)
        self.assertIn("id-token: write", text)
        self.assertIn("gh release create", text)
        self.assertIn("scripts/ensure_gh.sh", text)
        self.assertIn("npm-install-x86_64", text)
        self.assertIn("npm-registry-x86_64", text)
        self.assertIn("environment: release", text)
        self.assertNotIn(SELF_HOSTED, text)
        self.assertIn("group: release-${{ github.ref }}", text)
        self.assertIn("cancel-in-progress: false", text)
        self.assertNotIn("cancel-in-progress: true", text)
        self.assertNotIn("/workspace/bot-vm-ops", text)
        self.assertNotIn("pull_request:", text)


class EnsureLinuxCcTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-cc-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        executable(self.bin / "uname", "#!/bin/sh\nprintf '%s\\n' x86_64\n")
        self.sudo_log = self.root / "sudo.log"
        self.curl_log = self.root / "curl.log"
        executable(self.bin / "sudo", f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{self.sudo_log}"\nexit 1\n')
        executable(self.bin / "curl", f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{self.curl_log}"\nexit 1\n')
        self.github_path = self.root / "github-path"
        self.host_bin = self.root / "host-bin"
        self.host_bin.mkdir()
        for name in ("mktemp", "mkdir", "rm", "tar", "chmod", "cp", "mv", "cat", "tr", "basename", "dirname"):
            source = Path("/usr/bin") / name
            if not source.exists():
                source = Path("/bin") / name
            if source.exists():
                (self.host_bin / name).symlink_to(source)
        self.env = dict(os.environ)
        self.env["PATH"] = str(self.bin)
        self.env["HOME"] = str(self.root / "home")
        self.env["MUSL_CROSS_ROOT"] = str(self.root / "musl")
        self.env["GITHUB_PATH"] = str(self.github_path)
        self.env.pop("CC", None)

    def run_script(self, *args, path_suffix=""):
        env = dict(self.env)
        if path_suffix:
            env["PATH"] = str(self.bin) + os.pathsep + path_suffix
        return subprocess.run(
            ["/bin/sh", str(ROOT / "scripts/ensure_linux_cc.sh"), *args],
            env=env, capture_output=True, text=True, timeout=10,
        )

    def test_present_prefixed_compiler_skips_sudo_and_download(self):
        executable(self.bin / "x86_64-linux-musl-gcc", "#!/bin/sh\nexit 0\n")
        executable(self.bin / "cc", "#!/bin/sh\nexit 0\n")
        result = self.run_script("--target", "x86_64-unknown-linux-musl", "--host-cc")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("musl=present tool=x86_64-linux-musl-gcc", result.stdout)
        self.assertFalse(self.sudo_log.exists())
        self.assertFalse(self.curl_log.exists())
        self.assertFalse(self.github_path.exists())

    def test_native_musl_gcc_counts_only_for_the_host_architecture(self):
        executable(self.bin / "musl-gcc", "#!/bin/sh\nexit 0\n")
        native = self.run_script("--target", "x86_64-unknown-linux-musl")
        self.assertEqual(native.returncode, 0, native.stderr)
        self.assertIn("musl=present tool=musl-gcc", native.stdout)
        cross = self.run_script("--dry-run", "--target", "aarch64-unknown-linux-musl")
        self.assertEqual(cross.returncode, 0, cross.stderr)
        self.assertIn("musl=missing action=download triple=aarch64-linux-musl", cross.stdout)
        self.assertNotIn("musl=present", cross.stdout)
        self.assertFalse(self.curl_log.exists())

    def test_cached_cross_compiler_is_added_to_github_path(self):
        compiler = self.root / "musl/aarch64-linux-musl-cross/bin/aarch64-linux-musl-gcc"
        executable(compiler, "#!/bin/sh\nexit 0\n")
        result = self.run_script("--target", "aarch64-unknown-linux-musl")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("musl=cache", result.stdout)
        self.assertIn(str(compiler.parent), self.github_path.read_text())
        self.assertFalse(self.sudo_log.exists())
        self.assertFalse(self.curl_log.exists())

    def test_dry_run_plans_apt_or_download_without_invoking_them(self):
        result = self.run_script("--dry-run", "--host-cc", "--target", "x86_64-unknown-linux-musl")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("musl=missing action=apt-or-download package=musl-tools triple=x86_64-linux-musl", result.stdout)
        self.assertIn("host_cc=missing action=apt package=build-essential", result.stdout)
        self.assertFalse(self.sudo_log.exists())
        self.assertFalse(self.curl_log.exists())

    def test_missing_passwordless_sudo_skips_apt_and_stops_before_a_failed_download(self):
        result = self.run_script(
            "--target", "x86_64-unknown-linux-musl",
            path_suffix=str(self.host_bin),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("passwordless sudo unavailable; skipped apt", result.stderr)
        self.assertNotIn("apt-get", self.sudo_log.read_text())
        self.assertIn("musl.cc", self.curl_log.read_text())

    def test_unsupported_target_exits_before_any_install(self):
        result = self.run_script("--target", "riscv64-unknown-linux-gnu")
        self.assertEqual(result.returncode, 2)
        self.assertFalse(self.sudo_log.exists())


class EnsureUserToolTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-user-tool-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.curl_log = self.root / "curl.log"
        executable(self.bin / "curl", f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{self.curl_log}"\nexit 1\n')
        self.github_path = self.root / "github-path"
        self.env = dict(os.environ)
        self.env["PATH"] = str(self.bin)
        self.env["HOME"] = str(self.root / "home")
        self.env["GITHUB_PATH"] = str(self.github_path)
        self.env.pop("CARGO_HOME", None)
        self.env.pop("RUSTUP_HOME", None)

    def run_script(self, name, extra_env=None):
        env = dict(self.env)
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            ["/bin/sh", str(ROOT / "scripts" / name)],
            env=env, capture_output=True, text=True, timeout=10,
        )

    def test_existing_rustup_and_gh_skip_download(self):
        executable(self.bin / "rustup", "#!/bin/sh\nprintf '%s\\n' 'rustup 1'\n")
        executable(self.bin / "gh", "#!/bin/sh\nprintf '%s\\n' 'gh version 1'\n")
        rustup = self.run_script("ensure_rustup.sh")
        gh = self.run_script("ensure_gh.sh")
        self.assertEqual(rustup.returncode, 0, rustup.stderr)
        self.assertEqual(gh.returncode, 0, gh.stderr)
        self.assertIn("status=present", rustup.stdout)
        self.assertIn("status=present", gh.stdout)
        self.assertFalse(self.curl_log.exists())

    def test_cached_rustup_and_gh_are_exported_without_download(self):
        executable(self.root / "home/.cargo/bin/rustup", "#!/bin/sh\nexit 0\n")
        executable(self.root / "home/.local/bin/gh", "#!/bin/sh\nexit 0\n")
        rustup = self.run_script("ensure_rustup.sh")
        gh = self.run_script("ensure_gh.sh")
        self.assertEqual(rustup.returncode, 0, rustup.stderr)
        self.assertEqual(gh.returncode, 0, gh.stderr)
        self.assertIn("status=cache", rustup.stdout)
        self.assertIn("status=cache", gh.stdout)
        exported = self.github_path.read_text()
        self.assertIn(str(self.root / "home/.cargo/bin"), exported)
        self.assertIn(str(self.root / "home/.local/bin"), exported)
        self.assertFalse(self.curl_log.exists())

    def test_dry_run_reports_missing_user_tools(self):
        rustup = self.run_script("ensure_rustup.sh", {"ENSURE_RUSTUP_DRY_RUN": "1"})
        gh = self.run_script("ensure_gh.sh", {"ENSURE_GH_DRY_RUN": "1", "GH_VERSION": "2.103.0"})
        self.assertEqual(rustup.returncode, 0, rustup.stderr)
        self.assertEqual(gh.returncode, 0, gh.stderr)
        self.assertIn("status=missing", rustup.stdout)
        self.assertIn("status=missing version=2.103.0", gh.stdout)
        self.assertFalse(self.curl_log.exists())
        self.assertFalse((self.root / "home/.cargo/bin/rustup").exists())


class ScriptModeTests(unittest.TestCase):
    def test_bootstrap_scripts_are_executable(self):
        for name in ("ensure_linux_cc.sh", "ensure_rustup.sh", "ensure_gh.sh"):
            mode = (ROOT / "scripts" / name).stat().st_mode
            self.assertTrue(mode & stat.S_IXUSR, name)


if __name__ == "__main__":
    unittest.main()
