#!/usr/bin/env python3
"""Check Bot VM Ops login lockout against the real serve binary.

The property: after one client receives HTTP 429 login_rate_limited, every
later failed login from that same client stays 429 while other clients fill
the in-memory map, up to MAX_LOGIN_CLIENTS fresh clients. The constants are
read from src/session.rs. Exit 0 means the property held. Exit 1 means the
running binary broke it. Exit 2 means the harness could not run the binary.
"""

from __future__ import annotations

import http.client
import json
import os
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
SESSION = ROOT / "src" / "session.rs"
EVIDENCE = Path(os.environ.get("EVIDENCE_PATH", ROOT / ".artifacts" / "verify-login-lockout" / "result.json"))
WRONG_TOKEN = "0" * 64


def die(message: str, code: int = 2) -> None:
    print(message, file=sys.stderr)
    raise SystemExit(code)


def parse_expr(source: str, name: str) -> int:
    match = re.search(rf"const {name}: \w+ = ([^;]+);", source)
    if not match:
        die(f"cannot find {name} in {SESSION}")
    expr = match.group(1).strip()
    if name.endswith("WINDOW") or name.endswith("LOCKOUT"):
        duration = re.fullmatch(r"Duration::from_secs\(([^)]+)\)", expr)
        if not duration:
            die(f"unexpected {name} expression: {expr}")
        expr = duration.group(1)
    if not re.fullmatch(r"[0-9 +\-*]+", expr):
        die(f"refusing to evaluate {name} = {expr}")
    return int(eval(expr, {"__builtins__": {}}, {}))  # noqa: S307 — digits and arithmetic only


def constants() -> dict:
    text = SESSION.read_text()
    for needle in ("fn record_failure", "fn login_locked", "async fn login", "fn client_ip"):
        if needle not in text:
            die(f"{SESSION} no longer contains {needle}")
    return {
        "max_failures": parse_expr(text, "LOGIN_MAX_FAILURES"),
        "window_secs": parse_expr(text, "LOGIN_WINDOW"),
        "lockout_secs": parse_expr(text, "LOGIN_LOCKOUT"),
        "max_clients": parse_expr(text, "MAX_LOGIN_CLIENTS"),
    }


