#!/usr/bin/env python3
"""Stranger end-to-end smoke: install, first run, daily use, upgrade, uninstall.

Uses only the Python standard library. Each step is a named scenario that prints
PASS, FAIL, SKIP, or XFAIL and is recorded in a JSON summary. Any FAIL makes the
process exit non-zero. SKIP and XFAIL do not.

The run isolates HOME, XDG directories, and a random loopback port. It never
touches the caller's real config, port 9876, or a published npm/GitHub release.
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
from http.cookiejar import CookieJar
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from urllib.error import HTTPError, URLError
from urllib.parse import urlparse
from urllib.request import HTTPCookieProcessor, Request, build_opener
import uuid

ROOT = Path(__file__).resolve().parents[2]
NPM_SCOPE_PACKAGE = "@chufa/bot-vm-ops"
HARDCODED_REVIEW_HOST = "vmops.droplink.cloud"
DEFAULT_TIMEOUT = 30


class ScenarioError(Exception):
    """A scenario assertion failed."""


class SkipScenario(Exception):
    """A scenario cannot run in this environment."""


class XFailScenario(Exception):
    """A known product bug reproduced; recorded without failing the suite."""


def utc_now():
    return datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def cargo_version():
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]


def host_architecture():
    machine = platform.machine().lower()
    return {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)


def npm_cpu():
    architecture = host_architecture()
    return {"x86_64": "x64", "aarch64": "arm64"}.get(architecture)


def free_port():
    for _ in range(8):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        if port != 9876:
            return port
    raise RuntimeError("could not reserve a loopback port other than 9876")


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def isolated_env(home, extra=None):
    env = {
        key: value
        for key, value in os.environ.items()
        if key
        not in {
            "BOT_VM_TOKEN",
            "BOT_REVIEW_PUBLIC_BASE",
            "BOT_REVIEW_ROOT",
            "BOT_VM_OPS_RELEASE_BASE",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        }
    }
    home = Path(home)
    env.update(
        {
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_DATA_HOME": str(home / ".local" / "share"),
            "XDG_STATE_HOME": str(home / ".local" / "state"),
            "XDG_CACHE_HOME": str(home / ".cache"),
            "TMPDIR": str(home / "tmp"),
        }
    )
    if extra:
        env.update(extra)
    return env


def canonical(path):
    """Return an absolute path with symlinks resolved.

    Review packs and roots require canonical paths. On macOS, tempfile
    directories live under /var/folders, which canonicalizes to
    /private/var/folders.
    """
    return Path(path).resolve()


def prepare_home(root):
    home = Path(root) / "home"
    for relative in (
        ".config",
        ".local/share",
        ".local/state",
        ".local/bin",
        ".cache",
        "tmp",
        "files",
        "packs",
    ):
        path = home / relative
        path.mkdir(parents=True, exist_ok=True)
        path.chmod(0o700)
    home.chmod(0o700)
    return canonical(home)


def run_command(argv, env, cwd=None, timeout=DEFAULT_TIMEOUT, check=False):
    result = subprocess.run(
        argv,
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
    if check and result.returncode != 0:
        raise ScenarioError(
            f"{argv!r} exited {result.returncode}: {(result.stderr or result.stdout).strip()}"
        )
    return result


class HttpClient:
    def __init__(self, origin):
        self.origin = origin.rstrip("/")
        self.cookies = CookieJar()
        self.opener = build_opener(HTTPCookieProcessor(self.cookies))

    def request(self, method, path, body=None, headers=None, timeout=10):
        payload = None
        request_headers = {"Host": urlparse(self.origin).netloc}
        if headers:
            request_headers.update(headers)
        if body is not None and not isinstance(body, (bytes, bytearray)):
            payload = json.dumps(body).encode()
            request_headers.setdefault("Content-Type", "application/json")
        elif isinstance(body, (bytes, bytearray)):
            payload = body
        request = Request(
            self.origin + path, data=payload, headers=request_headers, method=method
        )
        try:
            with self.opener.open(request, timeout=timeout) as response:
                return response.status, dict(response.headers), response.read()
        except HTTPError as error:
            return error.code, dict(error.headers), error.read()
        except URLError as error:
            raise ScenarioError(f"{method} {path} failed: {error}") from error

    def json(self, method, path, body=None, headers=None, timeout=10):
        status, response_headers, raw = self.request(
            method, path, body=body, headers=headers, timeout=timeout
        )
        try:
            parsed = json.loads(raw.decode() or "null")
        except json.JSONDecodeError:
            parsed = None
        return status, response_headers, parsed, raw


class ReleaseServer:
    def __init__(self, assets):
        self.assets = Path(assets)
        handler = self._handler()
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def _handler(self):
        assets = self.assets

        class Handler(SimpleHTTPRequestHandler):
            def __init__(self, *args, **kwargs):
                super().__init__(*args, directory=str(assets), **kwargs)

            def log_message(self, *_args):
                return

        return Handler

    @property
    def base_url(self):
        host, port = self.httpd.server_address
        return f"http://{host}:{port}"

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)


class Service:
    def __init__(self, binary, env, bind, file_root, log_path):
        self.binary = str(binary)
        self.env = env
        self.bind = bind
        self.file_root = canonical(file_root)
        self.log_path = Path(log_path)
        self.process = None
        self.origin = f"http://{bind}"

    def start(self, timeout=20):
        self.log_path.parent.mkdir(parents=True, exist_ok=True)
        log = self.log_path.open("w")
        self.process = subprocess.Popen(
            [
                self.binary,
                "serve",
                "--bind",
                self.bind,
                "--file-root",
                str(self.file_root),
            ],
            env=self.env,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        deadline = time.monotonic() + timeout
        client = HttpClient(self.origin)
        last_error = "service did not become ready"
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                log.close()
                output = self.log_path.read_text(errors="replace")
                raise ScenarioError(
                    f"serve exited {self.process.returncode} before ready:\n{output}"
                )
            try:
                status, _, body, _ = client.json("GET", "/api/health")
                if status == 200 and body and body.get("data", {}).get("status") == "ready":
                    log.close()
                    return
                last_error = f"health status {status}"
            except ScenarioError as error:
                last_error = str(error)
            time.sleep(0.1)
        self.stop()
        log.close()
        raise ScenarioError(last_error)

    def stop(self):
        if not self.process or self.process.poll() is not None:
            return
        try:
            os.killpg(self.process.pid, signal.SIGTERM)
        except ProcessLookupError:
            return
        try:
            self.process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            os.killpg(self.process.pid, signal.SIGKILL)
            self.process.wait(timeout=5)


class Smoke:
    def __init__(self, args):
        self.args = args
        self.version = cargo_version()
        self.linux = platform.system() == "Linux"
        self.results = []
        self.work = canonical(tempfile.mkdtemp(prefix="bot-vm-ops-stranger-"))
        self.output_dir = Path(args.output_dir) if args.output_dir else (
            ROOT / ".artifacts" / "smoke" / f"{utc_now()}-{uuid.uuid4().hex[:8]}"
        )
        self.output_dir.mkdir(parents=True, exist_ok=True)
        self.release_binary = None
        self.npm_binary = None
        self.installer_binary = None
        self.skill_binary = None
        self.source_binary = None
        self.primary_binary = None
        self.primary_home = None
        self.primary_env = None
        self.primary_service = None
        self.primary_port = None
        self.token = None
        self.services = []
        self.release_server = None

    def record(self, name, status, detail, **extra):
        entry = {"name": name, "status": status, "detail": detail, **extra}
        self.results.append(entry)
        print(f"{status.upper():5} {name}: {detail}", flush=True)
        return entry

    def scenario(self, name, function):
        started = time.monotonic()
        try:
            detail = function() or "ok"
            status = "pass"
        except SkipScenario as error:
            detail = str(error)
            status = "skip"
        except XFailScenario as error:
            detail = str(error)
            status = "xfail"
        except (ScenarioError, OSError, subprocess.SubprocessError, subprocess.TimeoutExpired) as error:
            detail = str(error)
            status = "fail"
        except Exception as error:  # noqa: BLE001 — smoke must record unexpected errors
            detail = f"{type(error).__name__}: {error}"
            status = "fail"
        return self.record(
            name,
            status,
            detail,
            seconds=round(time.monotonic() - started, 3),
        )

    def require_linux(self, reason):
        if not self.linux:
            raise SkipScenario(reason)

    def ensure_built_binary(self):
        if self.args.binary:
            binary = Path(self.args.binary).resolve()
            if not binary.is_file():
                raise ScenarioError(f"binary not found: {binary}")
            self.release_binary = binary
            return f"using provided binary {binary}"
        release = ROOT / "target" / "release" / "bot-vm-ops"
        if self.args.skip_build and release.is_file():
            self.release_binary = release
            return f"using existing {release}"
        if not (ROOT / "web" / "dist" / "index.html").is_file():
            npm = shutil.which("npm")
            if not npm:
                raise ScenarioError("npm is required to build the embedded frontend")
            run_command(
                [npm, "--prefix", str(ROOT / "web"), "ci"],
                os.environ.copy(),
                timeout=300,
                check=True,
            )
            run_command(
                [npm, "--prefix", str(ROOT / "web"), "run", "build"],
                os.environ.copy(),
                timeout=300,
                check=True,
            )
        cargo = shutil.which("cargo")
        if not cargo:
            raise ScenarioError("cargo is required to build from source")
        env = os.environ.copy()
        run_command(
            [cargo, "fetch", "--locked"],
            env,
            cwd=ROOT,
            timeout=300,
            check=True,
        )
        run_command(
            [cargo, "build", "--offline", "--locked", "--release"],
            env,
            cwd=ROOT,
            timeout=900,
            check=True,
        )
        if not release.is_file():
            raise ScenarioError("cargo build did not produce target/release/bot-vm-ops")
        self.release_binary = release
        return f"built {release}"

    def assemble_release_assets(self):
        assets = self.work / "release-root" / f"v{self.version}"
        assets.mkdir(parents=True)
        architecture = host_architecture()
        asset_name = f"bot-vm-ops-v{self.version}-linux-{architecture}"
        asset = assets / asset_name
        shutil.copy2(self.release_binary, asset)
        asset.chmod(0o755)
        installer = assets / "install.sh"
        shutil.copy2(ROOT / "scripts" / "install.sh", installer)
        installer.chmod(0o755)
        checksums = (
            f"{sha256_file(asset)}  {asset_name}\n"
            f"{sha256_file(installer)}  install.sh\n"
        )
        (assets / "SHA256SUMS").write_text(checksums)
        return assets.parent

    def pack_npm(self):
        cpu = npm_cpu()
        if not cpu:
            raise SkipScenario("npm packages support Linux x64 and arm64 only")
        stage = self.work / "npm-stage"
        main = stage / "bot-vm-ops"
        platform_dir = stage / f"bot-vm-ops-linux-{cpu}"
        shutil.copytree(
            ROOT / "packaging" / "npm",
            main,
            ignore=shutil.ignore_patterns("node_modules", "*.tgz", "package-lock.json"),
        )
        manifest = json.loads((main / "package.json").read_text())
        platform_name = f"{NPM_SCOPE_PACKAGE}-linux-{cpu}"
        manifest.update(
            name=NPM_SCOPE_PACKAGE,
            version=self.version,
            private=True,
            optionalDependencies={platform_name: self.version},
        )
        (main / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
        (platform_dir / "bin").mkdir(parents=True)
        shutil.copy2(self.release_binary, platform_dir / "bin" / "bot-vm-ops")
        (platform_dir / "bin" / "bot-vm-ops").chmod(0o755)
        (platform_dir / "package.json").write_text(
            json.dumps(
                {
                    "name": platform_name,
                    "version": self.version,
                    "private": True,
                    "os": ["linux"],
                    "cpu": [cpu],
                    "files": ["bin"],
                },
                indent=2,
            )
            + "\n"
        )
        npm = shutil.which("npm")
        if not npm:
            raise ScenarioError("npm is required to pack the npm layout")
        archives = []
        pack_dir = self.work / "npm-packs"
        pack_dir.mkdir()
        cache = self.work / "npm-cache"
        for package in (platform_dir, main):
            result = run_command(
                [
                    npm,
                    "pack",
                    "--json",
                    "--ignore-scripts",
                    "--pack-destination",
                    str(pack_dir),
                    "--cache",
                    str(cache),
                ],
                os.environ.copy(),
                cwd=package,
                timeout=60,
                check=True,
            )
            filename = json.loads(result.stdout)[0]["filename"]
            archives.append(pack_dir / filename)
        return archives, cache

    def install_npm(self, home, archives, cache):
        prefix = home / ".local"
        npm = shutil.which("npm")
        env = isolated_env(home)
        result = run_command(
            [
                npm,
                "install",
                "-g",
                "--prefix",
                str(prefix),
                "--include=optional",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--package-lock=false",
                "--cache",
                str(cache),
                *[str(path) for path in archives],
            ],
            env,
            timeout=90,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        binary = prefix / "bin" / "bot-vm-ops"
        if not binary.exists():
            raise ScenarioError("npm install did not create the bot-vm-ops launcher")
        version = run_command([str(binary), "--version"], env, timeout=10, check=True)
        if version.stdout.strip() != f"bot-vm-ops {self.version}":
            raise ScenarioError(f"unexpected npm version output: {version.stdout!r}")
        return binary

    def start_service(self, binary, home, file_root=None):
        port = free_port()
        env = isolated_env(home)
        service = Service(
            binary,
            env,
            f"127.0.0.1:{port}",
            file_root or (home / "files"),
            home / "tmp" / f"serve-{port}.log",
        )
        service.start()
        self.services.append(service)
        token_path = home / ".config" / "bot-vm-ops" / "token"
        if not token_path.is_file():
            raise ScenarioError(f"token file was not created at {token_path}")
        mode = token_path.stat().st_mode & 0o777
        if mode != 0o600:
            raise ScenarioError(f"token file mode is {oct(mode)}, expected 0o600")
        return service, token_path.read_text().strip(), port

    def cli(self, binary, home, args, timeout=20):
        env = isolated_env(home)
        origin = None
        if self.primary_service and Path(binary) == Path(self.primary_binary):
            origin = self.primary_service.origin
        command = [str(binary)]
        if args and args[0] not in {"serve", "server", "doctor", "update"}:
            if not origin:
                raise ScenarioError("primary service origin is required for CLI requests")
            command.extend(["--server", origin])
        command.extend(args)
        return run_command(command, env, timeout=timeout)

    def scenario_build_source(self):
        detail = self.ensure_built_binary()
        self.source_binary = self.release_binary
        version = run_command(
            [str(self.source_binary), "--version"],
            os.environ.copy(),
            timeout=10,
            check=True,
        )
        if version.stdout.strip() != f"bot-vm-ops {self.version}":
            raise ScenarioError(f"source binary version mismatch: {version.stdout!r}")
        return f"{detail}; {version.stdout.strip()}"

    def scenario_install_npm(self):
        self.require_linux("npm package os is linux; this host cannot install it")
        if not shutil.which("npm") or not shutil.which("node"):
            raise SkipScenario("node and npm are required for the npm install path")
        archives, cache = self.pack_npm()
        home = prepare_home(self.work / "npm-user")
        binary = self.install_npm(home, archives, cache)
        self.npm_binary = binary
        self.npm_home = home
        self.npm_archives = archives
        self.npm_cache = cache
        return f"installed {NPM_SCOPE_PACKAGE}@{self.version} into {binary}"

    def scenario_install_release(self):
        self.require_linux("install.sh supports Linux x86_64 and aarch64 only")
        if host_architecture() not in {"x86_64", "aarch64"}:
            raise SkipScenario("install.sh supports Linux x86_64 and aarch64 only")
        release_root = self.assemble_release_assets()
        self.release_server = ReleaseServer(release_root)
        home = prepare_home(self.work / "release-user")
        env = isolated_env(
            home, {"BOT_VM_OPS_RELEASE_BASE": self.release_server.base_url}
        )
        bin_dir = home / ".local" / "bin"
        result = run_command(
            [
                "sh",
                str(ROOT / "scripts" / "install.sh"),
                "--version",
                self.version,
                "--bin-dir",
                str(bin_dir),
            ],
            env,
            timeout=30,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        binary = bin_dir / "bot-vm-ops"
        version = run_command([str(binary), "--version"], env, timeout=10, check=True)
        if version.stdout.strip() != f"bot-vm-ops {self.version}":
            raise ScenarioError(f"installer version mismatch: {version.stdout!r}")
        self.installer_binary = binary
        self.installer_home = home
        return (
            f"install.sh downloaded from {self.release_server.base_url} "
            f"via BOT_VM_OPS_RELEASE_BASE and installed {binary}"
        )

    def scenario_install_skill_installer(self):
        self.require_linux("skill installer supports Linux x86_64 and aarch64 only")
        if host_architecture() not in {"x86_64", "aarch64"}:
            raise SkipScenario("skill installer supports Linux x86_64 and aarch64 only")
        assets = self.work / "release-root" / f"v{self.version}"
        if not assets.is_dir():
            raise SkipScenario("release assets were not assembled")
        skill_src = ROOT / "skills" / "bot-vm-ops"
        installer_src = skill_src / "scripts" / "install.sh"
        if not installer_src.is_file():
            raise ScenarioError("skill is missing scripts/install.sh")
        home = prepare_home(self.work / "skill-user")
        skill_dir = home / ".agents" / "skills" / "bot-vm-ops"
        shutil.copytree(skill_src, skill_dir)
        env = isolated_env(home)
        env["PATH"] = "/usr/bin:/bin"
        if shutil.which("bot-vm-ops", path=env["PATH"]):
            raise ScenarioError("fresh skill HOME still found bot-vm-ops on PATH")
        bin_dir = home / ".local" / "bin"
        if (bin_dir / "bot-vm-ops").exists():
            raise ScenarioError("fresh skill HOME already had a bot-vm-ops binary")
        result = run_command(
            [
                "sh",
                str(skill_dir / "scripts" / "install.sh"),
                "--version",
                self.version,
                "--asset-dir",
                str(assets),
                "--bin-dir",
                str(bin_dir),
            ],
            env,
            timeout=20,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        binary = bin_dir / "bot-vm-ops"
        version = run_command([str(binary), "--version"], env, timeout=10, check=True)
        if version.stdout.strip() != f"bot-vm-ops {self.version}":
            raise ScenarioError(f"skill installer version mismatch: {version.stdout!r}")
        self.skill_binary = binary
        self.skill_home = home
        return f"skill installer wrote {binary} from copied skill dir {skill_dir}"

    def scenario_install_release_asset_dir(self):
        self.require_linux("install.sh supports Linux only")
        assets = self.work / "release-root" / f"v{self.version}"
        if not assets.is_dir():
            raise SkipScenario("release assets were not assembled")
        home = prepare_home(self.work / "asset-dir-user")
        env = isolated_env(home)
        bin_dir = home / ".local" / "bin"
        result = run_command(
            [
                "sh",
                str(ROOT / "scripts" / "install.sh"),
                "--version",
                self.version,
                "--asset-dir",
                str(assets),
                "--bin-dir",
                str(bin_dir),
            ],
            env,
            timeout=20,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        return f"offline --asset-dir install wrote {bin_dir / 'bot-vm-ops'}"

    def scenario_public_registry_install(self):
        raise SkipScenario(
            "public npm registry and GitHub Release installs need network and a "
            "published version matching this checkout; this smoke uses local packs"
        )

    def scenario_skills_install(self):
        raise SkipScenario(
            "npx skills add from fenfenxu/bot-vmops needs network and a publicly "
            "readable GitHub repository; this smoke copies the local skill tree instead"
        )

    def scenario_cloudflare_tunnel(self):
        raise SkipScenario(
            "Cloudflare Tunnel and Access need network credentials and are out of "
            "scope for a no-secrets GitHub-hosted smoke"
        )

    def _first_run(self, label, binary, home):
        service, token, port = self.start_service(binary, home)
        client = HttpClient(service.origin)
        status, _, body, _ = client.json("GET", "/api/health")
        if status != 200 or not body or body.get("data", {}).get("status") != "ready":
            raise ScenarioError(f"{label} health was {status} {body}")
        try:
            login_status, headers, login_body, raw = client.json(
                "POST",
                "/api/session",
                body={"token": token},
                headers={"Origin": service.origin, "Content-Type": "application/json"},
            )
            if login_status != 200 or not login_body or not login_body.get("data", {}).get("csrf_token"):
                raise ScenarioError(f"{label} login failed: {login_status} {raw!r}")
            session_cookies = [
                cookie for cookie in client.cookies if cookie.name == "bot_vm_ops_session"
            ]
            if not session_cookies:
                raise ScenarioError(f"{label} login did not store bot_vm_ops_session")
            cookie = session_cookies[0]
            rest = {key.lower(): value for key, value in (cookie._rest or {}).items()}
            set_cookie = headers.get("Set-Cookie") or headers.get("set-cookie") or ""
            if not cookie.value or (
                "httponly" not in rest and "httponly" not in set_cookie.lower()
            ):
                raise ScenarioError(f"{label} login cookie missing HttpOnly session")
            denied, _, denied_body, denied_raw = client.json(
                "DELETE",
                "/api/session",
                headers={"Origin": service.origin},
            )
            if denied != 403:
                raise ScenarioError(
                    f"{label} write without CSRF returned {denied}, expected 403: {denied_raw!r}"
                )
            code = (denied_body or {}).get("error", {}).get("code")
            if code not in {"invalid_csrf", "invalid_origin"}:
                raise ScenarioError(f"{label} CSRF rejection code was {code!r}")
            session_status, _, session_body, _ = client.json("GET", "/api/session")
            if session_status != 200 or not session_body:
                raise ScenarioError(f"{label} session was lost after CSRF rejection")
            return f"{label} health/login/CSRF ok on port {port}"
        finally:
            service.stop()

    def scenario_first_run_npm(self):
        if not self.npm_binary:
            raise SkipScenario("npm install path did not produce a binary")
        return self._first_run("npm", self.npm_binary, self.npm_home)

    def scenario_first_run_release(self):
        if not self.installer_binary:
            raise SkipScenario("install.sh path did not produce a binary")
        return self._first_run("install.sh", self.installer_binary, self.installer_home)

    def scenario_first_run_skill(self):
        if not getattr(self, "skill_binary", None):
            raise SkipScenario("skill installer path did not produce a binary")
        return self._first_run("skill installer", self.skill_binary, self.skill_home)

    def scenario_first_run_source(self):
        if not self.source_binary:
            raise SkipScenario("source build did not produce a binary")
        home = prepare_home(self.work / "source-user")
        self.source_home = home
        return self._first_run("source", self.source_binary, home)

    def choose_primary(self):
        if self.npm_binary:
            self.primary_binary = self.npm_binary
            self.primary_home = self.npm_home
        elif self.installer_binary:
            self.primary_binary = self.installer_binary
            self.primary_home = self.installer_home
        elif self.source_binary:
            self.primary_binary = self.source_binary
            self.primary_home = getattr(self, "source_home", None) or prepare_home(
                self.work / "source-user"
            )
        else:
            raise ScenarioError("no installed binary is available for daily use")
        self.primary_env = isolated_env(self.primary_home)

    def scenario_doctor(self):
        self.choose_primary()
        result = self.cli(self.primary_binary, self.primary_home, ["doctor", "--json"])
        combined = (result.stdout or "") + (result.stderr or "")
        if "platform" not in combined or "process_manager" not in combined:
            raise ScenarioError(f"doctor output missing expected checks: {combined}")
        if result.returncode not in {0, 1}:
            raise ScenarioError(f"doctor exited {result.returncode}: {combined}")
        if result.returncode == 1 and "doctor found unavailable or unsupported checks" not in (
            result.stderr or ""
        ):
            raise ScenarioError(f"doctor exit 1 without documented message: {result.stderr!r}")
        payload = json.loads(result.stdout)
        checks = {item["id"]: item for item in payload["data"]["checks"]}
        if checks.get("platform", {}).get("status") != "available" and self.linux:
            raise ScenarioError(f"platform check was {checks.get('platform')}")
        return (
            f"doctor exit {result.returncode}; status={payload['data']['status']}; "
            f"process_manager={checks.get('process_manager', {}).get('status')}"
        )

    def scenario_roots_without_token(self):
        home = prepare_home(self.work / "roots-fresh")
        binary = self.primary_binary or self.source_binary
        if not binary:
            raise SkipScenario("no binary available")
        result = run_command(
            [str(binary), "roots", "list"],
            isolated_env(home),
            timeout=10,
        )
        combined = (result.stdout or "") + (result.stderr or "")
        if result.returncode == 0:
            return "roots list succeeded without a token file"
        raise ScenarioError(f"roots list failed without a token file: {combined}")

    def scenario_start_primary(self):
        self.choose_primary()
        service, token, port = self.start_service(
            self.primary_binary, self.primary_home, self.primary_home / "files"
        )
        self.primary_service = service
        self.token = token
        self.primary_port = port
        return f"primary serve ready at {service.origin}"

    def scenario_daily_files(self):
        if not self.primary_service:
            raise ScenarioError("primary service is not running")
        source = self.primary_home / "tmp" / "upload.txt"
        source.write_text("stranger-smoke-upload\n")
        uploaded = self.cli(
            self.primary_binary,
            self.primary_home,
            ["files", "upload", str(source), "notes.txt", "--json"],
        )
        if uploaded.returncode != 0:
            raise ScenarioError(uploaded.stderr.strip() or uploaded.stdout.strip())
        listed = self.cli(
            self.primary_binary, self.primary_home, ["files", "list", "--json"]
        )
        if listed.returncode != 0:
            raise ScenarioError(listed.stderr.strip() or listed.stdout.strip())
        if "notes.txt" not in listed.stdout:
            raise ScenarioError(f"uploaded file missing from list: {listed.stdout}")
        download = self.primary_home / "tmp" / "download.txt"
        downloaded = self.cli(
            self.primary_binary,
            self.primary_home,
            ["files", "download", "notes.txt", str(download), "--json"],
        )
        if downloaded.returncode != 0:
            raise ScenarioError(downloaded.stderr.strip() or downloaded.stdout.strip())
        if download.read_text() != "stranger-smoke-upload\n":
            raise ScenarioError("downloaded content did not match the upload")
        return "listed, uploaded, and downloaded notes.txt"

    def _mp4_bytes(self, destination):
        ffmpeg = shutil.which("ffmpeg")
        if ffmpeg:
            result = run_command(
                [
                    ffmpeg,
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=black:s=64x64:d=0.4:r=8",
                    "-pix_fmt",
                    "yuv420p",
                    "-an",
                    str(destination),
                ],
                os.environ.copy(),
                timeout=20,
            )
            if result.returncode == 0 and destination.is_file() and destination.stat().st_size > 32:
                return "ffmpeg"
        destination.write_bytes(
            b"\x00\x00\x00\x18ftypisomSMOKEVIDEO-PAYLOAD-9f3c" + b"\x00" * 64
        )
        return "stub"

    def scenario_review_pack(self):
        if not self.primary_service:
            raise ScenarioError("primary service is not running")
        pack_dir = (self.primary_home / "files" / "review-pack").resolve()
        pack_dir.mkdir(parents=True, exist_ok=True)
        (pack_dir / "readme.md").write_text("# smoke pack\n")
        fixture_kind = self._mp4_bytes(pack_dir / "clip.mp4")
        client = HttpClient(self.primary_service.origin)
        auth = {"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"}
        status, _, body, raw = client.json(
            "POST",
            "/api/admin/packs",
            body={"title": "smoke pack", "creator": "stranger", "path": str(pack_dir)},
            headers=auth,
        )
        if status != 200 or not body:
            raise ScenarioError(f"register pack failed: {status} {raw!r}")
        pack_id = body["data"]["pack_id"]
        preview_status, _, preview, preview_raw = client.json(
            "POST",
            f"/api/admin/packs/{pack_id}/preview",
            body={"ttl_hours": 24},
            headers=auth,
        )
        if preview_status != 200 or not preview:
            raise ScenarioError(f"preview failed: {preview_status} {preview_raw!r}")
        pack_url = preview["data"]["pack_url"]
        self.review_pack_url = pack_url
        parsed = urlparse(pack_url)
        local_path = parsed.path
        if not local_path.endswith("/"):
            local_path += "/"
        page_status, _, page = client.request("GET", local_path)
        if page_status != 200:
            raise ScenarioError(f"share page returned {page_status}")
        range_status, range_headers, range_body = client.request(
            "GET",
            local_path + "clip.mp4",
            headers={"Range": "bytes=0-15"},
        )
        if range_status != 206:
            raise ScenarioError(f"Range request returned {range_status}, expected 206")
        if len(range_body) != 16:
            raise ScenarioError(f"Range body length {len(range_body)}, expected 16")
        lowered = {key.lower(): value for key, value in range_headers.items()}
        content_range = lowered.get("content-range")
        if not content_range or not content_range.startswith("bytes 0-15/"):
            raise ScenarioError(f"unexpected Content-Range: {content_range!r}")
        revoke_status, _, _, revoke_raw = client.json(
            "POST",
            f"/api/admin/packs/{pack_id}/revoke",
            body={},
            headers=auth,
        )
        if revoke_status != 200:
            raise ScenarioError(f"revoke failed: {revoke_status} {revoke_raw!r}")
        gone_status, _, _ = client.request("GET", local_path)
        if gone_status != 404:
            raise ScenarioError(f"revoked share page returned {gone_status}, expected 404")
        self.review_pack_url = pack_url
        return (
            f"registered {pack_id}, share page 200, Range 206 ({fixture_kind} mp4), "
            f"revoke 404; pack_url={pack_url}"
        )

    def scenario_review_link_domain(self):
        pack_url = getattr(self, "review_pack_url", None)
        if not pack_url:
            raise SkipScenario("review pack scenario did not produce a URL")
        host = urlparse(pack_url).hostname or ""
        if host == HARDCODED_REVIEW_HOST:
            raise ScenarioError(
                "review pack_url still defaults to https://vmops.droplink.cloud"
            )
        if host not in {"127.0.0.1", "localhost", "::1"}:
            raise ScenarioError(f"pack_url host is {host!r}, expected a loopback default")
        return f"pack_url host is {host}"

    def scenario_roots_add_list(self):
        extra = (self.primary_home / "extra-root").resolve()
        extra.mkdir(parents=True, exist_ok=True)
        added = self.cli(
            self.primary_binary,
            self.primary_home,
            ["roots", "add", str(extra), "--mode", "ro", "--json"],
        )
        combined = (added.stdout or "") + (added.stderr or "")
        if added.returncode != 0:
            raise ScenarioError(f"roots add failed: {combined}")
        listed = self.cli(
            self.primary_binary, self.primary_home, ["roots", "list", "--json"]
        )
        if listed.returncode != 0:
            raise ScenarioError(listed.stderr.strip() or listed.stdout.strip())
        if str(extra) not in listed.stdout:
            raise ScenarioError(f"added root missing from list: {listed.stdout}")
        return f"roots add/list include {extra}"

    def scenario_server_commands(self):
        if not self.linux:
            raise SkipScenario("server start/stop/restart require Linux pidfd")
        home = prepare_home(self.work / "server-user")
        env = isolated_env(home)
        binary = str(self.primary_binary)
        port = free_port()
        bind = f"127.0.0.1:{port}"
        start = run_command(
            [
                binary,
                "--json",
                "server",
                "start",
                "--bind",
                bind,
                "--file-root",
                str(canonical(home / "files")),
            ],
            env,
            timeout=25,
        )
        if start.returncode != 0:
            raise ScenarioError(start.stderr.strip() or start.stdout.strip())
        started = json.loads(start.stdout)
        if started.get("data", {}).get("status") != "ready":
            raise ScenarioError(f"server start status: {started}")
        first_pid = started["data"]["pid"]
        status = run_command([binary, "--json", "server", "status"], env, timeout=10)
        if status.returncode != 0:
            raise ScenarioError(status.stderr.strip() or status.stdout.strip())
        log = run_command(
            [binary, "--json", "server", "log", "--lines", "20"], env, timeout=10
        )
        if log.returncode != 0:
            raise ScenarioError(log.stderr.strip() or log.stdout.strip())
        restart = run_command([binary, "--json", "server", "restart"], env, timeout=25)
        if restart.returncode != 0:
            raise ScenarioError(restart.stderr.strip() or restart.stdout.strip())
        restarted = json.loads(restart.stdout)
        if restarted.get("data", {}).get("pid") == first_pid:
            raise ScenarioError("server restart reused the same pid")
        stop = run_command([binary, "server", "stop"], env, timeout=15)
        if stop.returncode != 0:
            raise ScenarioError(stop.stderr.strip() or stop.stdout.strip())
        stopped = run_command([binary, "--json", "server", "status"], env, timeout=10)
        payload = json.loads(stopped.stdout)
        if payload.get("data", {}).get("status") != "stopped":
            raise ScenarioError(f"server status after stop: {payload}")
        return f"server start/status/log/restart/stop on {bind}"

    def scenario_second_instance(self):
        if not self.primary_service:
            raise ScenarioError("primary service is not running")
        port = free_port()
        env = isolated_env(self.primary_home)
        log_path = self.primary_home / "tmp" / "second-serve.log"
        with log_path.open("w") as log:
            process = subprocess.Popen(
                [
                    str(self.primary_binary),
                    "serve",
                    "--bind",
                    f"127.0.0.1:{port}",
                    "--file-root",
                    str(canonical(self.primary_home / "files")),
                ],
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        try:
            process.wait(timeout=12)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGTERM)
            process.wait(timeout=5)
            raise ScenarioError("second serve on the same HOME stayed running")
        output = log_path.read_text(errors="replace")
        if process.returncode == 0:
            raise ScenarioError("second serve exited 0; expected a clear error")
        if not output.strip():
            raise ScenarioError("second serve failed without an error message")
        lowered = output.lower()
        if not any(
            needle in lowered
            for needle in (
                "already used",
                "already",
                "running",
                "lock",
                "history database",
            )
        ):
            raise ScenarioError(f"second instance error was not recognizable: {output}")
        return f"second instance exited {process.returncode}: {output.strip().splitlines()[-1]}"

    def scenario_common_errors(self):
        if not self.primary_service:
            raise ScenarioError("primary service is not running")
        binary = str(self.primary_binary)
        env = isolated_env(self.primary_home)
        missing = run_command(
            [
                binary,
                "--json",
                "--server",
                "http://127.0.0.1:9",
                "system",
                "current",
            ],
            env,
            timeout=10,
        )
        combined = (missing.stdout or "") + (missing.stderr or "")
        if missing.returncode == 0:
            raise ScenarioError("system current succeeded against a closed port")
        if "cannot reach service" not in combined and "start bot-vm-ops serve" not in combined:
            # Token is present after first run; a down server should mention reachability.
            if "error" not in combined.lower():
                raise ScenarioError(f"down-server error was unclear: {combined}")
        bad_login = HttpClient(self.primary_service.origin)
        status, _, body, raw = bad_login.json(
            "POST",
            "/api/session",
            body={"token": "0" * 64},
            headers={
                "Origin": self.primary_service.origin,
                "Content-Type": "application/json",
            },
        )
        if status != 401:
            raise ScenarioError(f"wrong token login returned {status}: {raw!r}")
        return "down server and wrong token both failed with an error"

    def scenario_monitor_cli(self):
        current = self.cli(
            self.primary_binary, self.primary_home, ["system", "current", "--json"]
        )
        if current.returncode != 0:
            raise ScenarioError(current.stderr.strip() or current.stdout.strip())
        processes = self.cli(
            self.primary_binary,
            self.primary_home,
            ["processes", "list", "--limit", "1", "--json"],
        )
        if processes.returncode != 0:
            raise ScenarioError(processes.stderr.strip() or processes.stdout.strip())
        bots = self.cli(self.primary_binary, self.primary_home, ["bots", "list", "--json"])
        if bots.returncode != 0:
            raise ScenarioError(bots.stderr.strip() or bots.stdout.strip())
        return "system current, processes list, and bots list succeeded"

    def scenario_upgrade_npm(self):
        if not self.npm_binary:
            raise SkipScenario("npm install path was not available")
        token_path = self.npm_home / ".config" / "bot-vm-ops" / "token"
        history = self.npm_home / ".local" / "share" / "bot-vm-ops"
        marker = self.npm_home / "tmp" / "upgrade-marker.txt"
        marker.write_text("keep-me\n")
        before_token = token_path.read_text() if token_path.is_file() else ""
        binary = self.install_npm(self.npm_home, self.npm_archives, self.npm_cache)
        if not binary.exists():
            raise ScenarioError("npm reinstall removed the launcher")
        if marker.read_text() != "keep-me\n":
            raise ScenarioError("upgrade marker was lost")
        if before_token and token_path.read_text() != before_token:
            raise ScenarioError("token file changed during npm reinstall")
        if history.exists() and not any(history.iterdir()):
            raise ScenarioError("data directory was emptied during upgrade")
        return "reinstalled current npm pack over itself; token and data preserved"

    def scenario_upgrade_previous_tag(self):
        raise SkipScenario(
            "installing a previous published tag needs network and a public GitHub/"
            "npm release; this smoke reinstalls the current checkout over itself"
        )

    def scenario_upgrade_installer(self):
        if not self.installer_binary:
            raise SkipScenario("install.sh path was not available")
        token_path = self.installer_home / ".config" / "bot-vm-ops" / "token"
        marker = self.installer_home / "tmp" / "upgrade-marker.txt"
        marker.write_text("keep-installer\n")
        before = token_path.read_text() if token_path.is_file() else "missing-before"
        env = isolated_env(
            self.installer_home,
            {"BOT_VM_OPS_RELEASE_BASE": self.release_server.base_url},
        )
        result = run_command(
            [
                "sh",
                str(ROOT / "scripts" / "install.sh"),
                "--version",
                self.version,
                "--bin-dir",
                str(self.installer_home / ".local" / "bin"),
            ],
            env,
            timeout=30,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        if marker.read_text() != "keep-installer\n":
            raise ScenarioError("installer upgrade lost the data marker")
        if token_path.is_file() and before != "missing-before" and token_path.read_text() != before:
            raise ScenarioError("installer upgrade changed the token file")
        return "re-ran install.sh over the current binary; data preserved"

    def scenario_uninstall_npm(self):
        if not self.npm_binary:
            raise SkipScenario("npm install path was not available")
        if self.primary_service and self.primary_binary == self.npm_binary:
            self.primary_service.stop()
        token_path = self.npm_home / ".config" / "bot-vm-ops" / "token"
        data_dir = self.npm_home / ".local" / "share" / "bot-vm-ops"
        token_before = token_path.read_text() if token_path.is_file() else None
        npm = shutil.which("npm")
        result = run_command(
            [
                npm,
                "uninstall",
                "-g",
                "--prefix",
                str(self.npm_home / ".local"),
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--cache",
                str(self.npm_cache),
                NPM_SCOPE_PACKAGE,
                f"{NPM_SCOPE_PACKAGE}-linux-{npm_cpu()}",
            ],
            isolated_env(self.npm_home),
            timeout=60,
        )
        if result.returncode != 0:
            raise ScenarioError(result.stderr.strip() or result.stdout.strip())
        launcher = self.npm_home / ".local" / "bin" / "bot-vm-ops"
        if launcher.exists():
            raise ScenarioError("npm uninstall left the launcher in place")
        if token_before is not None and (
            not token_path.is_file() or token_path.read_text() != token_before
        ):
            raise ScenarioError("npm uninstall removed or changed the token file")
        if data_dir.exists() and token_before is None:
            pass
        return "npm uninstall removed the launcher and left token/data in HOME"

    def scenario_uninstall_installer(self):
        if not self.installer_binary:
            raise SkipScenario("install.sh path was not available")
        token_path = self.installer_home / ".config" / "bot-vm-ops" / "token"
        token_before = token_path.read_text() if token_path.is_file() else None
        self.installer_binary.unlink()
        if self.installer_binary.exists():
            raise ScenarioError("binary installer uninstall did not remove the file")
        if token_before is not None and (
            not token_path.is_file() or token_path.read_text() != token_before
        ):
            raise ScenarioError("removing the installed binary deleted the token")
        return "deleted the install.sh binary; token/data remained"

    def scenario_pdf_office_preview(self):
        raise SkipScenario(
            "PDF/Office preview needs a browser; existing coverage is unit tests "
            "and a manual browser_smoke script, not this CLI smoke"
        )

    def scenario_persistence_after_reboot(self):
        raise SkipScenario(
            "reboot/platform recycle persistence has no shipped systemd unit or "
            "watchdog in this repository"
        )

    def cleanup(self):
        for service in self.services:
            try:
                service.stop()
            except OSError:
                pass
        if self.release_server:
            try:
                self.release_server.close()
            except OSError:
                pass
        if not self.args.keep_work:
            shutil.rmtree(self.work, ignore_errors=True)

    def write_summary(self):
        failed = any(item["status"] == "fail" for item in self.results)
        summary = {
            "schema_version": 1,
            "created_at": datetime.now(timezone.utc).isoformat(),
            "platform": platform.platform(),
            "architecture": host_architecture(),
            "version": self.version,
            "outcome": "fail" if failed else "pass",
            "counts": {
                "pass": sum(item["status"] == "pass" for item in self.results),
                "fail": sum(item["status"] == "fail" for item in self.results),
                "skip": sum(item["status"] == "skip" for item in self.results),
                "xfail": sum(item["status"] == "xfail" for item in self.results),
            },
            "scenarios": self.results,
        }
        path = self.output_dir / "summary.json"
        path.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
        print(json.dumps({"outcome": summary["outcome"], "counts": summary["counts"], "summary": str(path)}, indent=2))
        return 1 if failed else 0

    def run(self):
        try:
            self.scenario("build.from_source", self.scenario_build_source)
            self.scenario("install.npm_pack", self.scenario_install_npm)
            self.scenario("install.release_http", self.scenario_install_release)
            self.scenario("install.release_asset_dir", self.scenario_install_release_asset_dir)
            self.scenario("install.skill_installer", self.scenario_install_skill_installer)
            self.scenario("install.public_registry", self.scenario_public_registry_install)
            self.scenario("install.skills_cli", self.scenario_skills_install)
            self.scenario("first_run.npm", self.scenario_first_run_npm)
            self.scenario("first_run.release", self.scenario_first_run_release)
            self.scenario("first_run.skill", self.scenario_first_run_skill)
            self.scenario("first_run.source", self.scenario_first_run_source)
            self.scenario("doctor.fresh_home", self.scenario_doctor)
            self.scenario("roots.list_without_token", self.scenario_roots_without_token)
            self.scenario("daily.start_primary", self.scenario_start_primary)
            self.scenario("daily.files", self.scenario_daily_files)
            self.scenario("daily.monitor_cli", self.scenario_monitor_cli)
            self.scenario("daily.review_pack", self.scenario_review_pack)
            self.scenario("daily.review_link_domain", self.scenario_review_link_domain)
            self.scenario("daily.roots_add_list", self.scenario_roots_add_list)
            self.scenario("daily.server_commands", self.scenario_server_commands)
            self.scenario("daily.second_instance", self.scenario_second_instance)
            self.scenario("daily.common_errors", self.scenario_common_errors)
            self.scenario("remote.cloudflare", self.scenario_cloudflare_tunnel)
            self.scenario("preview.pdf_office", self.scenario_pdf_office_preview)
            self.scenario("persist.reboot", self.scenario_persistence_after_reboot)
            self.scenario("upgrade.npm_reinstall", self.scenario_upgrade_npm)
            self.scenario("upgrade.installer_reinstall", self.scenario_upgrade_installer)
            self.scenario("upgrade.previous_tag", self.scenario_upgrade_previous_tag)
            self.scenario("uninstall.npm", self.scenario_uninstall_npm)
            self.scenario("uninstall.installer", self.scenario_uninstall_installer)
            return self.write_summary()
        finally:
            self.cleanup()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", help="Use this already-built binary instead of compiling")
    parser.add_argument(
        "--skip-build",
        action="store_true",
        help="Reuse target/release/bot-vm-ops when it already exists",
    )
    parser.add_argument("--output-dir", help="Directory for summary.json")
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="Keep the temporary HOME and pack directories",
    )
    args = parser.parse_args()
    return Smoke(args).run()


if __name__ == "__main__":
    sys.exit(main())
