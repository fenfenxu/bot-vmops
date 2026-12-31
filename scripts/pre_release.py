"""Pre-release gate: verify a version tag is ready to publish.

Runs the observable release contract checks before `git tag vX.Y.Z`:

  1. Cargo.toml version matches the requested version and Cargo.lock is in sync.
  2. Working tree has no tracked modifications (release must be reproducible).
  3. The local branch matches its upstream (tag must point at a pushed commit).
  4. `make verify-app` passes locally (delegates to scripts/verify.py).
  5. When a musl C toolchain is installed, also runs a Linux-target
     `cargo check` so cfg(target_os = "linux") code is compiled before CI.

Usage:
    python3 scripts/pre_release.py X.Y.Z

The script never mutates the repository; it only reports PASS/FAIL per check
and exits non-zero on the first failure.
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def fail(message):
    print(f"FAIL {message}")
    return 1


def ok(message):
    print(f"PASS {message}")
    return 0


def run(argv):
    try:
        return subprocess.run(argv, cwd=ROOT, capture_output=True, text=True)
    except FileNotFoundError:
        return None


def git_stdout(*args):
    result = run(["git", *args])
    if result.returncode != 0:
        return None
    return result.stdout.strip()


def check_version(version):
    cargo_toml = (ROOT / "Cargo.toml").read_text()
    match = re.search(r'^version = "([^"]+)"', cargo_toml, re.MULTILINE)
    if not match or match.group(1) != version:
        return fail(f"Cargo.toml version is {match.group(1) if match else 'missing'}, expected {version}")
    lock = (ROOT / "Cargo.lock").read_text()
    lock_entry = re.search(
        r'^name = "bot-vm-ops"\nversion = "([^"]+)"', lock, re.MULTILINE
    )
    if not lock_entry or lock_entry.group(1) != version:
        return fail("Cargo.lock bot-vm-ops version out of sync; run `cargo metadata --locked`")
    return ok(f"Cargo.toml and Cargo.lock both at {version}")


def check_clean_tree():
    dirty = git_stdout("status", "--porcelain", "--untracked-files=no")
    if dirty is None:
        return fail("cannot read git status")
    if dirty:
        return fail("tracked files have uncommitted changes:\n" + dirty)
    return ok("no uncommitted tracked changes")


def check_upstream():
    branch = git_stdout("rev-parse", "--abbrev-ref", "HEAD")
    upstream = git_stdout("rev-parse", "--abbrev-ref", "@{upstream}")
    if not branch or not upstream:
        return fail("current branch has no upstream; push before tagging")
    ahead_behind = git_stdout("rev-list", "--left-right", "--count", f"HEAD...{upstream}")
    ahead, behind = (int(value) for value in ahead_behind.split())
    if ahead or behind:
        return fail(f"branch {branch} is ahead {ahead} / behind {behind} of {upstream}; push first")
    return ok(f"{branch} matches {upstream}")


def check_verify_app(timeout):
    print("RUN  make verify-app (this takes several minutes) ...", flush=True)
    result = subprocess.run(
        ["python3", "scripts/verify.py", "verify", "--require-app", "--timeout", str(timeout)],
        cwd=ROOT,
    )
    if result.returncode != 0:
        return fail("make verify-app failed; see .artifacts/verify/ for the report")
    return ok("make verify-app passed")


def check_linux_target():
    probe = run(["sh", "scripts/cargo.sh", "--version"])
    if probe is None or probe.returncode != 0:
        return ok("cargo unavailable locally; Linux check deferred to CI")
    target = "x86_64-unknown-linux-musl"
    installed = run(["rustup", "target", "list", "--installed"])
    if installed is None:
        print("SKIP Linux cargo check (rustup not installed; CI covers it)")
        return 0
    env_probe = run(["sh", "-c", "command -v musl-gcc || command -v x86_64-linux-musl-gcc"])
    if target not in (installed.stdout or "") or env_probe.returncode != 0:
        print("SKIP Linux cargo check (musl target/toolchain not installed; CI covers it)")
        return 0
    print("RUN  cargo check --target x86_64-unknown-linux-musl ...", flush=True)
    result = subprocess.run(
        ["sh", "scripts/cargo.sh", "check", "--locked", "--all-targets", "--target", target],
        cwd=ROOT,
    )
    if result.returncode != 0:
        return fail("Linux cargo check failed; fix cfg-gated code before tagging")
    return ok("Linux cargo check passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="release version without the v prefix, e.g. 0.3.2")
    parser.add_argument("--timeout", type=int, default=1800,
                        help="reserved for verify-app timeout passthrough (default: 1800)")
    args = parser.parse_args()
    if not re.fullmatch(r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)", args.version):
        return fail(f"invalid stable version: {args.version}")

    checks = [
        lambda: check_version(args.version),
        check_clean_tree,
        check_upstream,
        lambda: check_verify_app(args.timeout),
        check_linux_target,
    ]
    for check in checks:
        if check() != 0:
            print("\nPre-release gate FAILED; do not tag.")
            return 1
    print(f"\nPre-release gate PASSED for v{args.version}.")
    print(f"Next: git tag v{args.version} && git push origin main v{args.version}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
