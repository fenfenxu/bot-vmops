"""Development server origin configuration tests."""
import json
from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DevOriginTests(unittest.TestCase):
    def test_dev_backend_allows_the_vite_origin(self):
        result = subprocess.run(
            ["make", "-n", "dev-rs"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertIn("--web-origin http://127.0.0.1:5173", result.stdout)

    def test_vite_dev_server_uses_the_allowed_fixed_port(self):
        package = json.loads((ROOT / "web/package.json").read_text())
        self.assertIn("--port 5173", package["scripts"]["dev"])
        self.assertIn("--strictPort", package["scripts"]["dev"])


if __name__ == "__main__":
    unittest.main()
