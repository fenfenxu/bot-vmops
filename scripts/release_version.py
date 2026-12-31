#!/usr/bin/env python3
"""Reject unsupported release tags and mismatches before starting release builds."""
import argparse
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def release_version(tag, manifest):
    if not re.fullmatch(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", tag, re.ASCII):
        raise ValueError("release tag must be vX.Y.Z (stable version, no leading zeros)")
    version = tag[1:]
    if manifest["package"]["version"] != version:
        raise ValueError("release tag does not match Cargo.toml package.version")
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    args = parser.parse_args()
    try:
        version = release_version(args.tag, tomllib.loads((ROOT / "Cargo.toml").read_text()))
    except (ValueError, KeyError, OSError) as error:
        parser.exit(1, f"release-version: {error}\n")
    print(f"version={version}")
