#!/usr/bin/env python3
"""Repository checks, with explicit skips and retained command evidence. Python 3.11+."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import time
import tomllib
import uuid

ROOT = Path(__file__).resolve().parents[1]


def tool_environment(root):
    env = os.environ.copy()
    local = root / ".cache/rust"
    if not shutil.which("cargo", path=env.get("PATH", "")) and (local / "cargo/bin/cargo").is_file():
        env["CARGO_HOME"] = str(local / "cargo")
        env["RUSTUP_HOME"] = str(local / "rustup")
        env["PATH"] = str(local / "cargo/bin") + os.pathsep + env.get("PATH", "")
    return env


def check_repository(root):
    required = ["AGENTS.md", "design.md", "docs/dev/engineering.md", "references/README.md",
                "Makefile", "scripts/verify.py", "tests/test_verify.py"]
    for name in required:
        if not (root / name).is_file():
            raise ValueError(f"missing {name}")
    manifest = json.loads((root / "references/manifest.json").read_text())
    if not isinstance(manifest, dict):
        raise ValueError("reference manifest must be an object")
    repos = manifest["repositories"]
    if not isinstance(repos, list) or not repos:
        raise ValueError("reference manifest needs a non-empty repositories list")
    seen = set()
    for repo in repos:
        if not isinstance(repo, dict):
            raise ValueError("reference record must be an object")
        name = repo["name"]
        if not re.fullmatch(r"[a-zA-Z0-9_-]+", name) or name in seen:
            raise ValueError(f"invalid/duplicate reference name: {name}")
        seen.add(name)
        if repo["path"] != f"references/{name}":
            raise ValueError(f"reference path must be references/{name}")
        if not re.fullmatch(r"[0-9a-f]{40}", repo["commit"]):
            raise ValueError(f"invalid commit: {name}")
        if not isinstance(repo["url"], str) or not repo["url"].startswith("https://") or not repo["license"]:
            raise ValueError(f"missing URL/license: {name}")
    # Only project docs, never traverse independent upstream checkouts.
    docs = [root / "AGENTS.md", root / "design.md", root / "references/README.md"]
    docs += list((root / "docs").rglob("*.md"))
    for doc in docs:
        for target in re.findall(r"(?<!!)\[[^\]]*\]\(([^\s)]+)\)", doc.read_text()):
            if ":" in target or target.startswith("#"):
                continue
            path = (doc.parent / target.split("#", 1)[0]).resolve()
            if not path.is_relative_to(root.resolve()) or not path.exists():
                raise ValueError(f"broken/outside local link in {doc.relative_to(root)}: {target}")
    return f"required docs, local Markdown links, {len(repos)} reference records"


def app_contract(root):
    if not (root / "Cargo.toml").is_file():
        raise ValueError("root Cargo.toml missing; application not initialized")
    if not (root / "Cargo.lock").is_file():
        raise ValueError("Cargo.lock missing; generate and retain the dependency lock")
    config = tomllib.loads((root / "rust-toolchain.toml").read_text())
    channel = config["toolchain"]["channel"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        raise ValueError("pin rust-toolchain.toml to an exact release, e.g. X.Y.Z")
    if (root / "web").exists():
        package = json.loads((root / "web/package.json").read_text())
        if not isinstance(package, dict):
            raise ValueError("web/package.json must be an object")
        if not (root / "web/package-lock.json").is_file():
            raise ValueError("web/package-lock.json missing; frontend contract uses npm")
        scripts = package.get("scripts", {})
        if not isinstance(scripts, dict):
            raise ValueError("web/package.json scripts must be an object")
        for name in ("lint", "typecheck", "test", "build"):
            if not isinstance(scripts.get(name), str) or not scripts[name].strip():
                raise ValueError(f"web/package.json needs a non-interactive {name} script")
    return f"locked Rust {channel}" + (" + npm frontend" if (root / "web").exists() else " (CLI stage)")


class Runner:
    def __init__(self, root, mode, timeout, require_app=False):
        self.root, self.mode, self.timeout = root, mode, timeout
        self.require_app = require_app
        self.env = tool_environment(root)
        run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8]
        self.output = root / ".artifacts/verify" / run_id
        self.output.mkdir(parents=True)
        self.checks = []

    def record(self, name, status, detail, **extra):
        self.checks.append(dict(name=name, status=status, detail=detail, **extra))
        print(f"{status.upper():4} {name}: {detail}", flush=True)
        return status == "pass"

    def check(self, name, function):
        try:
            return self.record(name, "pass", function())
        except (ValueError, OSError, KeyError, TypeError) as error:
            return self.record(name, "fail", str(error))

    def command(self, name, argv, cwd=None):
        started = time.monotonic()
        log = self.output / f"{name}.log"
        code = None
        try:
            with log.open("w") as stream:
                result = subprocess.run(argv, cwd=cwd or self.root, stdout=stream,
                                        stderr=subprocess.STDOUT, timeout=self.timeout, check=False,
                                        env=self.env)
            code = result.returncode
            detail = f"exit={code}; log={log.relative_to(self.root)}"
        except (OSError, subprocess.TimeoutExpired) as error:
            detail = str(error)
            with log.open("a") as stream:
                stream.write(f"\n{error}\n")
        return self.record(name, "pass" if code == 0 else "fail", detail,
                           command=argv, cwd=str(cwd or self.root), exit_code=code,
                           seconds=round(time.monotonic() - started, 3), log=str(log))

    def finish(self):
        failed = any(c["status"] == "fail" for c in self.checks)
        report = dict(schema_version=1, mode=self.mode, require_app=self.require_app,
                      stage="application" if ((self.root / "Cargo.toml").exists() or (self.root / "web").exists()) else "foundation",
                      platform=platform.platform(), machine=platform.machine(),
                      created_at=datetime.now(timezone.utc).isoformat(),
                      outcome="fail" if failed else "pass", checks=self.checks)
        (self.output / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
        print(f"Report: {self.output / 'report.json'}", flush=True)
        return 1 if failed else 0


def run(args, root=ROOT):
    runner = Runner(root, args.mode, args.timeout, getattr(args, "require_app", False))
    runner.check("repository", lambda: check_repository(root))
    if args.mode == "doctor":
        for tool in ("python3", "make", "git", "cargo", "rustc", "node", "npm"):
            path = shutil.which(tool, path=runner.env.get("PATH", ""))
            if path:
                runner.command(f"version-{tool}", [tool, "--version"])
            else:
                runner.record(f"version-{tool}", "skip", "not on PATH")
        runner.record("git-root", "pass" if (root / ".git").exists() else "skip",
                      "present" if (root / ".git").exists() else "root is not a Git checkout")
    elif args.mode == "refs":
        # Missing clones are allowed in ordinary verify, but this explicit audit is strict.
        if runner.checks[0]["status"] == "pass":
            for repo in json.loads((root / "references/manifest.json").read_text())["repositories"]:
                path = root / repo["path"]
                if not (path / ".git").exists():
                    runner.record(repo["name"], "fail", "upstream checkout missing")
                    continue
                def audit(path=path, repo=repo):
                    head = subprocess.check_output(["git", "-C", str(path), "rev-parse", "HEAD"], timeout=args.timeout, text=True).strip()
                    status = subprocess.check_output(["git", "-C", str(path), "status", "--porcelain"], timeout=args.timeout, text=True)
                    if head != repo["commit"] or status:
                        raise ValueError(f"snapshot mismatch or dirty checkout: {repo['name']}")
                    return head
                try:
                    runner.check(repo["name"], audit)
                except (subprocess.SubprocessError, OSError) as error:
                    runner.record(repo["name"], "fail", str(error))
    else:
        if args.mode == "verify":
            runner.command("test-tools", [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests", "-v"])
        has_app = (root / "Cargo.toml").exists() or (root / "web").exists()
        if not has_app and args.mode == "verify" and not args.require_app:
            runner.record("application", "skip", "no application yet; only foundation checks ran")
        elif runner.check("app-contract", lambda: app_contract(root)):
            web = root / "web"
            if args.mode == "deps":
                if web.exists():
                    runner.command("npm-ci", ["npm", "ci"], web)
                runner.command("cargo-fetch", ["cargo", "fetch", "--locked"])
            else:
                # 只有前端 build 失败才阻塞 Rust（Rust 嵌入 web/dist）；
                # lint/typecheck/test 失败只记各自 fail，Rust 检查照常跑以保留独立证据。
                web_build_ok = True
                if web.exists():
                    steps = ("lint", "typecheck", "test", "build") if args.mode == "verify" else ("build",)
                    for step in steps:
                        ok = runner.command(f"web-{step}", ["npm", "run", step], web)
                        if step == "build":
                            web_build_ok = ok
                if args.mode == "verify":
                    runner.command("cargo-fmt", ["cargo", "fmt", "--all", "--", "--check"])
                    if web_build_ok:
                        runner.command("cargo-clippy", ["cargo", "clippy", "--offline", "--locked", "--all-targets", "--", "-D", "warnings"])
                        runner.command("cargo-test", ["cargo", "test", "--offline", "--locked"])
                    else:
                        runner.record("rust-checks", "skip", "frontend build failed")
                elif web_build_ok:
                    runner.command("cargo-build", ["cargo", "build", "--offline", "--locked", "--release"])
                else:
                    runner.record("cargo-build", "skip", "frontend build failed")
    return runner.finish()


def main():
    parser = argparse.ArgumentParser(description="Evidence-producing repository checks; SKIP never proves application behavior.")
    parser.add_argument("mode", choices=["doctor", "verify", "refs", "build", "deps"], help="deps explicitly downloads locked dependencies; other modes do not install tools")
    parser.add_argument("--require-app", action="store_true", help="fail verify when application is absent")
    parser.add_argument("--timeout", type=int, default=900, help="per-command timeout in seconds (default: 900)")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
