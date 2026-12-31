#!/usr/bin/env python3
"""Pack three npm tarballs; publish only with --publish, platform packages first."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tarfile
import time
import urllib.error
import urllib.request
from urllib.parse import quote

REGISTRY = "https://registry.npmjs.org"
DIRECTORIES = ("bot-vm-ops-linux-x64", "bot-vm-ops-linux-arm64", "bot-vm-ops")


def integrity(path):
    return "sha512-" + base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()


def pack(release):
    metadata = json.loads((release / "release.json").read_text())
    output = release / "npm-tarballs"
    output.mkdir(exist_ok=True)
    packages = []
    for directory in DIRECTORIES:
        source = release / "npm" / directory
        manifest = json.loads((source / "package.json").read_text())
        expected = metadata["package_name"] + directory.removeprefix("bot-vm-ops")
        if manifest["name"] != expected or manifest["version"] != metadata["version"] or manifest.get("private", True):
            raise ValueError("expected matching, publishable manifests; run prepare_release.py --npm-public first")
        if manifest.get("scripts") or manifest.get("publishConfig", {}).get("registry") != REGISTRY:
            raise ValueError("release packages must have no lifecycle scripts and use the npm public registry")
        result = subprocess.run(["npm", "pack", "--json", "--offline", "--ignore-scripts", "--pack-destination", str(output)],
                                cwd=source, check=True, capture_output=True, text=True, timeout=60)
        details = json.loads(result.stdout)[0]
        filename = details["filename"]
        if Path(filename).name != filename:
            raise ValueError("unexpected tarball path from npm")
        archive = output / filename
        allowed = {"package/package.json", "package/README.md", "package/bin/bot-vm-ops", "package/THIRD_PARTY_NOTICES.txt"}
        if directory == "bot-vm-ops":
            allowed.update(("package/resolve-binary.cjs", "package/update.cjs"))
        with tarfile.open(archive) as bundle:
            files = {member.name for member in bundle if member.isfile()}
            if files != allowed or any(not member.isfile() for member in bundle):
                raise ValueError(f"unexpected package contents: {directory}")
        digest = integrity(archive)
        if digest != details["integrity"]:
            raise ValueError("npm pack integrity does not match tarball")
        packages.append(dict(name=manifest["name"], version=manifest["version"], filename=filename, integrity=digest))
    plan = dict(schema_version=1, registry=REGISTRY, package_name=metadata["package_name"], version=metadata["version"], packages=packages)
    (output / "manifest.json").write_text(json.dumps(plan, indent=2) + "\n")
    return plan


def existing_version(name, version):
    url = f"{REGISTRY}/{quote(name, safe='')}/{quote(version, safe='')}"
    try:
        with urllib.request.urlopen(url, timeout=20) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise


def wait_for_version(package, lookup, sleep, attempts=36, interval=10):
    # npm registry 可见性延迟实测 1–3 分钟；60s 预算导致发布频繁假失败。
    for attempt in range(attempts):
        current = lookup(package["name"], package["version"])
        if current is not None:
            if current.get("dist", {}).get("integrity") != package["integrity"]:
                raise ValueError(f"registry integrity mismatch: {package['name']}")
            return
        if attempt < attempts - 1:
            sleep(interval)
    raise ValueError(f"published package not visible yet: {package['name']}; retry the same release")


def publish(output, lookup=existing_version, run=subprocess.run, sleep=time.sleep):
    plan = json.loads((output / "manifest.json").read_text())
    if plan["registry"] != REGISTRY or len(plan["packages"]) != 3:
        raise ValueError("invalid publication plan")
    expected_names = [plan["package_name"] + suffix for suffix in ("-linux-x64", "-linux-arm64", "")]
    if not re.fullmatch(r"(?:@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*", plan["package_name"]):
        raise ValueError("invalid package name")
    # Validate every archive and existing version before publishing any package.
    pending = []
    for package, expected in zip(plan["packages"], expected_names):
        if package["name"] != expected or package["version"] != plan["version"] or Path(package["filename"]).name != package["filename"]:
            raise ValueError("invalid package order, version or path")
        archive = output / package["filename"]
        if integrity(archive) != package["integrity"]:
            raise ValueError(f"tarball changed: {expected}")
        current = lookup(expected, package["version"])
        if current is not None:
            if current.get("dist", {}).get("integrity") != package["integrity"]:
                raise ValueError(f"{expected}@{package['version']} exists with different contents; use a new version")
            print(f"Already published with matching integrity: {expected}@{package['version']}")
        else:
            pending.append((archive, package))
    for archive, package in pending:
        run(["npm", "publish", str(archive), "--access", "public", "--ignore-scripts", "--registry", REGISTRY],
            check=True, timeout=180)
        # The launcher must not become installable before its exact native dependencies.
        wait_for_version(package, lookup, sleep)
        print(f"Published {archive.name}")
    (output / "published.json").write_text(json.dumps(dict(schema_version=1, version=plan["version"],
                                                        registry=REGISTRY, packages=plan["packages"]), indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", required=True, type=Path)
    parser.add_argument("--publish", action="store_true", help="upload previously packed tarballs; may prompt for npm authentication/2FA")
    args = parser.parse_args()
    try:
        release = args.release_dir.resolve()
        if args.publish:
            publish(release / "npm-tarballs")
        else:
            plan = pack(release)
            print(json.dumps(plan, indent=2))
            print("Tarballs prepared. Nothing published; --publish is required to upload.")
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(1, f"npm-release: {error}\n")