def crate_version() -> str:
    match = re.search(r'(?m)^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text())
    if not match:
        die("Cargo.toml has no package version")
    return match.group(1)


def build() -> Path:
    binary = ROOT / "target" / "debug" / "bot-vm-ops"
    print("cargo build --offline --locked --bin bot-vm-ops", file=sys.stderr)
    result = subprocess.run(
        ["cargo", "build", "--offline", "--locked", "--bin", "bot-vm-ops"],
        cwd=ROOT,
        check=False,
    )
    if result.returncode != 0 or not binary.is_file():
        die(f"cargo build failed (exit {result.returncode})")
    return binary


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def mkdir_private(path: Path) -> None:
    path.mkdir(mode=0o700)
    path.chmod(0o700)


class Server:
    def __init__(self, binary: Path):
        self.scratch = Path(tempfile.mkdtemp(prefix="bot-vm-ops-lockout-"))
        self.data = self.scratch / "data"
        mkdir_private(self.data)
        self.port = free_port()
        self.origin = f"http://127.0.0.1:{self.port}"
        self.log = self.scratch / "serve.log"
        self.proc = subprocess.Popen(
            [
                str(binary),
                "serve",
                "--bind",
                f"127.0.0.1:{self.port}",
                "--token-file",
                str(self.data / "token"),
                "--data-dir",
                str(self.data),
                "--web-origin",
                self.origin,
                "--no-grok-discovery",
            ],
            cwd=self.scratch,
            stdout=self.log.open("w"),
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

    def wait_until_listening(self) -> None:
        deadline = time.time() + 30
        while time.time() < deadline:
            if self.proc.poll() is not None:
                die(f"serve exited {self.proc.returncode}:\n{self.log.read_text()[-2000:]}")
            text = self.log.read_text() if self.log.exists() else ""
            if f"listening on http://127.0.0.1:{self.port}" in text:
                token = (self.data / "token").read_text().strip() if (self.data / "token").exists() else ""
                mode = (self.data / "token").stat().st_mode & 0o777 if token else 0
                if re.fullmatch(r"[0-9a-f]{64}", token) and mode == 0o600 and token != WRONG_TOKEN:
                    return
            time.sleep(0.2)
        die(f"serve did not listen:\n{self.log.read_text()[-2000:]}")

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait(timeout=5)
        shutil.rmtree(self.scratch, ignore_errors=True)


def login(conn: http.client.HTTPConnection, origin: str, ip: str) -> tuple[int, str]:
    body = json.dumps({"token": WRONG_TOKEN}).encode()

    def once() -> tuple[int, str]:
        conn.request(
            "POST",
            "/api/session",
            body=body,
            headers={
                "Origin": origin,
                "Content-Type": "application/json",
                "CF-Connecting-IP": ip,
                "Connection": "keep-alive",
            },
        )
        response = conn.getresponse()
        payload = json.loads(response.read().decode())
        return response.status, payload.get("error", {}).get("code", "")

    try:
        return once()
    except (http.client.HTTPException, OSError, json.JSONDecodeError):
        conn.close()
        return once()


def filler_ip(index: int) -> str:
    return f"10.{(index >> 16) & 0xFF}.{(index >> 8) & 0xFF}.{index & 0xFF}"


def write_result(result: dict) -> None:
    EVIDENCE.parent.mkdir(parents=True, exist_ok=True)
    EVIDENCE.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    os.chmod(EVIDENCE, stat.S_IRUSR | stat.S_IWUSR | stat.S_IRGRP | stat.S_IROTH)


def main() -> int:
    consts = constants()
    version = crate_version()
    binary = build()
    server = Server(binary)
    started = time.time()
    result: dict = {
        "property": "a client that has just been locked out stays locked while other clients fill the login map",
        "version": version,
        "binary": str(binary),
        "constants": consts,
        "sync_commit": "3b3992fe0e571edf1c9d007c2c234c079db77971",
        "covered_file_commit": "d71d2167d49daf6ae5da1f5bd95c609018903cba",
    }
    code = 2
    try:
        server.wait_until_listening()
        result["origin"] = server.origin
        conn = http.client.HTTPConnection("127.0.0.1", server.port, timeout=30)
        victim = "192.0.2.50"
        for attempt in range(1, consts["max_failures"]):
            status, error = login(conn, server.origin, victim)
            if (status, error) != (401, "unauthorized"):
                result.update(phase="lockout_did_not_engage", attempt=attempt, http=status, error=error,
                              counterexample="the failure that should still be under the limit was not HTTP 401 unauthorized")
                code = 1
                return code
        status, error = login(conn, server.origin, victim)
        if (status, error) != (429, "login_rate_limited"):
            result.update(
                phase="lockout_did_not_engage",
                attempt=consts["max_failures"],
                http=status,
                error=error,
                counterexample=(
                    f"POST /api/session as {victim} failed {consts['max_failures']} times and the last response "
                    f"was HTTP {status} {error}, not 429 login_rate_limited. "
                    "login() did not keep the client locked after LoginLimiter::record_failure crossed LOGIN_MAX_FAILURES."
                ),
            )
            code = 1
            return code
        for index in range(1, consts["max_clients"] + 1):
            status, error = login(conn, server.origin, filler_ip(index))
            if (status, error) != (401, "unauthorized"):
                result.update(
                    phase="clients_not_distinct",
                    filler=index,
                    http=status,
                    error=error,
                    counterexample="a fresh CF-Connecting-IP did not get its own failure bucket",
                )
                code = 1
                return code
            status, error = login(conn, server.origin, victim)
            if (status, error) != (429, "login_rate_limited"):
                result.update(
                    phase="lockout_evicted",
                    fillers=index,
                    http=status,
                    error=error,
                    counterexample=(
                        f"1. Five failed POST /api/session calls from CF-Connecting-IP {victim} "
                        f"make login() return 429 login_rate_limited (LoginLimiter::record_failure sets locked_until). "
                        f"2. {index} other addresses then fail once each. "
                        f"3. record_failure evicts the oldest window_start once entries.len() reaches "
                        f"MAX_LOGIN_CLIENTS ({consts['max_clients']}), including a client whose locked_until is still in the future. "
                        f"4. The next failed login from {victim} is HTTP {status} {error} instead of 429 login_rate_limited."
                    ),
                )
                code = 1
                return code
            if index % 512 == 0:
                print(f"fillers {index}/{consts['max_clients']} still locked", file=sys.stderr)
        result.update(phase="passed", fillers=consts["max_clients"], http=429, error="login_rate_limited")
        code = 0
        return code
    finally:
        result["seconds"] = round(time.time() - started, 3)
        result["exit"] = code
        write_result(result)
        print(json.dumps({"phase": result.get("phase"), "exit": code, "evidence": str(EVIDENCE)}, ensure_ascii=False))
        server.stop()


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except BrokenPipeError:
        raise SystemExit(2)
