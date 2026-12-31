#!/usr/bin/env python3
"""Run bounded slow-client and crash-recovery checks against a local service."""

import argparse
import base64
from datetime import datetime, timezone
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import platform
import queue
import select
import shutil
import signal
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
from urllib.parse import urlsplit
import urllib.request
import uuid


ROOT = Path(__file__).resolve().parents[2]
EXIT_FAILED = 1
EXIT_UNVERIFIED = 2
DEFAULT_STARTUP_TIMEOUT = 10.0
MAX_STARTUP_TIMEOUT = 30.0
PLANNED_ACTIVE_AND_CLEANUP_SECONDS = 180.0
MAX_CLEANUP_RESERVE_SECONDS = 15.0
MAX_ACTIVE_WORK_SECONDS = PLANNED_ACTIVE_AND_CLEANUP_SECONDS - MAX_CLEANUP_RESERVE_SECONDS
DEFAULT_SLOW_SECONDS = 20.0
MAX_SLOW_SECONDS = 20.0
MAX_RESPONSE_BYTES = 1024 * 1024
MAX_LOG_BYTES = 256 * 1024
MAX_LOG_LINES = 128
MAX_WS_HEADER_BYTES = 16 * 1024
MAX_WS_FRAME_BYTES = 131072
MAX_WS_DRAIN_BYTES = 1024 * 1024
MAX_WS_DRAIN_FRAMES = 256
UPLOAD_DECLARED_BYTES = 1024 * 1024
UPLOAD_PREFIX_BYTES = 64 * 1024
UPLOAD_TEMP_PREFIX = ".bot-vm-upload-"


class ProbeError(RuntimeError):
    pass


class ServiceStartError(ProbeError):
    def __init__(self, message, service, exit_code):
        super().__init__(message)
        self.service = service
        self.exit_code = exit_code


class BudgetExceeded(ProbeError):
    pass


class WallClockBudget:
    """Interrupt the active probe before the planned cleanup reserve begins."""

    def __init__(self, seconds):
        self.seconds = seconds
        self.active = False
        self.previous_handler = None
        self.previous_timer = None

    def _expired(self, _signum, _frame):
        raise BudgetExceeded(
            f"active work watchdog reached {self.seconds:g}s; "
            f"cleanup reserve target is {MAX_CLEANUP_RESERVE_SECONDS:g}s"
        )

    def start(self):
        if not hasattr(signal, "setitimer") or not hasattr(signal, "SIGALRM"):
            return
        if threading.current_thread() is not threading.main_thread():
            raise ProbeError("wall-clock budget must be armed from the main thread")
        self.previous_timer = signal.getitimer(signal.ITIMER_REAL)
        if self.previous_timer[0] > 0:
            raise ProbeError("cannot enforce probe budget while another process alarm is active")
        self.previous_handler = signal.getsignal(signal.SIGALRM)
        signal.signal(signal.SIGALRM, self._expired)
        signal.setitimer(signal.ITIMER_REAL, self.seconds)
        self.active = True

    def stop(self):
        if not self.active:
            return
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, self.previous_handler)
        self.active = False


def _record_service_exit(report, service, **details):
    """Record a child exit once, including a nonzero normal-shutdown status."""
    records = report["cleanup"]["service_processes_stopped"]
    for record in records:
        if record.get("pid") == service.pid:
            record.update(details)
            return record
    record = {"pid": service.pid, "exit_code": service.child.poll(), **details}
    records.append(record)
    return record


def _history_contains_bucket(points, bucket_from_unix_ms):
    if not isinstance(bucket_from_unix_ms, int):
        return False
    return any(
        isinstance(point, dict)
        and point.get("from_unix_ms") == bucket_from_unix_ms
        for point in points
    )


def _history_rows_preserved(before, after):
    before_rows = before.get("system_history_rows") if isinstance(before, dict) else None
    after_rows = after.get("system_history_rows") if isinstance(after, dict) else None
    rows_ok = (
        isinstance(before_rows, int)
        and isinstance(after_rows, int)
        and before_rows > 0
        and after_rows >= before_rows
    )
    before_resolution = before.get("base_history_resolution_ms") if isinstance(before, dict) else None
    after_resolution = after.get("base_history_resolution_ms") if isinstance(after, dict) else None
    before_base_rows = before.get("base_history_rows") if isinstance(before, dict) else None
    after_base_rows = after.get("base_history_rows") if isinstance(after, dict) else None
    return rows_ok and (
        isinstance(before_resolution, int)
        and before_resolution == after_resolution
        and isinstance(before_base_rows, int)
        and before_base_rows > 0
        and isinstance(after_base_rows, int)
        and after_base_rows >= before_base_rows
        and after.get("base_history_fingerprint_rows") == before_base_rows
        and after.get("base_history_sha256") == before.get("base_history_sha256")
    )


def cleanup_temporary_root(temp_ctx, temporary_path, cleanup):
    try:
        if temp_ctx:
            temp_ctx.cleanup()
    except Exception as error:
        cleanup["temporary_root_cleanup_error"] = f"{type(error).__name__}: {error}"
    cleanup["temporary_root_removed"] = not temporary_path.exists() if temporary_path else True
    return cleanup["temporary_root_removed"] and not cleanup.get("temporary_root_cleanup_error")


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def _within(path, parent):
    try:
        path.relative_to(parent)
        return True
    except ValueError:
        return False


def report_location(value, root=ROOT):
    path = Path(value)
    if not path.is_absolute():
        path = root / path
    path = path.resolve()
    artifact_root = (root / ".artifacts").resolve()
    if not _within(path, artifact_root):
        raise ValueError(f"report path must stay under {artifact_root}")
    return path


