"""Behavior tests for stage detection, command failures and frontend build ordering."""
import argparse
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("verify", Path(__file__).resolve().parents[1] / "scripts/verify.py")
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)


class VerifyTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ("AGENTS.md", "design.md", "docs/dev/engineering.md", "references/README.md",
                     "Makefile", "scripts/verify.py", "tests/test_verify.py"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("# Fixture\n")
        self.manifest = dict(repositories=[dict(name="sample", path="references/sample", commit="a" * 40,
                                               url="https://example.org/sample.git", license="MIT")])
        self.write_manifest()

    def write_manifest(self):
        (self.root / "references/manifest.json").write_text(json.dumps(self.manifest))

    def app(self, web=False):
        (self.root / "Cargo.toml").write_text('[package]\nname="fixture"\n')
        (self.root / "Cargo.lock").write_text("# fixture\n")
        (self.root / "rust-toolchain.toml").write_text('[toolchain]\nchannel="1.90.0"\n')
        if web:
            (self.root / "web").mkdir()
            (self.root / "web/package.json").write_text(json.dumps(dict(scripts={s: "fixture" for s in ("lint", "typecheck", "test", "build")})))
            (self.root / "web/package-lock.json").write_text("{}")

    def run_mode(self, mode="verify", require_app=False):
        args = argparse.Namespace(mode=mode, require_app=require_app, timeout=10)
        with contextlib.redirect_stdout(io.StringIO()):
            code = verify.run(args, self.root)
        reports = sorted((self.root / ".artifacts/verify").glob("*/report.json"))
        return code, json.loads(reports[-1].read_text())

    def test_foundation_reports_skip(self):
        with patch.object(verify.Runner, "command", autospec=True, side_effect=lambda runner, name, argv, cwd=None: runner.record(name, "pass", "fixture")):
            code, report = self.run_mode()
        self.assertEqual(code, 0)
        self.assertEqual(report["stage"], "foundation")
        self.assertEqual(report["checks"][-1]["status"], "skip")

    def test_strict_verify_and_build_reject_absent_application(self):
        with patch.object(verify.Runner, "command", return_value=True):
            code, report = self.run_mode(require_app=True)
            self.assertEqual(code, 1)
            self.assertEqual(report["checks"][-1]["status"], "fail")
            self.assertEqual(self.run_mode("build")[0], 1)

    def test_nonzero_command_retains_log_and_fails_report(self):
        with contextlib.redirect_stdout(io.StringIO()):
            runner = verify.Runner(self.root, "verify", 10)
            ok = runner.command("failure", [sys.executable, "-c", "print('regression evidence'); raise SystemExit(7)"])
            self.assertFalse(ok)
            self.assertEqual(runner.finish(), 1)
        report = json.loads((runner.output / "report.json").read_text())
        self.assertEqual(report["checks"][0]["exit_code"], 7)
        self.assertIn("regression evidence", (runner.output / "failure.log").read_text())

    def test_timeout_fails_and_retains_evidence(self):
        with contextlib.redirect_stdout(io.StringIO()):
            runner = verify.Runner(self.root, "verify", 1)
            self.assertFalse(runner.command("timeout", [sys.executable, "-c", "import time; time.sleep(10)"]))
            self.assertEqual(runner.finish(), 1)
        self.assertIn("timed out", (runner.output / "timeout.log").read_text())

    def test_missing_selftests_rejected(self):
        (self.root / "tests/test_verify.py").unlink()
        with self.assertRaisesRegex(ValueError, "missing tests/test_verify.py"):
            verify.check_repository(self.root)

    def test_missing_command_is_failure(self):
        with contextlib.redirect_stdout(io.StringIO()):
            runner = verify.Runner(self.root, "build", 10)
            self.assertFalse(runner.command("missing", [str(self.root / "absent-executable")]))
            self.assertEqual(runner.finish(), 1)

    def test_broken_local_link_fails(self):
        (self.root / "design.md").write_text("[missing](docs/missing.md)")
        with self.assertRaisesRegex(ValueError, "broken/outside"):
            verify.check_repository(self.root)

    def test_manifest_path_escape_is_rejected(self):
        self.manifest["repositories"][0]["path"] = "../../outside"
        self.write_manifest()
        with self.assertRaisesRegex(ValueError, "reference path"):
            verify.check_repository(self.root)

    def test_unpinned_toolchain_rejected(self):
        self.app()
        (self.root / "rust-toolchain.toml").write_text('[toolchain]\nchannel="stable"\n')
        with self.assertRaisesRegex(ValueError, "exact release"):
            verify.app_contract(self.root)

    def test_frontend_contract_requires_real_script_entrypoints(self):
        self.app(web=True)
        (self.root / "web/package.json").write_text('{"scripts":{"build":"fixture"}}')
        with self.assertRaisesRegex(ValueError, "non-interactive lint"):
            verify.app_contract(self.root)

    def test_release_build_orders_frontend_before_rust(self):
        self.app(web=True)
        commands = []
        def command(runner, name, argv, cwd=None):
            commands.append((name, argv))
            return runner.record(name, "pass", "fixture")
        with patch.object(verify.Runner, "command", autospec=True, side_effect=command):
            self.assertEqual(self.run_mode("build")[0], 0)
        self.assertEqual([c[0] for c in commands], ["web-build", "cargo-build"])
        self.assertIn("--locked", commands[-1][1])
        self.assertIn("--offline", commands[-1][1])

    def test_cli_verify_runs_rust_checks_and_propagates_test_failure(self):
        self.app()
        commands = []
        def command(runner, name, argv, cwd=None):
            commands.append(name)
            return runner.record(name, "fail" if name == "cargo-test" else "pass", "fixture")
        with patch.object(verify.Runner, "command", autospec=True, side_effect=command):
            code, report = self.run_mode(require_app=True)
        self.assertEqual(code, 1)
        self.assertEqual(commands, ["test-tools", "cargo-fmt", "cargo-clippy", "cargo-test"])
        self.assertEqual(report["stage"], "application")

    def test_frontend_only_does_not_skip_missing_rust(self):
        (self.root / "web").mkdir()
        with patch.object(verify.Runner, "command", return_value=True):
            code, report = self.run_mode()
        self.assertEqual(code, 1)
        self.assertEqual(report["stage"], "application")

    def test_local_toolchain_fallback_preserves_global_environment(self):
        local = self.root / ".cache/rust/cargo/bin"
        local.mkdir(parents=True)
        (local / "cargo").write_text("fixture")
        with patch.dict(verify.os.environ, {"PATH": "/fixture-no-global-tools"}, clear=True):
            env = verify.tool_environment(self.root)
            self.assertEqual(env["CARGO_HOME"], str(self.root / ".cache/rust/cargo"))
            self.assertEqual(env["RUSTUP_HOME"], str(self.root / ".cache/rust/rustup"))
            self.assertEqual(verify.os.environ["PATH"], "/fixture-no-global-tools")

    def test_frontend_build_failure_blocks_rust(self):
        self.app(web=True)
        commands = []
        def command(runner, name, argv, cwd=None):
            commands.append(name)
            return runner.record(name, "fail", "fixture failure")
        with patch.object(verify.Runner, "command", autospec=True, side_effect=command):
            code, report = self.run_mode("build")
        self.assertEqual(code, 1)
        self.assertEqual(commands, ["web-build"])
        self.assertEqual(report["checks"][-1]["status"], "skip")

    def test_frontend_lint_failure_does_not_block_rust_checks(self):
        # 回归：lint/typecheck/test 失败只记各自 fail，Rust 检查照常跑（只有 build 失败才 skip）。
        self.app(web=True)
        commands = []
        def command(runner, name, argv, cwd=None):
            commands.append(name)
            return runner.record(name, "fail" if name == "web-lint" else "pass", "fixture")
        with patch.object(verify.Runner, "command", autospec=True, side_effect=command):
            code, report = self.run_mode(require_app=True)
        self.assertEqual(code, 1)
        self.assertEqual(commands, ["test-tools", "web-lint", "web-typecheck", "web-test", "web-build",
                                    "cargo-fmt", "cargo-clippy", "cargo-test"])
        statuses = {c["name"]: c["status"] for c in report["checks"]}
        self.assertEqual(statuses["web-lint"], "fail")
        self.assertEqual(statuses["cargo-clippy"], "pass")
        self.assertEqual(statuses["cargo-test"], "pass")

    def test_verify_mode_frontend_build_failure_still_skips_rust(self):
        # verify 模式下 build 失败依然 skip Rust（Rust 嵌入 web/dist）。
        self.app(web=True)
        commands = []
        def command(runner, name, argv, cwd=None):
            commands.append(name)
            return runner.record(name, "fail" if name == "web-build" else "pass", "fixture")
        with patch.object(verify.Runner, "command", autospec=True, side_effect=command):
            code, report = self.run_mode(require_app=True)
        self.assertEqual(code, 1)
        self.assertEqual(commands, ["test-tools", "web-lint", "web-typecheck", "web-test", "web-build", "cargo-fmt"])
        self.assertEqual(report["checks"][-1]["status"], "skip")

    def test_missing_upstream_checkout_fails_explicit_audit(self):
        code, report = self.run_mode("refs")
        self.assertEqual(code, 1)
        self.assertEqual(report["checks"][-1]["status"], "fail")


class LinuxBuildToolTests(unittest.TestCase):
    target = "x86_64-unknown-linux-musl"
    cc_name = "CC_x86_64_unknown_linux_musl"

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.sysroot = self.root / "sysroot"
        linker = self.sysroot / "lib/rustlib/test-host/bin/rust-lld"
        linker.parent.mkdir(parents=True)
        linker.write_text("#!/bin/sh\nexit 0\n")
        linker.chmod(0o755)

        rustc = self.bin / "rustc"
        rustc.write_text(
            '#!/bin/sh\ncase "$1" in\n'
            '  --print) printf "%s\\n" "$TASK_SYSROOT" ;;\n'
            '  -vV) printf "%s\\n" "host: test-host" ;;\n'
            'esac\n'
        )
        rustc.chmod(0o755)

        cargo = self.bin / "cargo"
        cargo.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$*" >> "$TASK_BUILD_CALLS"\n'
            'if [ "${TASK_FAIL_STAGE:-}" = "$1" ]; then exit "$TASK_FAIL_CODE"; fi\n'
        )
        cargo.chmod(0o755)
        for utility in ("dirname", "sed", "tr", "printenv", "uname"):
            utility_path = Path("/usr/bin") / utility
            if utility_path.exists():
                (self.bin / utility).symlink_to(utility_path)

        self.calls = self.root / "calls"
        self.cc = self.bin / "fixture-musl-cc"
        self.cc.write_text("#!/bin/sh\nexit 0\n")
        self.cc.chmod(0o755)

    def run_build(self, *, fail_stage=None, fail_code=None, compiler=True):
        env = dict(os.environ)
        for name in ("CC", "AR", "TARGET_CC", "TARGET_AR", self.cc_name,
                     "AR_x86_64_unknown_linux_musl", "CC_aarch64_unknown_linux_musl",
                     "AR_aarch64_unknown_linux_musl"):
            env.pop(name, None)
        env.update({
            "PATH": str(self.bin),
            "TASK_SYSROOT": str(self.sysroot),
            "TASK_BUILD_CALLS": str(self.calls),
            "BOT_VM_LEAN_BUILD": "0",
        })
        if compiler:
            env[self.cc_name] = str(self.cc)
        if fail_stage is not None:
            env["TASK_FAIL_STAGE"] = fail_stage
            env["TASK_FAIL_CODE"] = str(fail_code)
        return subprocess.run(
            ["/bin/sh", str(Path(__file__).resolve().parents[1] / "scripts/build_linux.sh"),
             "--target", self.target],
            cwd=Path(__file__).resolve().parents[1], env=env,
            capture_output=True, text=True, timeout=10,
        )

    def test_missing_target_compiler_fails_before_cargo_with_recovery_hint(self):
        result = self.run_build(compiler=False)
        self.assertEqual(result.returncode, 1)
        self.assertIn(self.target, result.stderr)
        self.assertIn(self.cc_name, result.stderr)
        self.assertFalse(self.calls.exists())

    def test_target_command_failure_propagates_exit_code_and_context(self):
        for stage, code in (("check", 29), ("build", 37)):
            with self.subTest(stage=stage):
                self.calls.unlink(missing_ok=True)
                result = self.run_build(fail_stage=stage, fail_code=code)
                self.assertEqual(result.returncode, code)
                self.assertIn(f"{self.target} during cargo {stage} (exit {code})", result.stderr)
                calls = self.calls.read_text().splitlines()
                self.assertEqual(calls[-1].split()[0], stage)


if __name__ == "__main__":
    unittest.main()
