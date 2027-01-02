#!/usr/bin/env python3
"""Build the public product site from site/ templates into site/dist/.

Substitutes the Cargo.toml version and renders changelog.html from CHANGELOG.md.
Does not embed into the Rust binary; the console stays in web/.
"""

from __future__ import annotations

import argparse
import html
import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
DIST = SITE / "dist"
CARGO = ROOT / "Cargo.toml"
CHANGELOG = ROOT / "CHANGELOG.md"
CHANGELOG_ZH = ROOT / "CHANGELOG.zh-CN.md"

VERSION_RE = re.compile(r'^version\s*=\s*"([^"]+)"\s*$', re.M)
SECTION_RE = re.compile(r"^## (.+?)\s*$", re.M)
SUBSECTION_RE = re.compile(r"^### (.+?)\s*$", re.M)

# Keep product-site body in sync across locales (same window as English).
CHANGELOG_LIMIT = 6


def read_version() -> str:
    text = CARGO.read_text(encoding="utf-8")
    match = VERSION_RE.search(text)
    if not match:
        raise SystemExit("Cargo.toml missing version")
    return match.group(1)


def parse_changelog(path: Path = CHANGELOG, limit: int = CHANGELOG_LIMIT) -> list[dict]:
    if not path.is_file():
        raise SystemExit(f"missing changelog: {path}")
    text = path.read_text(encoding="utf-8")
    parts = SECTION_RE.split(text)
    # parts: [preamble, title1, body1, title2, body2, ...]
    entries: list[dict] = []
    for i in range(1, len(parts), 2):
        title = parts[i].strip()
        body = parts[i + 1] if i + 1 < len(parts) else ""
        version = title
        date = ""
        if " - " in title:
            version, date = [p.strip() for p in title.split(" - ", 1)]
        subsections: list[tuple[str, list[str]]] = []
        sub_parts = SUBSECTION_RE.split(body)
        # [pre, h1, b1, h2, b2, ...]
        for j in range(1, len(sub_parts), 2):
            heading = sub_parts[j].strip()
            chunk = sub_parts[j + 1] if j + 1 < len(sub_parts) else ""
            items = []
            for line in chunk.splitlines():
                line = line.strip()
                if line.startswith("- "):
                    items.append(line[2:].strip())
            if items:
                subsections.append((heading, items))
        entries.append(
            {
                "version": version,
                "date": date,
                "subsections": subsections,
            }
        )
        if len(entries) >= limit:
            break
    if not entries:
        raise SystemExit(f"{path.name} has no ## sections")
    return entries


def render_changelog_body(entries: list[dict]) -> str:
    blocks: list[str] = []
    for entry in entries:
        header_bits = [f"<h3>{html.escape(entry['version'])}</h3>"]
        if entry["date"]:
            header_bits.append(
                f'<time datetime="{html.escape(entry["date"])}">{html.escape(entry["date"])}</time>'
            )
        parts = [
            '<article class="change">',
            f'  <header>\n    {" ".join(header_bits)}\n  </header>',
        ]
        for heading, items in entry["subsections"]:
            parts.append(f"  <h4>{html.escape(heading)}</h4>")
            parts.append("  <ul>")
            for item in items:
                parts.append(f"    <li>{html.escape(item)}</li>")
            parts.append("  </ul>")
        parts.append("</article>")
        blocks.append("\n".join(parts))
    return "\n".join(blocks)


def render_changelog_locales(
    en_entries: list[dict], zh_entries: list[dict]
) -> str:
    """Emit EN + zh-CN bodies; site/i18n.js toggles via data-locale-show."""
    en_ids = [e["version"] for e in en_entries]
    zh_ids = [e["version"] for e in zh_entries]
    if en_ids != zh_ids:
        raise SystemExit(
            "CHANGELOG.md and CHANGELOG.zh-CN.md version windows differ: "
            f"en={en_ids!r} zh={zh_ids!r}"
        )
    return "\n".join(
        [
            '<div class="changelog-locale" data-locale-show="en">',
            render_changelog_body(en_entries),
            "</div>",
            '<div class="changelog-locale" data-locale-show="zh-CN" hidden>',
            render_changelog_body(zh_entries),
            "</div>",
        ]
    )


def substitute(text: str, mapping: dict[str, str]) -> str:
    out = text
    for key, value in mapping.items():
        out = out.replace(f"__{key}__", value)
    if "__" in out and re.search(r"__[A-Z0-9_]+__", out):
        leftover = sorted(set(re.findall(r"__[A-Z0-9_]+__", out)))
        raise SystemExit(f"unresolved placeholders: {', '.join(leftover)}")
    return out


def build() -> Path:
    if not SITE.is_dir():
        raise SystemExit(f"missing site directory: {SITE}")
    version = read_version()
    en_entries = parse_changelog(CHANGELOG)
    zh_entries = parse_changelog(CHANGELOG_ZH)
    recommended = next(
        (e["version"] for e in en_entries if e["version"] != "Unreleased"),
        version,
    )
    mapping = {
        "VERSION": version,
        "RECOMMENDED_VERSION": recommended,
        "CHANGELOG_BODY": render_changelog_locales(en_entries, zh_entries),
    }

    if DIST.exists():
        shutil.rmtree(DIST)
    DIST.mkdir(parents=True)

    for path in SITE.iterdir():
        if path.name == "dist" or path.name.startswith("."):
            continue
        if path.is_dir():
            continue
        if path.suffix.lower() in {".html", ".css", ".js", ".svg", ".txt", ".xml"}:
            target = DIST / path.name
            if path.suffix.lower() in {".html", ".js"}:
                target.write_text(
                    substitute(path.read_text(encoding="utf-8"), mapping),
                    encoding="utf-8",
                )
            else:
                shutil.copy2(path, target)

    required = [
        "index.html",
        "product.html",
        "get-started.html",
        "changelog.html",
        "demo.html",
        "demo.css",
        "demo.js",
        "cli.html",
        "cli-demo.js",
        "agent.html",
        "agent-demo.js",
        "styles.css",
        "i18n.js",
    ]
    missing = [name for name in required if not (DIST / name).is_file()]
    if missing:
        raise SystemExit(f"site dist missing: {', '.join(missing)}")
    return DIST


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="build into a temp-like dist and exit 0 when required files exist",
    )
    args = parser.parse_args(argv)
    dist = build()
    print(f"built product site → {dist.relative_to(ROOT)} (version {read_version()})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