def default_report_path(root=ROOT):
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    return root / ".artifacts" / "task-loop" / "V02" / f"lifecycle-{stamp}-{uuid.uuid4().hex[:8]}.json"


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        while True:
            chunk = source.read(64 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


class ServiceProcess:
    """Own a bounded child process and consume stderr without blocking it."""

    def __init__(self, command, *, cwd, env, log_path=None):
        self.command = [str(part) for part in command]
        self.cwd = str(cwd)
        self.env = env
        self.log_path = Path(log_path) if log_path else None
        self.child = subprocess.Popen(
            self.command,
            cwd=self.cwd,
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            start_new_session=(os.name == "posix"),
        )
        self.lines = queue.Queue(maxsize=256)
        self._tail = []
        self._log_bytes = 0
        self._log_lock = threading.Lock()
        self._reader = threading.Thread(target=self._read_stderr, daemon=True)
        self._reader.start()

    @property
    def pid(self):
        return self.child.pid

    def _read_stderr(self):
        log = None
        try:
            if self.log_path:
                self.log_path.parent.mkdir(parents=True, exist_ok=True)
                log = self.log_path.open("wb")
            while True:
                raw = self.child.stderr.readline()
                if not raw:
                    break
                line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
                self._tail.append(line[:2048])
                del self._tail[:-MAX_LOG_LINES]
                try:
                    self.lines.put_nowait(line)
                except queue.Full:
                    pass
                if log:
                    with self._log_lock:
                        remaining = MAX_LOG_BYTES - self._log_bytes
                        if remaining > 0:
                            chunk = raw[:remaining]
                            log.write(chunk)
                            log.flush()
                            self._log_bytes += len(chunk)
        finally:
            if log:
                log.close()

    def wait_for_listening(self, timeout):
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self.stop(force=True)
                raise ProbeError(f"service startup timed out after {timeout:g}s; child was terminated")
            try:
                line = self.lines.get(timeout=min(remaining, 0.1))
            except queue.Empty:
                line = None
            if line:
                prefix = "listening on "
                if line.startswith(prefix):
                    return line[len(prefix):].strip()
            status = self.child.poll()
            if status is not None:
                self._reader.join(timeout=1)
                raise ProbeError(
                    f"service exited before listening (exit {status}): "
                    + " | ".join(self._tail[-8:])
                )

    def stop(self, *, force=False, timeout=5.0):
        if self.child.poll() is None:
            try:
                if force:
                    self._kill()
                elif os.name == "posix":
                    os.killpg(self.child.pid, signal.SIGTERM)
                else:
                    self.child.terminate()
            except ProcessLookupError:
                pass
            try:
                self.child.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self._kill()
                self.child.wait(timeout=timeout)
        self._reader.join(timeout=2)
        if self._reader.is_alive():
            raise ProbeError("service stderr reader did not stop within 2 seconds")
        self.child.stderr.close()
        return self.child.returncode

    def crash(self, timeout=5.0):
        if self.child.poll() is None:
            try:
                if os.name == "posix":
                    os.killpg(self.child.pid, signal.SIGKILL)
                else:
                    self.child.kill()
            except ProcessLookupError:
                pass
        try:
            self.child.wait(timeout=timeout)
        except subprocess.TimeoutExpired as error:
            raise ProbeError("service did not exit after forced crash") from error
        self._reader.join(timeout=2)
        if not self._reader.is_alive():
            self.child.stderr.close()
        return self.child.returncode

    def _kill(self):
        if self.child.poll() is None:
            try:
                if os.name == "posix":
                    os.killpg(self.child.pid, signal.SIGKILL)
                else:
                    self.child.kill()
            except ProcessLookupError:
                pass


class PeerClosed(ProbeError):
    pass


class WebSocketConnection:
    def __init__(self, sock, status, headers, body=b""):
        self.sock = sock
        self.status = status
        self.headers = headers
        self.body = body
        self.buffer = bytearray()
        self.closed = status != 101
        self.frames_read = 0
        self.bytes_read = 0

    def close(self):
        if self.sock:
            try:
                self.sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None
        self.closed = True

    def _fill(self, count, deadline):
        while len(self.buffer) < count:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            readable, _, _ = select.select([self.sock], [], [], remaining)
            if not readable:
                return False
            try:
                chunk = self.sock.recv(min(65536, max(4096, count - len(self.buffer))))
            except OSError as error:
                raise PeerClosed(f"WebSocket peer closed: {type(error).__name__}") from error
            if not chunk:
                self.closed = True
                raise PeerClosed("WebSocket peer closed")
            self.buffer.extend(chunk)
        return True

    def recv_frame(self, timeout):
        if self.closed or not self.sock:
            raise PeerClosed("WebSocket is closed")
        deadline = time.monotonic() + timeout
        if not self._fill(2, deadline):
            return None
        first, second = self.buffer[0], self.buffer[1]
        opcode = first & 0x0F
        masked = bool(second & 0x80)
        length = second & 0x7F
        header_size = 2
        if length == 126:
            if not self._fill(4, deadline):
                return None
            length = struct.unpack("!H", self.buffer[2:4])[0]
            header_size = 4
        elif length == 127:
            if not self._fill(10, deadline):
                return None
            length = struct.unpack("!Q", self.buffer[2:10])[0]
            header_size = 10
        if length > MAX_WS_FRAME_BYTES:
            raise ProbeError(f"WebSocket frame exceeded {MAX_WS_FRAME_BYTES} bytes")
        mask_size = 4 if masked else 0
        frame_size = header_size + mask_size + length
        if not self._fill(frame_size, deadline):
            return None
        mask = bytes(self.buffer[header_size:header_size + 4]) if masked else b""
        payload = bytes(self.buffer[header_size + mask_size:frame_size])
        del self.buffer[:frame_size]
        if masked:
            payload = bytes(value ^ mask[i % 4] for i, value in enumerate(payload))
        self.frames_read += 1
        self.bytes_read += len(payload)
        if opcode == 0x8:
            self.closed = True
            raise PeerClosed("WebSocket close frame received")
        if opcode in (0x9, 0xA):
            return opcode, payload
        if opcode != 0x1:
            raise ProbeError(f"unexpected WebSocket opcode {opcode}")
        return opcode, payload

    def recv_json(self, timeout):
        frame = self.recv_frame(timeout)
        if frame is None:
            return None
        opcode, payload = frame
        if opcode != 0x1:
            return None
        try:
            return json.loads(payload.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise ProbeError("WebSocket snapshot was not valid JSON") from error


def _read_http_headers(sock, timeout):
    deadline = time.monotonic() + timeout
    data = bytearray()
    while len(data) < MAX_WS_HEADER_BYTES:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([sock], [], [], remaining)[0]:
            raise ProbeError("timed out reading WebSocket response headers")
        chunk = sock.recv(1)
        if not chunk:
            raise ProbeError("connection closed before WebSocket response headers")
        data.extend(chunk)
        if data.endswith(b"\r\n\r\n"):
            break
    else:
        raise ProbeError("WebSocket HTTP headers exceeded the configured limit")
    try:
        text = data.decode("iso-8859-1")
        lines = text.split("\r\n")
        status = int(lines[0].split(" ", 2)[1])
        headers = {}
        for line in lines[1:]:
            if ":" in line:
                name, value = line.split(":", 1)
                headers[name.strip().lower()] = value.strip()
    except (IndexError, ValueError) as error:
        raise ProbeError("malformed WebSocket HTTP response") from error
    body = b""
    if status != 101:
        content_length = int(headers.get("content-length", "0") or 0)
        if content_length > 8192:
            raise ProbeError("WebSocket rejection response exceeded body limit")
        while len(body) < content_length:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([sock], [], [], remaining)[0]:
                raise ProbeError("timed out reading WebSocket rejection body")
            chunk = sock.recv(min(4096, content_length - len(body)))
            if not chunk:
                break
            body += chunk
    sock.settimeout(None)
    return status, headers, body


def open_websocket(base, token, *, receive_buffer=None, timeout=3.0):
    parsed = urlsplit(base)
    host = parsed.hostname
    port = parsed.port
    if not host or not port or not ipaddress.ip_address(host).is_loopback:
        raise ProbeError("WebSocket URL must use a numeric loopback address")
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    if receive_buffer is not None:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, receive_buffer)
    try:
        sock.connect((host, port))
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        request = (
            f"GET /api/stream HTTP/1.1\r\nHost: {host}:{port}\r\n"
            "Connection: Upgrade\r\nUpgrade: websocket\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            f"Sec-WebSocket-Key: {key}\r\nAuthorization: Bearer {token}\r\n\r\n"
        ).encode("ascii")
        sock.sendall(request)
        status, headers, body = _read_http_headers(sock, timeout)
        if status == 101:
            expected = base64.b64encode(
                hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode("ascii")).digest()
            ).decode("ascii")
            if headers.get("sec-websocket-accept") != expected:
                raise ProbeError("WebSocket upgrade returned an invalid Sec-WebSocket-Accept")
            sock.setblocking(False)
        return WebSocketConnection(sock, status, headers, body)
    except Exception:
        sock.close()
        raise


