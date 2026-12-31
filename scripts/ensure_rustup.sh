#!/bin/sh
# Put rustup on PATH for later workflow steps. Skip when it is already installed.
# The bootstrap installs into the runner user's cargo home and does not use sudo.
set -eu

if command -v rustup >/dev/null 2>&1; then
    rustup --version
    printf 'status=present\n'
    exit 0
fi

cargo_bin=${CARGO_HOME:-$HOME/.cargo}/bin
if [ -x "$cargo_bin/rustup" ]; then
    if [ -n "${GITHUB_PATH:-}" ]; then
        printf '%s\n' "$cargo_bin" >> "$GITHUB_PATH"
    fi
    printf 'status=cache\n'
    exit 0
fi

if [ "${ENSURE_RUSTUP_DRY_RUN:-0}" = 1 ]; then
    printf 'status=missing\n'
    exit 0
fi

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
curl --proto '=https' --tlsv1.2 --fail --show-error --location --retry 3 \
    https://sh.rustup.rs -o "$tmp"
sh "$tmp" -y --default-toolchain none --profile minimal --no-modify-path
if [ ! -x "$cargo_bin/rustup" ]; then
    printf '%s\n' 'rustup install did not produce a rustup binary' >&2
    exit 1
fi
if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$cargo_bin" >> "$GITHUB_PATH"
fi
printf 'status=installed\n'
