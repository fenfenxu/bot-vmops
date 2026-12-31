"""ELF-only distribution checks for cross-compiled binaries. Fixtures are not runnable."""
import json
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


def elf(path, machine, interpreter=False):
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    header = struct.pack("<HHIQQQIHHHHHH", 2, machine, 1, 0, 64, 0, 0, 64, 56, 1, 0, 0, 0)
    segment = struct.pack("<IIQQQQQQ", 3 if interpreter else 1, 5, 0, 0, 0, 120, 120, 4096)
    path.write_bytes(ident + header + segment)


class SmokeDistributionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-smoke-elf-")
        self.addCleanup(self.temporary.cleanup)
        self.binary = Path(self.temporary.name) / "bot-vm-ops"
        self.reports = []

    def tearDown(self):
        for report in self.reports:
            shutil.rmtree(report.parent, ignore_errors=True)

    def run_smoke(self, *args):
        result = subprocess.run(
            ["python3", str(ROOT / "scripts/smoke_distribution.py"), "--binary", str(self.binary), *args],
            capture_output=True, text=True, timeout=20,
        )
        if result.stdout.strip().startswith("{"):
            payload = json.loads(result.stdout)
            report_path = Path(payload["report"])
            self.reports.append(report_path)
            report = json.loads(report_path.read_text())
        else:
            payload, report = None, None
        return result, payload, report

    def test_elf_only_accepts_cross_aarch64_without_installation(self):
        elf(self.binary, 183)
        result, payload, report = self.run_smoke("--elf-only", "--architecture", "aarch64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(payload["outcome"], "pass")
        self.assertFalse(report["runtime_executed"])
        self.assertEqual(report["architecture"], "aarch64")
        self.assertIn("static ELF matches requested architecture", report["checks"])
        self.assertNotIn("offline checksum-verified installation and version", report["checks"])

    def test_elf_only_rejects_wrong_architecture_and_dynamic_loader(self):
        elf(self.binary, 62)
        wrong, _, wrong_report = self.run_smoke("--elf-only", "--architecture", "aarch64")
        self.assertEqual(wrong.returncode, 1)
        self.assertEqual(wrong_report["outcome"], "fail")
        self.assertFalse(wrong_report["runtime_executed"])
        elf(self.binary, 183, interpreter=True)
        dynamic, _, dynamic_report = self.run_smoke("--elf-only", "--architecture", "aarch64")
        self.assertEqual(dynamic.returncode, 1)
        self.assertIn("dynamic interpreter", dynamic_report["error"])

    def test_elf_only_requires_architecture(self):
        elf(self.binary, 183)
        missing = subprocess.run(
            ["python3", str(ROOT / "scripts/smoke_distribution.py"), "--binary", str(self.binary), "--elf-only"],
            capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(missing.returncode, 2)
        self.assertIn("--architecture", missing.stderr)

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() in ("x86_64", "amd64"),
                         "native rejection is checked on the x86_64 Linux host")
    def test_default_mode_does_not_execute_a_cross_compiled_binary(self):
        elf(self.binary, 183)
        result, _, report = self.run_smoke()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(report["outcome"], "fail")
        self.assertNotIn("offline checksum-verified installation and version", report["checks"])
        self.assertNotIn("runtime_executed", report)


if __name__ == "__main__":
    unittest.main()