def _urlopen(opener, request, *, timeout, max_bytes=MAX_RESPONSE_BYTES):
    try:
        response = opener.open(request, timeout=timeout)
    except urllib.error.HTTPError as error:
        content = error.read(min(max_bytes, 8192))
        return error.code, error.headers, content
    with response:
        if response.geturl() != request.full_url:
            raise ProbeError("local service redirected a request")
        body = response.read(max_bytes + 1)
        if len(body) > max_bytes:
            raise ProbeError(f"HTTP response exceeded {max_bytes} bytes")
        return response.status, response.headers, body


def request_json(opener, base, token, path, *, timeout=2.0):
    request = urllib.request.Request(
        base.rstrip("/") + path,
        headers={"Authorization": "Bearer " + token, "Accept": "application/json"},
    )
    status, _headers, body = _urlopen(opener, request, timeout=timeout)
    if status != 200:
        raise ProbeError(f"GET {path} returned HTTP {status}: {body[:200].decode(errors='replace')}")
    try:
        return json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ProbeError(f"GET {path} returned invalid JSON") from error


def current_sample(opener, base, token):
    result = request_json(opener, base, token, "/api/system/current")
    sampled = result.get("data", {}).get("sampled_at_unix_ms")
    if result.get("schema_version") != 1 or not isinstance(sampled, int):
        raise ProbeError("current-system response did not contain a valid sample timestamp")
    return sampled


def await_current_sample(opener, base, token, timeout=8.0):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            return current_sample(opener, base, token)
        except BudgetExceeded:
            raise
        except (OSError, ProbeError) as error:
            last_error = error
            time.sleep(min(0.1, max(0, deadline - time.monotonic())))
    raise ProbeError(f"temporary service did not produce a current sample within {timeout:g}s: {last_error}")


def process_fd_count(pid):
    if platform.system() == "Linux":
        try:
            return {"count": len(list(Path(f"/proc/{pid}/fd").iterdir())), "method": "procfs"}
        except OSError as error:
            return {"count": None, "method": "procfs", "unavailable": type(error).__name__}
    if platform.system() == "Darwin" and shutil.which("lsof"):
        try:
            result = subprocess.run(
                ["lsof", "-nP", "-Ff", "-p", str(pid)],
                capture_output=True,
                text=True,
                timeout=3,
                check=False,
            )
            if result.returncode == 0:
                count = sum(1 for line in result.stdout.splitlines() if line.startswith("f"))
                return {"count": count, "method": "lsof"}
            return {"count": None, "method": "lsof", "unavailable": f"exit_{result.returncode}"}
        except (OSError, subprocess.SubprocessError) as error:
            return {"count": None, "method": "lsof", "unavailable": type(error).__name__}
    return {"count": None, "method": None, "unavailable": "platform_probe_unavailable"}


def temp_upload_files(file_root):
    try:
        return sorted(
            entry.name for entry in Path(file_root).iterdir()
            if entry.name.startswith(UPLOAD_TEMP_PREFIX)
        )
    except OSError as error:
        raise ProbeError(f"cannot inspect temporary upload files: {type(error).__name__}") from error


