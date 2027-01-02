"""Regression tests for the product-site build script."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def load_build_site():
    path = ROOT / "scripts" / "build_site.py"
    spec = importlib.util.spec_from_file_location("build_site", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class BuildSiteTests(unittest.TestCase):
    def test_parse_changelog_and_build_dist(self) -> None:
        mod = load_build_site()
        entries = mod.parse_changelog(limit=3)
        self.assertGreaterEqual(len(entries), 1)
        self.assertIn("version", entries[0])
        self.assertTrue(entries[0]["subsections"])
        zh_entries = mod.parse_changelog(mod.CHANGELOG_ZH, limit=3)
        self.assertEqual(
            [e["version"] for e in entries],
            [e["version"] for e in zh_entries],
        )

        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp) / "dist"
            original = mod.DIST
            try:
                mod.DIST = dist
                out = mod.build()
                self.assertEqual(out, dist)
                index = (dist / "index.html").read_text(encoding="utf-8")
                product = (dist / "product.html").read_text(encoding="utf-8")
                get_started = (dist / "get-started.html").read_text(encoding="utf-8")
                changelog = (dist / "changelog.html").read_text(encoding="utf-8")
                demo = (dist / "demo.html").read_text(encoding="utf-8")
                demo_js = (dist / "demo.js").read_text(encoding="utf-8")
                cli_html = (dist / "cli.html").read_text(encoding="utf-8")
                cli_js = (dist / "cli-demo.js").read_text(encoding="utf-8")
                agent_html = (dist / "agent.html").read_text(encoding="utf-8")
                agent_js = (dist / "agent-demo.js").read_text(encoding="utf-8")
                self.assertNotIn("__VERSION__", index)
                self.assertNotIn("__CHANGELOG_BODY__", changelog)
                self.assertIn("Bot VM Ops", index)
                self.assertTrue((dist / "styles.css").is_file())
                self.assertTrue((dist / "i18n.js").is_file())
                self.assertTrue((dist / "demo.css").is_file())
                i18n = (dist / "i18n.js").read_text(encoding="utf-8")
                self.assertIn("demo.html", index)
                self.assertIn("demo.html?embed=1", index)
                self.assertIn("演示数据", demo)
                self.assertIn("Demo data", i18n)
                self.assertIn("usage.monitor.title", i18n)
                self.assertIn("usage.review.title", get_started)
                self.assertNotIn("fetch(", demo_js)
                self.assertNotIn("XMLHttpRequest", demo_js)
                self.assertNotIn("/api/", demo_js)
                self.assertIn("demo-linux", demo_js)
                self.assertIn("worker-a", demo_js)
                self.assertIn("cli.html", index)
                self.assertIn("agent.html", index)
                self.assertIn("bot-vm-ops health --json", cli_js)
                self.assertIn("bot-vm-ops system current --json", cli_js)
                self.assertIn("bot-vm-ops processes list --sort memory --limit 20 --json", cli_js)
                self.assertIn("bot-vm-ops files list --json", cli_js)
                self.assertIn("bot-vm-ops files read notes/todo.md --json", cli_js)
                self.assertIn("bot-vm-ops files mkdir review-packs/demo --json", cli_js)
                self.assertNotIn("bot-vm-ops review", cli_js)
                self.assertIn("schema_version", cli_js)
                self.assertNotIn("fetch(", cli_js)
                self.assertNotIn("fetch(", agent_js)
                self.assertIn("现在 CPU、内存和磁盘怎么样？", agent_js)
                self.assertIn("How are CPU, memory, and disk looking right now?", agent_js)
                self.assertIn("cli-demo.js", cli_html)
                self.assertIn("agent-demo.js", agent_html)
                self.assertNotIn("__VERSION__", i18n)
                self.assertIn('data-lang-switch', index)
                self.assertIn("i18n.js", index)
                self.assertIn('data-locale-show="en"', changelog)
                self.assertIn('data-locale-show="zh-CN"', changelog)
                self.assertIn("start.docsHtml", get_started)
                self.assertIn("changelog.footerHtml", changelog)
                self.assertIn("product.archDiagram", product)
                version = mod.read_version()
                self.assertIn(version, index)
                self.assertIn(entries[0]["version"], changelog)
                for page, text in (
                    ("index", index),
                    ("product", product),
                    ("get-started", get_started),
                ):
                    self.assertNotRegex(
                        text,
                        r"\bMCP\b",
                        msg=f"{page}.html must not advertise MCP",
                    )
                    self.assertNotIn("bot-vm-ops mcp", text)
            finally:
                mod.DIST = original

    def test_changelog_locale_windows_must_match(self) -> None:
        mod = load_build_site()
        with self.assertRaises(SystemExit):
            mod.render_changelog_locales(
                [{"version": "1.0.0", "date": "", "subsections": []}],
                [{"version": "0.9.0", "date": "", "subsections": []}],
            )

    def test_unresolved_placeholder_fails(self) -> None:
        mod = load_build_site()
        with self.assertRaises(SystemExit):
            mod.substitute("hello __MISSING__", {"VERSION": "1.0.0"})


    def test_agent_prompt_defers_to_skill_setup(self) -> None:
        skill = (ROOT / "skills" / "bot-vm-ops" / "SKILL.md").read_text(encoding="utf-8")
        self.assertIn("## Setup", skill)
        self.assertIn("bot-vm-ops health --json", skill)
        self.assertIn("bot-vm-ops serve", skill)
        self.assertIn("scripts/install.sh", skill)
        self.assertTrue((ROOT / "skills" / "bot-vm-ops" / "scripts" / "install.sh").is_file())

        source = (ROOT / "site" / "get-started.html").read_text(encoding="utf-8")
        start = source.index('id="agent-setup-prompt"')
        end = source.index("</pre>", start)
        prompt = source[start:end]
        self.assertIn("npx --yes skills add fenfenxu/bot-vmops --skill bot-vm-ops --yes", prompt)
        self.assertIn("scripts/install.sh", prompt)
        self.assertIn("Setup", prompt)
        self.assertIn("不要打印登录 token", prompt)
        self.assertNotIn("安装 CLI", prompt)
        self.assertNotIn("fenfenxu/bot-vm-ops", prompt)
        self.assertIn('id="agent-setup-prompt-en"', source)
        self.assertIn("Never print the login token", source)
        self.assertIn("https://github.com/fenfenxu/bot-vmops", source)
        # Keep the pasteable Prompt short; serve/health details live in the Skill.
        self.assertNotIn("tunnel-token", prompt)
        self.assertNotIn("--file-root /workspace", prompt)
        self.assertLess(len(prompt), 1200)

    def test_readme_no_longer_waits_for_public_release(self) -> None:
        zh = (ROOT / "README.md").read_text(encoding="utf-8")
        en = (ROOT / "README.en.md").read_text(encoding="utf-8")
        self.assertNotIn("公开仓库 `fenfenxu/bot-vmops` 上线并发布 Release 之后", zh)
        self.assertNotIn("only after the public repository", en)
        self.assertIn("v0.3.8", zh)
        self.assertIn("v0.3.8", en)

if __name__ == "__main__":
    unittest.main()
