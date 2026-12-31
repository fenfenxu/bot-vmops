#!/usr/bin/env python3
"""Prepare local release assets; never compile, upload, or publish anything."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {"x86_64": ("x64", 62), "aarch64": ("arm64", 183)}
DEFAULT_WORKSPACE_PREFIX = os.environ.get("BOT_VM_OPS_PREFIX", "$HOME/.local/share/bot-vm-ops")


def validate_binary(binary, machine):
    data = binary.read_bytes()
    if len(data) < 64 or data[:7] != b"\x7fELF\x02\x01\x01" or data[7] not in (0, 3):
        raise ValueError(f"{binary}: expected a 64-bit little-endian Linux ELF binary")
    header = struct.unpack_from("<HHIQQQIHHHHHH", data, 16)
    kind, actual_machine, _, _, phoff, _, _, ehsize, phsize, phcount, *_ = header
    if kind not in (2, 3) or actual_machine != machine or ehsize != 64:
        raise ValueError(f"{binary}: wrong executable format or architecture")
    if phsize != 56 or phcount == 0 or phoff < 64 or phoff + phsize * phcount > len(data):
        raise ValueError(f"{binary}: invalid ELF program headers")
    executable = False
    for index in range(phcount):
        segment, flags, offset, _, _, size, *_ = struct.unpack_from("<IIQQQQQQ", data, phoff + index * phsize)
        if offset + size > len(data):
            raise ValueError(f"{binary}: truncated ELF segment")
        if segment == 3:  # PT_INTERP: would require an installed dynamic loader.
            raise ValueError(f"{binary}: dynamic interpreter found; supply a static Linux build")
        if segment == 1 and flags & 1 and size:
            executable = True
    if not executable:
        raise ValueError(f"{binary}: no executable load segment")
    return data


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def prepare(args):
    if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", args.version, re.ASCII):
        raise ValueError("version must be an exact stable X.Y.Z")
    if not re.fullmatch(r"(?:@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*", args.package_name) or len(args.package_name) > 195:
        raise ValueError("invalid npm package name")
    url = urlsplit(args.base_url)
    if url.scheme != "https" or not url.hostname or url.username or url.password or url.query or url.fragment or re.search(r"[\s'\\]", args.base_url):
        raise ValueError("base URL must be HTTPS without credentials, query, fragment, or shell quoting characters")
    if args.output.exists():
        raise ValueError("output already exists; choose a new directory")
    npm_public = getattr(args, "npm_public", False)
    repository = getattr(args, "repository", None)
    if npm_public and (not repository or not re.fullmatch(r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository)):
        raise ValueError("public npm packages require --repository https://github.com/OWNER/REPO")
    notices = getattr(args, "notices", None)
    if npm_public and (not notices or not notices.is_file() or not notices.stat().st_size):
        raise ValueError("public npm packages require nonempty --notices from collect_notices.py")
    binaries = {"x86_64": args.linux_x86_64, "aarch64": args.linux_aarch64}
    payloads = {architecture: validate_binary(binary, PLATFORMS[architecture][1]) for architecture, binary in binaries.items()}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="bot-vm-ops-release-", dir=args.output.parent) as temporary:
        staging = Path(temporary) / "release"
        assets = staging / "assets"
        assets.mkdir(parents=True)
        main = staging / "npm" / "bot-vm-ops"
        shutil.copytree(ROOT / "packaging/npm", main, ignore=shutil.ignore_patterns("node_modules", "*.tgz", "package-lock.json"))
        manifest = json.loads((main / "package.json").read_text())
        manifest.update(name=args.package_name, version=args.version, optionalDependencies={}, private=not npm_public)
        public_metadata = dict(license="Apache-2.0", repository={"type": "git", "url": repository}) if npm_public else {}
        if npm_public:
            manifest.update(public_metadata, publishConfig={"access": "public", "registry": "https://registry.npmjs.org"})
            manifest["files"].append("THIRD_PARTY_NOTICES.txt")
            shutil.copyfile(notices, main / "THIRD_PARTY_NOTICES.txt")
            shutil.copyfile(notices, assets / "THIRD_PARTY_NOTICES.txt")
            prefix = args.workspace_prefix.rstrip("/")
            workspace_package = f"{prefix}/npm/node_modules/{args.package_name}"
            (main / "README.md").write_text(
                f"# {args.package_name}\n\nLinux system monitor and file manager with an embedded Web UI.\n\n"
                f"```sh\nnpm install -g --prefix \"$HOME/.local\" {args.package_name}@{args.version}\n"
                f"\"$HOME/.local/bin/bot-vm-ops\" serve\n```\n\n"
                "Supports Linux x64 and arm64. Keep optional dependencies enabled; no Rust compiler, sudo or install scripts are needed.\n\n"
                "Open http://127.0.0.1:9876 on the same computer and log in using the token file at `$XDG_CONFIG_HOME/bot-vm-ops/token`, or `$HOME/.config/bot-vm-ops/token` when XDG_CONFIG_HOME is unset. The startup log prints the credential file path. "
                "The service stays on loopback. Installation does not start or register a background service.\n\n"
                "When a host restore can remove `node_modules`, copy the native executable "
                "out of `node_modules` into a persistent prefix before starting the service. "
                "Override the prefix with `--workspace-prefix` or `BOT_VM_OPS_PREFIX`:\n\n"
                "```sh\n"
                f"npm install --prefix {prefix}/npm --no-save --package-lock=false --include=optional --ignore-scripts {args.package_name}@{args.version}\n"
                f"mkdir -p {prefix}/bin {prefix}/data\n"
                f"native=$(node {workspace_package}/resolve-binary.cjs)\n"
                f"stage=$(mktemp {prefix}/bin/.bot-vm-ops.XXXXXX)\n"
                f"cp \"$native\" \"$stage\" && chmod 755 \"$stage\" && mv -f \"$stage\" {prefix}/bin/bot-vm-ops\n"
                f"{prefix}/bin/bot-vm-ops serve --token-file {prefix}/data/token --file-root \"$HOME\"\n"
                "```\n\n"
                "Repeat these steps after a workspace restore or upgrade. Keep tokens and history under the separate "
                "`data/` directory. Platform persistence and Grok Bot compatibility require separate verification.\n\n"
                "## Updates\n\nRun `bot-vm-ops update --check` to check for a newer version, "
                "then `bot-vm-ops update` to upgrade the same global npm installation. "
                "Use `bot-vm-ops update --version X.Y.Z` for an exact stable version, or append `--json` for agent output. "
                "Restart the service after updating. Keep tokens, configuration and data outside the npm installation directory.\n\n"
                "Node is used briefly by the launcher and exits before the native service starts. "
                "The published files contain the launcher and platform binaries, not the Rust/Vue source tree. "
                "This project is licensed under Apache-2.0. Third-party dependency licenses remain applicable; see THIRD_PARTY_NOTICES.txt.\n")
        checksums = []
        for architecture, payload in payloads.items():
            cpu = PLATFORMS[architecture][0]
            name = f"{args.package_name}-linux-{cpu}"
            manifest["optionalDependencies"][name] = args.version
            asset = assets / f"bot-vm-ops-v{args.version}-linux-{architecture}"
            asset.write_bytes(payload)
            asset.chmod(0o755)
            native = staging / "npm" / f"bot-vm-ops-linux-{cpu}"
            (native / "bin").mkdir(parents=True)
            shutil.copyfile(asset, native / "bin/bot-vm-ops")
            (native / "bin/bot-vm-ops").chmod(0o755)
            native_manifest = dict(name=name, version=args.version, private=not npm_public, os=["linux"], cpu=[cpu], files=["bin"])
            if npm_public:
                native_manifest.update(public_metadata, publishConfig={"access": "public", "registry": "https://registry.npmjs.org"})
                native_manifest["files"].append("THIRD_PARTY_NOTICES.txt")
                shutil.copyfile(notices, native / "THIRD_PARTY_NOTICES.txt")
            write_json(native / "package.json", native_manifest)
            (native / "README.md").write_text(f"Native Linux {cpu} binary for {args.package_name} {args.version}.\n")
            checksums.append(f"{hashlib.sha256(asset.read_bytes()).hexdigest()}  {asset.name}\n")
        write_json(main / "package.json", manifest)
        (main / "bin/bot-vm-ops").chmod(0o755)
        installer = (ROOT / "scripts/install.sh").read_text()
        installer = installer.replace("version=''", f"version='{args.version}'", 1)
        installer = installer.replace("base_url=''", f"base_url='{args.base_url.rstrip('/')}'", 1)
        (assets / "install.sh").write_text(installer)
        (assets / "install.sh").chmod(0o755)
        checksums.append(f"{hashlib.sha256((assets / 'install.sh').read_bytes()).hexdigest()}  install.sh\n")
        if npm_public:
            checksums.append(f"{hashlib.sha256((assets / 'THIRD_PARTY_NOTICES.txt').read_bytes()).hexdigest()}  THIRD_PARTY_NOTICES.txt\n")
        (assets / "SHA256SUMS").write_text("".join(checksums))
        write_json(staging / "release.json", dict(version=args.version, package_name=args.package_name, base_url=args.base_url, published=False, linux_runtime_verified=False, npm_publishable=npm_public))
        staging.rename(args.output)
    print(f"Prepared {args.output}; nothing published. npm publishable: {npm_public}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--base-url", required=True, help="HTTPS release root, e.g. https://github.com/OWNER/REPO/releases/download")
    parser.add_argument("--package-name", default="bot-vm-ops", help="unregistered candidate name; scoped names are supported")
    parser.add_argument("--npm-public", action="store_true", help="prepare public npm manifests; does not publish")
    parser.add_argument("--repository", help="exact GitHub repository URL for npm trusted publishing")
    parser.add_argument("--notices", type=Path, help="generated third-party license notices for public npm packages")
    parser.add_argument("--linux-x86_64", type=Path, required=True)
    parser.add_argument("--linux-aarch64", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument(
        "--workspace-prefix",
        default=DEFAULT_WORKSPACE_PREFIX,
        help="persistent install prefix used in generated npm README examples",
    )
    args = parser.parse_args()
    try:
        prepare(args)
    except (ValueError, OSError, struct.error) as error:
        parser.exit(1, f"prepare-release: {error}\n")


if __name__ == "__main__":
    main()