def interrupt_upload(base, token, file_root):
    port = urlsplit(base).port
    target = socket.create_connection(("127.0.0.1", port), timeout=3)
    target.settimeout(1)
    path = "/api/files/upload?path=interrupted.bin"
    request = (
        f"POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
        f"Authorization: Bearer {token}\r\nContent-Type: application/octet-stream\r\n"
        f"Content-Length: {UPLOAD_DECLARED_BYTES}\r\nConnection: close\r\n\r\n"
    ).encode("ascii")
    target.sendall(request)
    target.sendall(b"x" * UPLOAD_PREFIX_BYTES)
    deadline = time.monotonic() + 2
    observed = []
    while time.monotonic() < deadline:
        observed = temp_upload_files(file_root)
        if observed:
            break
        time.sleep(0.02)
    existed_during_upload = bool(observed)
    target.close()
    cleanup_deadline = time.monotonic() + 4
    cleanup_observations = []
    while time.monotonic() < cleanup_deadline:
        cleanup_observations = temp_upload_files(file_root)
        if not cleanup_observations:
            break
        time.sleep(0.05)
    final_files = temp_upload_files(file_root)
    if not existed_during_upload:
        raise ProbeError("interrupted upload did not expose a partial temporary file before disconnect")
    if final_files:
        raise ProbeError("partial upload temporary file remained after client disconnect")
    if (Path(file_root) / "interrupted.bin").exists():
        raise ProbeError("incomplete upload created the final destination file")
    return {
        "declared_bytes": UPLOAD_DECLARED_BYTES,
        "sent_prefix_bytes": UPLOAD_PREFIX_BYTES,
        "temporary_file_seen_before_abort": existed_during_upload,
        "temporary_file_names_before_abort": observed,
        "temporary_files_after_cleanup": final_files,
        "final_destination_exists": False,
    }


