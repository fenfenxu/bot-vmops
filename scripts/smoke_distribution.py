#!/usr/bin/env python3
"""Validate a static Linux ELF. Native hosts also install it and exercise the service.

--elf-only checks the requested architecture and does not execute the binary.
Cross-compiled artifacts use that mode; it is not a target-architecture runtime pass.
"""
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import platform
import subprocess
import tempfile
import tomllib
import uuid

from prepare_release import PLATFORMS, validate_binary

ROOT = Path(__file__).resolve().parents[1]


def run(binary, architecture=None, elf_only=False):
    output = ROOT / ".artifacts/distribution" / (datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8])
    output.mkdir(parents=True)
    report = {"platform": platform.platform(), "architecture": platform.machine(), "outcome": "fail",
              "channel": "offline binary installer", "long_term_verified": False, "checks": []}
    try:
        if elf_only:
            report["runtime_executed"] = False
            report["host_architecture"] = report["architecture"]
            if architecture not in PLATFORMS:
                raise RuntimeError("elf-only checks require architecture x86_64 or aarch64")
            report["architecture"] = architecture
            payload = validate_binary(binary.resolve(), PLATFORMS[architecture][1])
            report["binary_sha256"] = hashlib.sha256(payload).hexdigest()
            report["checks"].append("static ELF matches requested architecture")
            report["outcome"] = "pass"
        else:
            architecture = {"arm64": "aarch64", "amd64": "x86_64"}.get(platform.machine(), platform.machine())
            if platform.system() != "Linux" or architecture not in PLATFORMS:
                raise RuntimeError("requires native Linux x86_64 or aarch64; this is not a simulated runtime check")
            payload = validate_binary(binary.resolve(), PLATFORMS[architecture][1])
            report["binary_sha256"] = hashlib.sha256(payload).hexdigest()
            report["checks"].append("static ELF matches native architecture")
            version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
            with tempfile.TemporaryDirectory(prefix="bot-vm-ops-distribution-") as temporary:
                root = Path(temporary)
                assets = root / "assets"
                assets.mkdir()
                asset = assets / f"bot-vm-ops-v{version}-linux-{architecture}"
                asset.write_bytes(payload)
                (assets / "SHA256SUMS").write_text(f"{report['binary_sha256']}  {asset.name}\n")
                install = subprocess.run(["sh", str(ROOT / "scripts/install.sh"), "--version", version,
                                          "--asset-dir", str(assets), "--bin-dir", str(root / "bin")],
                                         check=True, capture_output=True, text=True, timeout=30)
                (output / "install.log").write_text(install.stdout + install.stderr)
                installed = root / "bin/bot-vm-ops"
                result = subprocess.run([str(installed), "--version"], cwd=root, check=True,
                                        capture_output=True, text=True, timeout=10)
                if result.stdout.strip() != f"bot-vm-ops {version}" or result.stderr:
                    raise RuntimeError("installed application version does not match Cargo.toml")
                report["checks"].append("offline checksum-verified installation and version")
                smoke = subprocess.run(["python3", str(ROOT / "scripts/smoke_monitor.py"), "--binary", str(installed),
                                        "--duration", "10"], capture_output=True, text=True, timeout=120)
                (output / "monitor.log").write_text(smoke.stdout + smoke.stderr)
                if smoke.returncode:
                    raise RuntimeError("installed service check failed; see monitor.log")
                report["monitor_report"] = json.loads(smoke.stdout)["report"]
                report["checks"].append("detached embedded page/assets, live metrics, JSON CLI and SIGTERM")
            report["outcome"] = "pass"
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"outcome": report["outcome"], "report": str(output / "report.json")}, indent=2))
    return 0 if report["outcome"] == "pass" else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--architecture", choices=sorted(PLATFORMS))
    parser.add_argument("--elf-only", action="store_true",
                        help="check a static ELF for --architecture without executing it")
    args = parser.parse_args()
    if args.elf_only and not args.architecture:
        parser.error("--elf-only requires --architecture")
    if args.architecture and not args.elf_only:
        parser.error("--architecture is only valid with --elf-only")
    raise SystemExit(run(args.binary, architecture=args.architecture, elf_only=args.elf_only))
