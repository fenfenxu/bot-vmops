import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "acceptance" / "files_matrix.py"
SPEC = importlib.util.spec_from_file_location("files_matrix", SCRIPT)
files_matrix = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = files_matrix
SPEC.loader.exec_module(files_matrix)


class FilesMatrixTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="files-matrix-test-")
        self.root = Path(self.temp.name)
        (self.root / "Cargo.toml").write_text("[package]\nname='fixture'\n", encoding="utf-8")
        self.report = self.root / ".artifacts" / "task-loop" / "V03" / "report.json"

    def tearDown(self):
        self.temp.cleanup()

    def test_non_linux_records_every_scenario_as_unverified(self):
        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Darwin",
            machine="arm64",
            effective_uid=501,
            which=lambda _: None,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_UNVERIFIED)
        self.assertEqual(report["outcome"], "unverified")
        self.assertTrue(self.report.is_file())
        saved = json.loads(self.report.read_text(encoding="utf-8"))
        self.assertEqual(saved["platform"]["system"], "Darwin")
        self.assertTrue(saved["scenarios"])
        for scenario in saved["scenarios"]:
            self.assertTrue(scenario["command"])
            self.assertEqual(scenario["platform"], "Darwin")
            self.assertEqual(scenario["result"], "unverified")
            self.assertEqual(scenario["report"], str(self.report.resolve()))
            self.assertIn("Linux", scenario["reason"])
        self.assertTrue(saved["cleanup"]["temporary_workdir_removed"])

    def test_missing_tool_records_unverified_and_nonzero(self):
        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: "/usr/bin/rustc" if name == "rustc" else None,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_UNVERIFIED)
        self.assertEqual(report["outcome"], "unverified")
        self.assertEqual(report["preflight"]["missing_tools"], ["cargo"])
        self.assertTrue(all(item["result"] == "unverified" for item in report["scenarios"]))
        cargo_tests = [item for item in report["scenarios"] if item["name"] == "cross-directory-move"]
        self.assertTrue(cargo_tests)
        self.assertTrue(all("cargo" in " ".join(item["command"]) for item in cargo_tests))
        self.assertTrue(report["cleanup"]["temporary_workdir_removed"])

    def test_unavailable_toolchain_is_unverified_and_skips_behavior_tests(self):
        def scenarios(_root, _python, _cargo, _target_dir, _probe_dir):
            return [
                files_matrix.Scenario("toolchain", "Toolchain preflight.", [sys.executable, "-c", "raise SystemExit(1)"], "preflight"),
                files_matrix.Scenario("behavior", "Must not run without a toolchain.", [sys.executable, "-c", "raise SystemExit(0)"], "command"),
            ]

        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=scenarios,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_UNVERIFIED)
        self.assertEqual(report["scenarios"][0]["result"], "unverified")
        self.assertEqual(report["scenarios"][1]["result"], "unverified")
        self.assertIsNone(report["scenarios"][1]["log"])
        self.assertTrue(report["cleanup"]["temporary_workdir_removed"])

    def test_root_context_records_permission_scenarios_as_unverified(self):
        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=0,
            which=lambda name: f"/usr/bin/{name}",
        )

        self.assertEqual(exit_code, files_matrix.EXIT_UNVERIFIED)
        self.assertEqual(report["outcome"], "unverified")
        self.assertIn("ordinary unprivileged user", report["preflight"]["reason"])
        self.assertTrue(all(item["result"] == "unverified" for item in report["scenarios"]))
        self.assertTrue(report["cleanup"]["temporary_workdir_removed"])

    def test_expected_test_pass_allows_other_tests_filtered_out(self):
        output = (
            "running 1 test\n\n"
            "test expected_file_behavior ... ok\n\n"
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
            "7 filtered out; finished in 0.00s\n"
        )

        def scenarios(_root, _python, _cargo, _target_dir, _probe_dir):
            return [
                files_matrix.Scenario(
                    "ordinary-preflight",
                    "Regular preflight commands keep exit-code success behavior.",
                    [sys.executable, "-c", "raise SystemExit(0)"],
                    "preflight",
                ),
                files_matrix.Scenario(
                    "expected-rust-test",
                    "Expected test passes while the other integration tests are filtered.",
                    [sys.executable, "-c", "import sys; print(sys.argv[1])", output],
                    expected_test="expected_file_behavior",
                )
            ]

        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=scenarios,
        )

        self.assertEqual(exit_code, 0)
        self.assertEqual(report["scenarios"][0]["result"], "pass")
        scenario = report["scenarios"][1]
        self.assertEqual(scenario["result"], "pass")
        self.assertEqual(scenario["test_execution"]["summary_counts"], (1, 0, 0, 0, 7))

    def test_read_only_behavior_runs_the_permission_integration_test(self):
        scenarios = files_matrix.build_scenarios(
            self.root,
            sys.executable,
            "cargo",
            self.root / "target",
            self.root / "probes",
        )

        scenario = next(item for item in scenarios if item.name == "read-only-authorized-root")
        self.assertEqual(
            scenario.expected_test,
            "readonly_root_allows_reads_and_rejects_http_writes_without_artifacts",
        )
        self.assertIn("--test", scenario.command)
        target_index = scenario.command.index("--test")
        self.assertEqual(scenario.command[target_index + 1], "files_permissions")
        self.assertIn(scenario.expected_test, scenario.command)

    def test_empty_scenario_matrix_is_unverified(self):
        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=lambda *_args: [],
        )

        self.assertEqual(exit_code, files_matrix.EXIT_UNVERIFIED)
        self.assertEqual(report["outcome"], "unverified")
        self.assertEqual(report["scenarios"], [])

    def test_zero_pass_wrong_target_and_ignored_runs_are_rejected(self):
        outputs = [
            (
                "zero-passed",
                "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; "
                "0 measured; 7 filtered out; finished in 0.00s\n",
            ),
            (
                "wrong-target",
                "running 1 test\ntest another_file_behavior ... ok\n\n"
                "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                "0 filtered out; finished in 0.00s\n",
            ),
            (
                "ignored-target",
                "running 1 test\ntest expected_file_behavior ... ignored\n\n"
                "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; "
                "0 filtered out; finished in 0.00s\n",
            ),
        ]

        def scenarios(_root, _python, _cargo, _target_dir, _probe_dir):
            return [
                files_matrix.Scenario(
                    name,
                    "A zero-exit child must still prove the expected test ran.",
                    [sys.executable, "-c", "import sys; print(sys.argv[1])", output],
                    expected_test="expected_file_behavior",
                )
                for name, output in outputs
            ]

        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=scenarios,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_FAILED)
        for scenario in report["scenarios"]:
            self.assertEqual(scenario["exit_code"], 0)
            self.assertEqual(scenario["result"], "fail")
            self.assertFalse(scenario["test_execution"]["passed"])

    def test_failed_subcommand_is_recorded_and_temporary_workdir_is_removed(self):
        def scenarios(_root, _python, _cargo, _target_dir, _probe_dir):
            return [
                files_matrix.Scenario(
                    "intentional-failure",
                    "Exercise failure reporting.",
                    [sys.executable, "-c", "raise SystemExit(9)"],
                )
            ]

        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=scenarios,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_FAILED)
        self.assertEqual(report["outcome"], "fail")
        scenario = report["scenarios"][0]
        self.assertEqual(scenario["result"], "fail")
        self.assertEqual(scenario["exit_code"], 9)
        self.assertTrue(Path(scenario["log"]).is_file())
        self.assertTrue(report["cleanup"]["temporary_workdir_removed"])

    def test_timed_out_subcommand_is_killed_and_temporary_workdir_is_removed(self):
        def scenarios(_root, _python, _cargo, _target_dir, _probe_dir):
            return [
                files_matrix.Scenario(
                    "slow-command",
                    "Exercise process timeout cleanup.",
                    [sys.executable, "-c", "import time; time.sleep(10)"],
                )
            ]

        exit_code, report = files_matrix.run_matrix(
            self.root,
            self.report,
            timeout_seconds=0.05,
            system="Linux",
            machine="x86_64",
            effective_uid=1000,
            which=lambda name: f"/usr/bin/{name}",
            scenario_factory=scenarios,
        )

        self.assertEqual(exit_code, files_matrix.EXIT_FAILED)
        scenario = report["scenarios"][0]
        self.assertEqual(scenario["result"], "fail")
        self.assertEqual(scenario["exit_code"], 124)
        self.assertIn("timed out", scenario["reason"])
        self.assertTrue(Path(scenario["log"]).is_file())
        self.assertTrue(report["cleanup"]["temporary_workdir_removed"])


if __name__ == "__main__":
    unittest.main()