def database_snapshot(path, *, history_reference=None):
    path = Path(path)
    if not path.is_file():
        raise ProbeError("SQLite history database was not created")
    size = path.stat().st_size
    if size > 256 * 1024 * 1024:
        raise ProbeError("SQLite history database exceeded the 256 MiB inspection limit")
    with sqlite3.connect(str(path), timeout=1) as connection:
        integrity = connection.execute("PRAGMA integrity_check").fetchone()[0]
        user_version = connection.execute("PRAGMA user_version").fetchone()[0]
        application_id = connection.execute("PRAGMA application_id").fetchone()[0]
        tables = {row[0] for row in connection.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        rows = None
        base_history_resolution_ms = None
        base_history_rows = 0
        base_history_fingerprint_rows = 0
        base_history_sha256 = hashlib.sha256().hexdigest()
        if "system_history" in tables:
            rows = connection.execute("SELECT COUNT(*) FROM system_history").fetchone()[0]
            base_history_resolution_ms = connection.execute(
                "SELECT MIN(resolution_ms) FROM system_history"
            ).fetchone()[0]
            if base_history_resolution_ms is not None:
                base_history_rows = connection.execute(
                    "SELECT COUNT(*) FROM system_history WHERE resolution_ms=?",
                    (base_history_resolution_ms,),
                ).fetchone()[0]
                base_history_fingerprint_rows = base_history_rows
                if history_reference:
                    if history_reference.get("base_history_resolution_ms") != base_history_resolution_ms:
                        base_history_fingerprint_rows = 0
                    else:
                        base_history_fingerprint_rows = history_reference.get("base_history_rows", 0)
                digest = hashlib.sha256()
                cursor = connection.execute(
                    "SELECT bucket_unix_ms, data FROM system_history "
                    "WHERE resolution_ms=? ORDER BY bucket_unix_ms LIMIT ?",
                    (base_history_resolution_ms, base_history_fingerprint_rows),
                )
                for bucket, data in cursor:
                    digest.update(str(bucket).encode("ascii"))
                    digest.update(b"\0")
                    digest.update(data.encode("utf-8"))
                    digest.update(b"\n")
                base_history_sha256 = digest.hexdigest()
    extras = {}
    for suffix in ("-wal", "-shm"):
        extra = Path(str(path) + suffix)
        extras[suffix[1:]] = extra.stat().st_size if extra.exists() else 0
    if integrity != "ok":
        raise ProbeError(f"SQLite integrity_check returned {integrity!r}")
    return {
        "path": str(path),
        "bytes": size,
        "wal_shm_bytes": extras,
        "integrity_check": integrity,
        "user_version": user_version,
        "application_id": application_id,
        "system_history_rows": rows,
        "base_history_resolution_ms": base_history_resolution_ms,
        "base_history_rows": base_history_rows,
        "base_history_fingerprint_rows": base_history_fingerprint_rows,
        "base_history_sha256": base_history_sha256,
    }


def _base_bind(base):
    parsed = urlsplit(base)
    if parsed.scheme != "http" or not parsed.hostname or not parsed.port:
        raise ProbeError("service did not announce a valid HTTP loopback address")
    try:
        if not ipaddress.ip_address(parsed.hostname).is_loopback:
            raise ProbeError("service announced a non-loopback address")
    except ValueError as error:
        raise ProbeError("service did not announce a numeric loopback address") from error
    return f"127.0.0.1:{parsed.port}"


def start_app(binary, temp_root, log_path, *, fixed_bind=None, startup_timeout=DEFAULT_STARTUP_TIMEOUT):
    temp_root = Path(temp_root)
    token_path = temp_root / "config" / "token"
    file_root = temp_root / "files"
    data_dir = temp_root / "data"
    log_dir = temp_root / "logs"
    for directory in (token_path.parent, file_root, data_dir, log_dir):
        directory.mkdir(parents=True, exist_ok=True)
    command = [
        str(binary), "serve", "--bind", fixed_bind or "127.0.0.1:0",
        "--file-root", str(file_root), "--data-dir", str(data_dir),
        "--history-db", str(data_dir / "history.sqlite"), "--token-file", str(token_path),
        "--log-dir", str(log_dir), "--sample-interval-ms", "250",
        "--process-interval-ms", "1000", "--disk-interval-ms", "1000",
        "--max-cached-processes", "128", "--max-stream-connections", "2",
        "--worker-threads", "1",
    ]
    env = os.environ.copy()
    env.update({
        "HOME": str(temp_root / "home"),
        "XDG_CONFIG_HOME": str(temp_root / "xdg-config"),
        "XDG_DATA_HOME": str(temp_root / "xdg-data"),
        "XDG_STATE_HOME": str(temp_root / "xdg-state"),
        "XDG_CACHE_HOME": str(temp_root / "xdg-cache"),
        "TMPDIR": str(temp_root / "tmp"),
        "TMP": str(temp_root / "tmp"),
        "TEMP": str(temp_root / "tmp"),
    })
    Path(env["TMPDIR"]).mkdir(parents=True, exist_ok=True)
    service = ServiceProcess(command, cwd=temp_root, env=env, log_path=log_path)
    try:
        base = service.wait_for_listening(startup_timeout)
        bind = _base_bind(base)
        deadline = time.monotonic() + 3
        token = None
        while time.monotonic() < deadline:
            try:
                token = token_path.read_text(encoding="utf-8").strip()
            except OSError:
                pass
            if token:
                break
            time.sleep(0.02)
        if not token:
            raise ProbeError("temporary service did not create its isolated token file")
        return service, base, bind, token, file_root, data_dir / "history.sqlite", token_path
    except Exception as error:
        exit_code = service.stop(force=True)
        raise ServiceStartError(str(error), service, exit_code) from error


def _initial_ws_snapshot(connection):
    result = connection.recv_json(3)
    if not result or result.get("schema_version") != 1:
        raise ProbeError("WebSocket did not return its initial schema_version 1 snapshot")
    sampled = result.get("data", {}).get("system", {}).get("sampled_at_unix_ms")
    if not isinstance(sampled, int):
        raise ProbeError("WebSocket initial snapshot did not contain a system sample timestamp")
    return sampled


def _error_body(connection):
    try:
        return json.loads(connection.body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return {}


def _drain_slow_client(connection, *, expected_updates, newest_sample):
    deadline = time.monotonic() + 3
    frames = 0
    bytes_read = 0
    latest_timestamp = 0
    peer_closed = False
    while (frames < MAX_WS_DRAIN_FRAMES and bytes_read < MAX_WS_DRAIN_BYTES
           and time.monotonic() < deadline):
        previous_frames = connection.frames_read
        try:
            value = connection.recv_json(min(0.25, max(0.01, deadline - time.monotonic())))
        except PeerClosed:
            peer_closed = True
            break
        frames += connection.frames_read - previous_frames
        bytes_read += connection.bytes_read
        connection.bytes_read = 0
        if value is None:
            continue
        system = value.get("data", {}).get("system", {})
        sampled = system.get("sampled_at_unix_ms")
        if isinstance(sampled, int):
            latest_timestamp = max(latest_timestamp, sampled)
        if latest_timestamp >= newest_sample:
            break
    age_ms = max(0, int(time.time() * 1000) - latest_timestamp) if latest_timestamp else None
    saw_fresh = bool(latest_timestamp and age_ms is not None and age_ms <= 2000)
    dropped_old = bool(saw_fresh and frames < max(1, expected_updates - 1))
    action = "disconnected" if peer_closed else "dropped_old_updates" if dropped_old else "no_bound_observed"
    return {
        "peer_closed": peer_closed,
        "frames_read_after_resume": frames,
        "bytes_read_after_resume": bytes_read,
        "expected_updates_during_pause": expected_updates,
        "latest_sample_unix_ms": latest_timestamp or None,
        "latest_sample_age_ms": age_ms,
        "fresh_sample_observed": saw_fresh,
        "old_updates_dropped_observed": dropped_old,
        "action": action,
    }


def _expect_stream_slot_recovery(base, token, previous_connection):
    # The first two slots are occupied by the slow and normal sockets. Close the normal one,
    # then require a new authenticated connection to acquire the released slot.
    previous_connection.close()
    deadline = time.monotonic() + 3
    last_error = None
    while time.monotonic() < deadline:
        connection = open_websocket(base, token, timeout=1)
        if connection.status == 101:
            return connection
        last_error = f"HTTP {connection.status}: {_error_body(connection)}"
        connection.close()
        time.sleep(0.05)
    raise ProbeError("WebSocket slot was not released after disconnect: " + str(last_error))


def _await_history_point(opener, base, token, duration=3):
    deadline = time.monotonic() + duration
    while time.monotonic() < deadline:
        now = int(time.time() * 1000)
        query = f"/api/history?from={now - 120000}&to={now}&limit=10"
        try:
            result = request_json(opener, base, token, query, timeout=1)
            points = result.get("data", {}).get("points", [])
            if result.get("schema_version") == 1 and points:
                bucket_from = points[-1].get("from_unix_ms")
                if isinstance(bucket_from, int):
                    return {
                        "query_succeeded": True,
                        "point_count": len(points),
                        "bucket_from_unix_ms": bucket_from,
                    }
        except BudgetExceeded:
            raise
        except ProbeError:
            pass
        time.sleep(0.2)
    raise ProbeError("temporary SQLite service did not expose a persisted history point before crash")


def _wait_ws_disconnect(connection, timeout=2.0):
    deadline = time.monotonic() + timeout
    frames = 0
    byte_count = 0
    while frames < MAX_WS_DRAIN_FRAMES and byte_count < MAX_WS_DRAIN_BYTES and time.monotonic() < deadline:
        try:
            frame = connection.recv_frame(min(0.2, max(0.01, deadline - time.monotonic())))
        except PeerClosed:
            return {"observed": True, "frames_drained": frames, "bytes_drained": byte_count}
        if frame is not None:
            frames += 1
            byte_count += len(frame[1])
    observed = connection.closed or _socket_peer_gone(connection)
    return {"observed": observed, "frames_drained": frames, "bytes_drained": byte_count}


def run_probe(binary, report_path=None, *, slow_seconds=DEFAULT_SLOW_SECONDS,
              startup_timeout=DEFAULT_STARTUP_TIMEOUT, root=ROOT):
    root = Path(root).resolve()
    report_path = report_location(report_path or default_report_path(root), root)
    report = {
        "schema_version": 1,
        "task_id": "V02",
        "created_at_utc": utc_now(),
        "platform": platform.platform(),
        "architecture": platform.machine(),
        "limits": {
            "slow_client_seconds": slow_seconds,
            "startup_timeout_seconds": startup_timeout,
            "planned_active_and_cleanup_seconds": PLANNED_ACTIVE_AND_CLEANUP_SECONDS,
            "active_work_watchdog_seconds": MAX_ACTIVE_WORK_SECONDS,
            "cleanup_reserve_target_seconds": MAX_CLEANUP_RESERVE_SECONDS,
            "max_websocket_connections": 2,
            "max_websocket_write_buffer_bytes": 262144,
            "websocket_send_timeout_seconds": 2,
            "max_websocket_drain_frames": MAX_WS_DRAIN_FRAMES,
            "max_websocket_drain_bytes": MAX_WS_DRAIN_BYTES,
            "upload_declared_bytes": UPLOAD_DECLARED_BYTES,
            "upload_prefix_bytes": UPLOAD_PREFIX_BYTES,
            "max_response_bytes": MAX_RESPONSE_BYTES,
            "max_concurrent_service_children": 1,
            "max_concurrent_fd_probe_children": 1,
        },
        "binary": str(Path(binary).resolve()) if binary else None,
        "report": str(report_path),
        "outcome": "fail",
        "limitations": [
            "The forced service crash follows interrupted-upload cleanup; the probe does not SIGKILL during an active upload write.",
            "Exact history payload preservation fingerprints the finest stored resolution; higher-resolution rows are checked for integrity and total row-count preservation, not byte-for-byte.",
            "The 165s active-work watchdog may be delayed by long C or filesystem calls; preflight hashing and report writing are outside it, and the 15s cleanup reserve is a target rather than a hard deadline.",
        ],
        "scenarios": [],
        "resources": {"fd_samples": [], "connections": [], "temporary_upload_files": []},
        "database": {},
        "cleanup": {
            "temporary_root_removed": None,
            "temporary_root_cleanup_error": None,
            "service_processes_started": 0,
            "service_processes_stopped": [],
            "service_processes_alive_after_cleanup": [],
            "open_probe_connections_after_cleanup": 0,
        },
    }
    services = []
    sockets = []
    temporary_path = None
    started_count = 0
    failure = None
    stage = "temporary-service"
    binary_path = Path(binary).resolve() if binary else None
    if not binary_path or not binary_path.is_file() or not os.access(binary_path, os.X_OK):
        report["outcome"] = "unverified"
        report["unverified_reason"] = "an executable temporary-service binary is required"
        report["scenarios"].append({"id": "preflight", "result": "unverified", "reason": report["unverified_reason"]})
        return EXIT_UNVERIFIED, report
    report["binary_sha256"] = sha256_file(binary_path)
    if not 1 <= slow_seconds <= MAX_SLOW_SECONDS:
        raise ValueError(f"slow-client duration must be between 1 and {MAX_SLOW_SECONDS} seconds")
    if not 1 <= startup_timeout <= MAX_STARTUP_TIMEOUT:
        raise ValueError(f"startup timeout must be between 1 and {MAX_STARTUP_TIMEOUT} seconds")

    artifact_log = report_path.with_suffix(".service.log")
    class RejectRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *_args, **_kwargs):
            return None

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), RejectRedirect())
    temp_ctx = tempfile.TemporaryDirectory(prefix="bot-vm-v02-lifecycle-")
    temporary_path = Path(temp_ctx.name)
    total_deadline = time.monotonic() + MAX_ACTIVE_WORK_SECONDS
    wallclock_budget = WallClockBudget(MAX_ACTIVE_WORK_SECONDS)
    first_service = None
    second_service = None
    slow_ws = None
    healthy_ws = None
    third_ws = None
    try:
        wallclock_budget.start()
        first_service, base, bind, token, file_root, db_path, token_path = start_app(
            binary_path, temporary_path, artifact_log,
            startup_timeout=startup_timeout,
        )
        services.append(first_service)
        started_count += 1
        report["cleanup"]["service_processes_started"] = started_count
        await_current_sample(opener, base, token)
        _check_total_budget(total_deadline)
        report["scenarios"].append({"id": "temporary-service", "result": "pass", "base": base, "token_file_is_temporary": _within(token_path.resolve(), temporary_path.resolve())})
        _check_total_budget(total_deadline)
        report["resources"]["fd_samples"].append({"phase": "ready", **process_fd_count(first_service.pid)})

        slow_ws = open_websocket(base, token, receive_buffer=1024)
        sockets.append(slow_ws)
        if slow_ws.status != 101:
            raise ProbeError(f"slow WebSocket handshake returned HTTP {slow_ws.status}")
        slow_initial = _initial_ws_snapshot(slow_ws)
        healthy_ws = open_websocket(base, token)
        sockets.append(healthy_ws)
        if healthy_ws.status != 101:
            raise ProbeError(f"normal WebSocket handshake returned HTTP {healthy_ws.status}")
        _initial_ws_snapshot(healthy_ws)
        rejected = open_websocket(base, token)
        sockets.append(rejected)
        rejected_body = _error_body(rejected)
        report["resources"]["connections"].append({
            "active_limit": 2,
            "active_before_over_limit_attempt": 2,
            "over_limit_status": rejected.status,
            "over_limit_error_code": rejected_body.get("error", {}).get("code"),
        })
        rejected.close()
        if rejected.status != 503 or rejected_body.get("error", {}).get("code") != "stream_limit":
            raise ProbeError("third authenticated WebSocket did not fail with bounded stream_limit 503")
        third_ws = _expect_stream_slot_recovery(base, token, healthy_ws)
        sockets.append(third_ws)
        _initial_ws_snapshot(third_ws)
        report["resources"]["connections"].append({"slot_reused_after_disconnect": third_ws.status == 101})

        expected_updates = max(1, int(slow_seconds / 0.25))
        end = time.monotonic() + slow_seconds
        responsive_samples = 0
        healthy_frames = 0
        fd_during = []
        while time.monotonic() < end:
            if time.monotonic() >= total_deadline:
                raise BudgetExceeded(
                    f"active work watchdog reached {MAX_ACTIVE_WORK_SECONDS:g}s"
                )
            try:
                current_sample(opener, base, token)
                responsive_samples += 1
            except (OSError, ProbeError) as error:
                raise ProbeError(f"service stopped responding during slow-client load: {error}") from error
            try:
                if third_ws.recv_json(0.005) is not None:
                    healthy_frames += 1
            except PeerClosed:
                raise ProbeError("healthy WebSocket closed while the slow client was stalled")
            fd_during.append(process_fd_count(first_service.pid))
            time.sleep(min(0.2, max(0, end - time.monotonic())))
        newest_sample = current_sample(opener, base, token)
        slow_observation = _drain_slow_client(slow_ws, expected_updates=expected_updates, newest_sample=newest_sample)
        report["resources"]["fd_samples"].append({"phase": "slow-client", "samples": fd_during[-8:]})
        websocket_pass = slow_observation["peer_closed"] or (
            slow_observation["fresh_sample_observed"] and slow_observation["old_updates_dropped_observed"]
        )
        report["scenarios"].append({
            "id": "slow-websocket-backpressure",
            "result": "pass" if websocket_pass else "fail",
            "slow_initial_sample_unix_ms": slow_initial,
            "slow_seconds": slow_seconds,
            "responsive_http_samples": responsive_samples,
            "healthy_websocket_frames": healthy_frames,
            **slow_observation,
        })
        if not websocket_pass:
            raise ProbeError("slow WebSocket neither disconnected nor showed old-update dropping with a fresh sample")
        _check_total_budget(total_deadline)

        stage = "interrupted-upload-cleanup"
        upload_result = interrupt_upload(base, token, file_root)
        report["resources"]["temporary_upload_files"].append({"phase": "after-interrupted-upload", **upload_result})
        report["scenarios"].append({"id": "interrupted-upload-cleanup", "result": "pass", **upload_result})
        _check_total_budget(total_deadline)

        stage = "crash-database-recovery"
        history_before_crash = _await_history_point(opener, base, token)
        _check_total_budget(total_deadline)
        report["database"]["before_crash_api"] = history_before_crash
        report["database"]["before_crash"] = database_snapshot(db_path)
        _check_total_budget(total_deadline)
        report["resources"]["fd_samples"].append({"phase": "before-crash", **process_fd_count(first_service.pid)})
        report["resources"]["temporary_upload_files"].append({"phase": "before-crash", "names": temp_upload_files(file_root)})

        open_connection_count = sum(1 for item in (slow_ws, third_ws) if item and not item.closed)
        report["resources"]["connections"].append({"phase": "before-crash", "open_probe_websockets": open_connection_count})
        first_status = first_service.crash()
        _record_service_exit(report, first_service, forced_crash=True)
        report["resources"]["fd_samples"].append({"phase": "after-crash", "count": 0, "method": "process_exited"})
        disconnect_observations = [
            _wait_ws_disconnect(item) if item and not item.closed else {"observed": True, "frames_drained": 0, "bytes_drained": 0}
            for item in (slow_ws, third_ws)
        ]
        crash_disconnect = all(item["observed"] for item in disconnect_observations)
        report["resources"]["connections"].append({
            "phase": "after-crash",
            "client_disconnect_observed": crash_disconnect,
            "disconnect_observations": disconnect_observations,
        })
        if first_status == 0:
            raise ProbeError("forced service crash unexpectedly returned status 0")
        try:
            database_after_crash = database_snapshot(
                db_path, history_reference=report["database"]["before_crash"],
            )
        except (OSError, sqlite3.Error, ProbeError) as error:
            raise ProbeError(f"SQLite integrity check failed after service crash: {error}") from error
        report["database"]["after_crash_before_restart"] = database_after_crash
        rows_preserved_after_crash = _history_rows_preserved(
            report["database"]["before_crash"], database_after_crash,
        )
        if not rows_preserved_after_crash:
            raise ProbeError("SQLite history rows were lost during the service crash")
        crash_temp_files = temp_upload_files(file_root)
        report["resources"]["temporary_upload_files"].append({
            "phase": "after-crash-before-restart", "names": crash_temp_files,
        })
        if crash_temp_files:
            raise ProbeError("upload temporary files remained after service crash")
        if not crash_disconnect:
            raise ProbeError("open WebSocket clients did not observe service crash disconnect")

        second_service, base2, bind2, token2, file_root2, db_path2, token_path2 = start_app(
            binary_path, temporary_path, artifact_log.with_name("lifecycle-restart.service.log"),
            fixed_bind=bind,
            startup_timeout=startup_timeout,
        )
        services.append(second_service)
        started_count += 1
        report["cleanup"]["service_processes_started"] = started_count
        if bind2 != bind or token2 != token or db_path2 != db_path or file_root2 != file_root:
            raise ProbeError("restart did not reuse the isolated bind address, token, file root, and database")
        restarted_sample = await_current_sample(opener, base2, token2)
        _check_total_budget(total_deadline)
        now = int(time.time() * 1000)
        restored = request_json(
            opener, base2, token2,
            f"/api/history?from={now - 120000}&to={now}&limit=10",
            timeout=3,
        )
        _check_total_budget(total_deadline)
        points = restored.get("data", {}).get("points", [])
        if restored.get("schema_version") != 1 or not isinstance(points, list):
            raise ProbeError("history API did not recover after service restart")
        preserved_crash_sample = _history_contains_bucket(
            points, history_before_crash["bucket_from_unix_ms"],
        )
        report["database"]["after_restart"] = database_snapshot(
            db_path2, history_reference=report["database"]["before_crash"],
        )
        rows_preserved_after_restart = _history_rows_preserved(
            report["database"]["before_crash"], report["database"]["after_restart"],
        )
        token_reused = token_path2.read_text(encoding="utf-8").strip() == token
        files_after_restart = temp_upload_files(file_root2)
        report["resources"]["temporary_upload_files"].append({
            "phase": "after-restart", "names": files_after_restart,
        })
        report["database"]["restart_api"] = {
            "schema_version": restored["schema_version"],
            "point_count": len(points),
            "pre_crash_history_bucket_unix_ms": history_before_crash["bucket_from_unix_ms"],
            "pre_crash_sample_preserved": preserved_crash_sample,
            "history_rows_preserved_after_crash": rows_preserved_after_crash,
            "history_rows_preserved_after_restart": rows_preserved_after_restart,
            "current_sample_unix_ms": restarted_sample,
            "history_query_succeeded": True,
            "token_reused": token_reused,
            "upload_temp_files_empty_after_restart": not files_after_restart,
        }
        if not preserved_crash_sample:
            raise ProbeError("history API did not preserve the pre-crash sample after restart")
        if not rows_preserved_after_restart:
            raise ProbeError("SQLite history rows or payloads were lost during service restart")
        if not token_reused:
            raise ProbeError("restart did not reuse the temporary token file")
        if files_after_restart:
            raise ProbeError("temporary upload files remained after service restart")
        report["resources"]["fd_samples"].append({"phase": "restarted", **process_fd_count(second_service.pid)})
        report["scenarios"].append({
            "id": "crash-database-recovery",
            "result": "pass",
            "database_integrity_check": report["database"]["after_restart"]["integrity_check"],
            "history_query_point_count": len(points),
            "pre_crash_sample_preserved": preserved_crash_sample,
            "history_rows_preserved_after_crash": rows_preserved_after_crash,
            "history_rows_preserved_after_restart": rows_preserved_after_restart,
            "upload_temp_files_empty_after_restart": True,
            "websocket_disconnect_observed": crash_disconnect,
        })
        stage = "service-normal-stop"
        stop_status = second_service.stop()
        _record_service_exit(report, second_service, forced_crash=False)
        if stop_status != 0:
            raise ProbeError(f"temporary service normal shutdown returned {stop_status}")
        report["resources"]["fd_samples"].append({"phase": "after-normal-stop", "count": 0, "method": "process_exited"})
        _check_total_budget(total_deadline)
        second_service = None
        report["outcome"] = "pass"
    except Exception as error:
        failure = error
        report["error"] = f"{type(error).__name__}: {error}"
        if isinstance(error, ServiceStartError):
            services.append(error.service)
            started_count += 1
            report["cleanup"]["service_processes_started"] = started_count
            _record_service_exit(report, error.service, startup_failed=True)
        if not any(item.get("result") == "fail" for item in report["scenarios"]):
            report["scenarios"].append({"id": stage, "result": "fail", "reason": str(error)[:512]})
    finally:
        # Stop the active-work alarm before cleanup consumes its reserved time.
        wallclock_budget.stop()
        for connection in sockets:
            if connection:
                connection.close()
        stopped_pids = {
            item.get("pid") for item in report["cleanup"]["service_processes_stopped"]
        }
        for service in services:
            if service.pid in stopped_pids:
                continue
            if service.child.poll() is None:
                try:
                    status = service.stop(force=True)
                    _record_service_exit(report, service, forced_cleanup=True)
                except (OSError, ProbeError, subprocess.SubprocessError) as error:
                    report["cleanup"]["service_processes_alive_after_cleanup"].append({
                        "pid": service.pid, "error": f"{type(error).__name__}: {error}",
                    })
            if service.child.poll() is not None:
                _record_service_exit(report, service, cleanup_observed=True)
        report["cleanup"]["open_probe_connections_after_cleanup"] = sum(
            1 for connection in sockets if connection and connection.sock is not None
        )
        temporary_cleanup_ok = cleanup_temporary_root(
            temp_ctx, temporary_path, report["cleanup"],
        )
        report["cleanup"]["service_processes_alive_after_cleanup"] = [
            item for item in report["cleanup"]["service_processes_alive_after_cleanup"]
            if item
        ]
        if (
            report["cleanup"]["service_processes_alive_after_cleanup"]
            or not temporary_cleanup_ok
        ):
            report["outcome"] = "fail"
            failure = failure or ProbeError("cleanup did not remove all temporary resources")
    if failure:
        return EXIT_FAILED, report
    return (0 if report["outcome"] == "pass" else EXIT_FAILED), report


