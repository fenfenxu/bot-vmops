#!/usr/bin/env python3
"""On native Linux, install the real npm tarballs via an isolated local registry."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import platform
import os
import shutil
import subprocess
import tempfile
import threading
from urllib.parse import unquote, urlsplit
import uuid

ROOT = Path(__file__).resolve().parents[1]


def registry_handler(releases):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            path = unquote(urlsplit(self.path).path).lstrip("/")
            versions = {}
            for release, plan in releases:
                package = next((p for p in plan["packages"] if p["name"] == path), None)
                if package:
                    suffix = package["name"].removeprefix(plan["package_name"])
                    manifest = json.loads((release / "npm" / ("bot-vm-ops" + suffix) / "package.json").read_text())
                    manifest["dist"] = {"tarball": f"http://127.0.0.1:{self.server.server_port}/tarballs/{package['filename']}",
                                        "integrity": package["integrity"]}
                    versions[package["version"]] = manifest
            if versions:
                payload = json.dumps({"name": path, "dist-tags": {"latest": releases[-1][1]["version"]},
                                      "versions": versions}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            source = next((release / "npm-tarballs" / p["filename"] for release, plan in releases
                           for p in plan["packages"] if path == f"tarballs/{p['filename']}"), None)
            if source:
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(source.stat().st_size))
                self.end_headers()
                with source.open("rb") as file:
                    while chunk := file.read(64 * 1024):
                        self.wfile.write(chunk)
                return
            self.send_error(404)
    return Handler


@contextmanager
def local_registry(release, plan, root):
    # Older package metadata exercises npm replacement. Both fixtures contain the
    # current real binary; this is not evidence for a historical application version.
    previous = root / "previous-release"
    shutil.copytree(release / "npm", previous / "npm")
    previous_version = "0.0.0"
    metadata = json.loads((release / "release.json").read_text())
    metadata["version"] = previous_version
    (previous / "release.json").write_text(json.dumps(metadata))
    for file in (previous / "npm").glob("*/package.json"):
        manifest = json.loads(file.read_text())
        manifest["version"] = previous_version
        if "optionalDependencies" in manifest:
            manifest["optionalDependencies"] = {name: previous_version for name in manifest["optionalDependencies"]}
        file.write_text(json.dumps(manifest))
    subprocess.run(["python3", str(ROOT / "scripts/npm_release.py"), "--release-dir", str(previous)],
                   check=True, capture_output=True, text=True, timeout=90)
    old_plan = json.loads((previous / "npm-tarballs/manifest.json").read_text())
    server = ThreadingHTTPServer(("127.0.0.1", 0), registry_handler([(previous, old_plan), (release, plan)]))
    server.daemon_threads = True
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}", previous_version
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)


@contextmanager
def public_registry(previous_version):
    yield "https://registry.npmjs.org", previous_version


def run(release, public=False, previous_version=None):
    output = ROOT / ".artifacts/npm" / (datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8])
    output.mkdir(parents=True)
    report = dict(platform=platform.platform(), architecture=platform.machine(), outcome="fail", checks=[],
                  registry="https://registry.npmjs.org" if public else "isolated loopback fixture; older metadata uses the current binary")
    try:
        if platform.system() != "Linux" or platform.machine() not in ("x86_64", "aarch64", "arm64"):
            raise RuntimeError("native Linux x86_64 or ARM64 required; macOS simulation is not runtime evidence")
        plan = json.loads((release / "npm-tarballs/manifest.json").read_text())
        with tempfile.TemporaryDirectory(prefix="bot-vm-ops-npm-smoke-") as temporary:
            root = Path(temporary)
            prefix = root / "installation with spaces"
            context = public_registry(previous_version) if public else local_registry(release, plan, root)
            with context as (registry, older):
                command = ["npm", "--registry", registry, "--cache", str(root / "cache"), "--userconfig", str(root / "npmrc"),
                           "--global", "--prefix", str(prefix), "--ignore-scripts", "--no-audit", "--no-fund"]
                package = f"{plan['package_name']}@{plan['version']}"
                def npm(operation, *arguments):
                    result = subprocess.run([*command, operation, *arguments], cwd=root,
                                            capture_output=True, text=True, timeout=90)
                    with (output / "npm.log").open("a") as log:
                        log.write(result.stdout + result.stderr)
                    result.check_returncode()
                installed = prefix / "bin/bot-vm-ops"
                sentinel = root / "data/history.fixture"
                sentinel.parent.mkdir()
                sentinel.write_text("keep")
                env = dict(os.environ, npm_config_registry=registry, npm_config_cache=str(root / "cache"),
                           npm_config_userconfig=str(root / "npmrc"))
                def update(*arguments):
                    result = subprocess.run([str(installed), "update", *arguments, "--json"], cwd=root,
                                            env=env, capture_output=True, text=True, timeout=210)
                    with (output / "npm.log").open("a") as log:
                        log.write(result.stderr)
                    result.check_returncode()
                    return json.loads(result.stdout)["data"]
                if older:
                    npm("install", "--include=optional", f"{plan['package_name']}@{older}")
                    check = update("--check")
                    if check["current_version"] != older or check["updated"] or not check["update_available"]:
                        raise RuntimeError("update check did not report the newer release without mutation")
                    upgraded = update("--version", plan["version"])
                    if not upgraded["updated"] or not upgraded["restart_required"] or upgraded["prefix"] != str(prefix):
                        raise RuntimeError("update failed to replace the original npm installation")
                    report["checks"].append(f"upgrade from package {older} to {plan['version']} preserves original prefix and separate data")
                else:
                    npm("install", "--include=optional", package)
                version = subprocess.run([str(installed), "--version"], cwd=root, check=True, capture_output=True, text=True, timeout=10)
                if version.stdout.strip() != f"bot-vm-ops {plan['version']}" or version.stderr:
                    raise RuntimeError("npm-installed program version mismatch")
                report["checks"].append("registry install selects native optional package without lifecycle scripts")
                check = update("--check", "--version", plan["version"])
                if check["updated"] or check["update_available"] or check["current_version"] != plan["version"]:
                    raise RuntimeError("same-version update check is not a no-op")
                helper = prefix / "lib/node_modules" / plan["package_name"] / "resolve-binary.cjs"
                native = subprocess.run(["node", str(helper)], cwd=root, check=True, capture_output=True, text=True, timeout=10).stdout
                smoke = subprocess.run(["python3", str(ROOT / "scripts/smoke_monitor.py"), "--binary", native, "--duration", "3"],
                                       capture_output=True, text=True, timeout=120)
                (output / "monitor.log").write_text(smoke.stdout + smoke.stderr)
                if smoke.returncode:
                    raise RuntimeError("npm-installed program service check failed; see monitor.log")
                report["monitor_report"] = json.loads(smoke.stdout)["report"]
                if sentinel.read_text() != "keep":
                    raise RuntimeError("upgrade modified application data")
                npm("install", "--include=optional", package)
                if sentinel.read_text() != "keep":
                    raise RuntimeError("reinstallation modified application data")
                report["checks"].append("same-version reinstallation preserves separate data")
                npm("uninstall", plan["package_name"])
                if installed.exists() or installed.is_symlink() or sentinel.read_text() != "keep":
                    raise RuntimeError("uninstall did not remove launcher or preserve separate data")
                report["checks"].append("uninstall removes launcher and preserves separate data")
                report["outcome"] = "pass"
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        if isinstance(error, subprocess.CalledProcessError):
            report["command_stdout"] = error.stdout
            report["command_stderr"] = error.stderr
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"outcome": report["outcome"], "report": str(output / "report.json")}, indent=2))
    return 0 if report["outcome"] == "pass" else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", required=True, type=Path)
    parser.add_argument("--public-registry", action="store_true", help="install from the real public npm registry after publication")
    parser.add_argument("--previous-version", help="previous published version to upgrade when checking the public registry")
    args = parser.parse_args()
    raise SystemExit(run(args.release_dir.resolve(), args.public_registry, args.previous_version))
