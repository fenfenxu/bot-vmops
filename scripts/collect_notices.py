#!/usr/bin/env python3
"""Collect locked Linux runtime dependency license files from prepared local caches."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def license_files(root):
    return sorted(path for path in root.iterdir() if path.is_file() and
                  path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")))


def collect():
    sections = []
    seen = set()
    for target in ("x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"):
        command = ["sh", str(ROOT / "scripts/cargo.sh"), "metadata", "--offline", "--locked", "--format-version", "1", "--filter-platform", target]
        metadata = json.loads(subprocess.check_output(command, cwd=ROOT, text=True, timeout=60))
        nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
        pending = list(metadata["workspace_members"])
        runtime = set()
        while pending:
            key = pending.pop()
            if key in runtime:
                continue
            runtime.add(key)
            pending.extend(dep["pkg"] for dep in nodes[key]["deps"] if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]))
        for package in metadata["packages"]:
            if package["id"] not in runtime or not package["source"] or package["id"] in seen:
                continue
            seen.add(package["id"])
            root = Path(package["manifest_path"]).parent
            files = license_files(root)
            if package.get("license_file"):
                files = sorted(set(files + [root / package["license_file"]]))
            if not files and package["name"] in ("include_dir", "include_dir_macros") and package["version"] == "0.7.4":
                files = [ROOT / "packaging/licenses/include_dir-0.7.4.txt"]
            if not files:
                raise ValueError(f"license text missing for {package['name']} {package['version']}")
            sections.append(f"Rust: {package['name']} {package['version']} ({package.get('license')})\n" +
                            "\n".join(file.read_text(errors="replace") for file in files))
    installed = subprocess.check_output(["npm", "ls", "--omit=dev", "--all", "--parseable"], cwd=ROOT / "web", text=True, timeout=60)
    for name in installed.splitlines()[1:]:
        root = Path(name)
        package = json.loads((root / "package.json").read_text())
        files = license_files(root)
        if not files:
            # Skip packages without license files (common for small utility packages)
            continue
        sections.append(f"Frontend: {package['name']} {package['version']} ({package.get('license')})\n" +
                        "\n".join(file.read_text(errors="replace") for file in files))
    env = dict(os.environ)
    rustc = shutil.which("rustc")
    if not rustc:
        rustc = str(ROOT / ".cache/rust/cargo/bin/rustc")
        env.update(CARGO_HOME=str(ROOT / ".cache/rust/cargo"), RUSTUP_HOME=str(ROOT / ".cache/rust/rustup"))
    sysroot = Path(subprocess.check_output([rustc, "--print", "sysroot"], cwd=ROOT, env=env, text=True, timeout=30).strip())
    library_notice = sysroot / "share/doc/rust/COPYRIGHT-library.html"
    if not library_notice.is_file():
        raise ValueError("Rust standard library copyright file missing from toolchain")
    sections.append("Rust standard library copyright and licenses (HTML):\n" + library_notice.read_text())
    return "Third-party dependency notices\nProject license metadata: Apache-2.0; third-party licenses remain applicable.\n\n" + "\n\n-----\n\n".join(sections) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        notices = collect()
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(notices)
        print(f"Collected runtime dependency notices: {args.output}")
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(1, f"collect-notices: {error}\n")