def _socket_peer_gone(connection):
    if not connection or not connection.sock:
        return True
    try:
        readable, _, _ = select.select([connection.sock], [], [], 0)
        if readable:
            return connection.sock.recv(1, socket.MSG_PEEK) == b""
    except OSError:
        return True
    return False


def _check_total_budget(deadline):
    if time.monotonic() >= deadline:
        raise BudgetExceeded(
            f"active work watchdog reached {MAX_ACTIVE_WORK_SECONDS:g}s"
        )


def write_report(path, report):
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    temporary = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
    temporary.write_text(payload, encoding="utf-8")
    os.replace(temporary, path)


def parser():
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--binary", type=Path, help="executable Bot VM Ops binary; service uses temporary paths only")
    result.add_argument("--report", type=Path, help="JSON report under the repository .artifacts directory")
    result.add_argument("--slow-seconds", type=float, default=DEFAULT_SLOW_SECONDS,
                        help=f"slow WebSocket pause duration (1..{MAX_SLOW_SECONDS}s)")
    result.add_argument("--startup-timeout", type=float, default=DEFAULT_STARTUP_TIMEOUT,
                        help=f"service startup limit (1..{MAX_STARTUP_TIMEOUT}s)")
    result.add_argument("--root", type=Path, default=ROOT, help=argparse.SUPPRESS)
    return result


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        target = report_location(args.report or default_report_path(args.root), args.root)
        exit_code, report = run_probe(
            args.binary,
            target,
            slow_seconds=args.slow_seconds,
            startup_timeout=args.startup_timeout,
            root=args.root,
        )
        write_report(target, report)
    except (OSError, ValueError, ProbeError, sqlite3.Error, subprocess.SubprocessError) as error:
        print(f"lifecycle probe failed: {type(error).__name__}: {error}", file=sys.stderr)
        return EXIT_FAILED
    print(json.dumps({"outcome": report["outcome"], "report": str(target)}, ensure_ascii=False))
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
