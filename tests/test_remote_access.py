"""Skill remote-access helper: arguments, idempotency, no secret printing."""
from pathlib import Path
import os
import stat
import subprocess
import tempfile
import textwrap
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "skills" / "bot-vm-ops" / "scripts" / "remote-access.sh"
SKILL = ROOT / "skills" / "bot-vm-ops" / "SKILL.md"
SECRET = "tunnel-token-MUST-NOT-LEAK-9f3a"
LOGIN_TOKEN = "login-token-MUST-NOT-LEAK-22bc"


def write_exec(path: Path, body: str) -> None:
    path.write_text(body, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IEXEC)


class RemoteAccessScriptTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bot-vm-ops-remote-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.state = self.root / "state"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.home = self.root / "home"
        self.home.mkdir()
        self.cf_log = self.root / "cf.log"
        self._write_mock_cf(authenticated=False)
        self.addCleanup(self._stop_helper)

    def _stop_helper(self):
        subprocess.run(
            ["sh", str(SCRIPT), "stop", "--state-dir", str(self.state)],
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=10,
        )

    def env(self, extra=None):
        env = dict(os.environ)
        env["HOME"] = str(self.home)
        env["PATH"] = f"{self.bin}:/usr/bin:/bin"
        env["CF_BIN"] = str(self.bin / "cf")
        env["CLOUDFLARED_BIN"] = str(self.bin / "cloudflared")
        env["BOT_VM_OPS_SKIP_INSTALL"] = "1"
        env["BOT_VM_OPS_REMOTE_STATE"] = str(self.state)
        if extra:
            env.update(extra)
        return env

    def run_helper(self, *args, extra_env=None, timeout=15):
        return subprocess.run(
            ["sh", str(SCRIPT), *args, "--state-dir", str(self.state)],
            env=self.env(extra_env),
            capture_output=True,
            text=True,
            timeout=timeout,
        )

    def _write_mock_cf(self, authenticated: bool):
        auth = "true" if authenticated else "false"
        write_exec(
            self.bin / "cf",
            textwrap.dedent(
                f"""\
                #!/bin/sh
                printf '%s\\n' "$*" >> "{self.cf_log}"
                case "$1 $2" in
                  "auth whoami")
                    printf '%s\\n' '{{"authenticated": {auth}}}'
                    exit 0
                    ;;
                  "auth login")
                    printf 'Open https://dash.cloudflare.com/oauth and enter code ABCD-EFGH\\n'
                    printf 'password-prompt-must-not-appear\\n' >&2
                    exit 0
                    ;;
                  "tunnels quick-start")
                    printf 'starting quick tunnel\\n' >&2
                    printf 'token=%s\\n' "{SECRET}" >&2
                    printf 'https://unit-test.trycloudflare.com\\n'
                    printf 'Registered tunnel connection protocol=http2\\n' >&2
                    while true; do sleep 30; done
                    ;;
                  "tunnels list")
                    printf '%s\\n' '[]'
                    exit 0
                    ;;
                  "tunnels create")
                    printf '%s\\n' '{{"id":"11111111-1111-1111-1111-111111111111","name":"bot-vm-ops"}}'
                    exit 0
                    ;;
                  "tunnels config")
                    exit 0
                    ;;
                  "tunnels run")
                    printf 'running named tunnel token=%s\\n' "{SECRET}" >&2
                    while true; do sleep 30; done
                    ;;
                  "dns records")
                    exit 0
                    ;;
                esac
                printf 'unexpected cf args: %s\\n' "$*" >&2
                exit 1
                """
            ),
        )
        write_exec(
            self.bin / "cloudflared",
            textwrap.dedent(
                f"""\
                #!/bin/sh
                printf 'cloudflared %s\\n' "$*" >> "{self.cf_log}"
                printf 'https://fallback.trycloudflare.com\\n'
                printf 'Registered tunnel connection protocol=http2\\n' >&2
                printf '%s\\n' "{SECRET}" >&2
                while true; do sleep 30; done
                """
            ),
        )

    def test_skill_documents_remote_access_and_helper(self):
        skill = SKILL.read_text(encoding="utf-8")
        self.assertTrue(SCRIPT.is_file())
        for needle in [
            "Remote access (Cloudflare)",
            "scripts/remote-access.sh",
            "trycloudflare.com",
            "cf auth login --no-browser",
            "Next steps",
            "data.pack_url",
            "Never ask the user for a Cloudflare password",
            "cfargotunnel.com",
            "workers.dev",
        ]:
            self.assertIn(needle, skill)
        self.assertNotRegex(SCRIPT.read_text(encoding="utf-8"), r"(?m)^\s*sudo\b")

    def test_help_and_unknown_command(self):
        help_result = subprocess.run(
            ["sh", str(SCRIPT), "--help"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        self.assertIn("quick", help_result.stdout)
        self.assertIn("trycloudflare.com", help_result.stdout)
        bad = self.run_helper("explode")
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("unknown command", bad.stderr)

    def test_rejects_public_origin_and_missing_hostname(self):
        public = self.run_helper("quick", "--origin", "http://0.0.0.0:9876")
        self.assertNotEqual(public.returncode, 0)
        self.assertIn("loopback", public.stderr)
        named = self.run_helper("named")
        self.assertNotEqual(named.returncode, 0)
        self.assertIn("--hostname", named.stderr)
        invented = self.run_helper("named", "--hostname", "demo.workers.dev")
        self.assertNotEqual(invented.returncode, 0)
        self.assertIn("workers.dev", invented.stderr)

    def test_quick_is_idempotent_and_hides_secrets(self):
        first = self.run_helper("quick", "--origin", "http://127.0.0.1:19876", timeout=20)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout.strip(), "https://unit-test.trycloudflare.com")
        combined = first.stdout + first.stderr
        self.assertNotIn(SECRET, combined)
        self.assertNotIn(LOGIN_TOKEN, combined)
        second = self.run_helper("quick", "--origin", "http://127.0.0.1:19876", timeout=20)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(second.stdout.strip(), first.stdout.strip())
        status = self.run_helper("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        self.assertIn("status=running", status.stdout)
        self.assertIn("https://unit-test.trycloudflare.com", status.stdout)
        self.assertNotIn(SECRET, status.stdout + status.stderr)
        log = (self.state / "tunnel.log").read_text(encoding="utf-8")
        self.assertIn(SECRET, log)
        stop = self.run_helper("stop")
        self.assertEqual(stop.returncode, 0, stop.stderr)
        stopped = self.run_helper("status")
        self.assertIn("status=stopped", stopped.stdout)
        again = self.run_helper("stop")
        self.assertEqual(again.returncode, 0, again.stderr)

    def test_named_requires_login_and_does_not_print_tokens(self):
        result = self.run_helper("named", "--hostname", "ops.example.com")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("not signed in", result.stderr)
        self.assertNotIn(SECRET, result.stdout + result.stderr)
        self._write_mock_cf(authenticated=True)
        started = self.run_helper("named", "--hostname", "ops.example.com", timeout=20)
        self.assertEqual(started.returncode, 0, started.stderr)
        self.assertEqual(started.stdout.strip(), "https://ops.example.com")
        self.assertNotIn(SECRET, started.stdout + started.stderr)
        reused = self.run_helper("named", "--hostname", "ops.example.com", timeout=20)
        self.assertEqual(reused.returncode, 0, reused.stderr)
        self.assertEqual(reused.stdout.strip(), "https://ops.example.com")
        log = self.cf_log.read_text(encoding="utf-8")
        self.assertIn("tunnels create --name bot-vm-ops --config-source cloudflare", log)
        self.assertIn("dns records create --zone example.com", log)
        self.assertNotIn("token get", log)

    def test_login_prints_link_without_asking_for_password(self):
        result = self.run_helper("login")
        self.assertEqual(result.returncode, 0, result.stderr)
        combined = result.stdout + result.stderr
        self.assertIn("https://dash.cloudflare.com/oauth", combined)
        self.assertIn("ABCD-EFGH", combined)
        self.assertNotIn("enter your password", combined.lower())
        self.assertIn("never asks for a Cloudflare password", result.stderr)

    def test_stop_does_not_kill_unrelated_processes(self):
        marker = self.root / "unrelated.pid"
        unrelated = subprocess.Popen(
            ["sleep", "30"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        self.addCleanup(lambda: unrelated.poll() is None and unrelated.kill())
        marker.write_text(str(unrelated.pid), encoding="utf-8")
        self.state.mkdir(parents=True, exist_ok=True)
        (self.state / "pid").write_text(str(unrelated.pid), encoding="utf-8")
        stop = self.run_helper("stop")
        self.assertEqual(stop.returncode, 0, stop.stderr)
        time.sleep(0.2)
        self.assertIsNone(unrelated.poll(), "stop killed a process that was not our tunnel")
        unrelated.kill()
        unrelated.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()
