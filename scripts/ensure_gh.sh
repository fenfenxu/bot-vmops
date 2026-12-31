#!/bin/sh
# Put the GitHub CLI on PATH for the release job. Skip when gh is already installed.
# The download is the official linux tarball and does not use sudo.
set -eu

version=${GH_VERSION:-2.103.0}

if command -v gh >/dev/null 2>&1; then
    gh --version
    printf 'status=present\n'
    exit 0
fi

dest=${GH_INSTALL_DIR:-$HOME/.local/bin}
if [ -x "$dest/gh" ]; then
    if [ -n "${GITHUB_PATH:-}" ]; then
        printf '%s\n' "$dest" >> "$GITHUB_PATH"
    fi
    printf 'status=cache\n'
    exit 0
fi

if [ "${ENSURE_GH_DRY_RUN:-0}" = 1 ]; then
    printf 'status=missing version=%s\n' "$version"
    exit 0
fi

case $(uname -m) in
    x86_64|amd64) gh_arch=amd64 ;;
    aarch64|arm64) gh_arch=arm64 ;;
    *) printf '%s\n' 'unsupported architecture for GitHub CLI' >&2; exit 1 ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
url="https://github.com/cli/cli/releases/download/v${version}/gh_${version}_linux_${gh_arch}.tar.gz"
curl --fail --show-error --location --proto '=https' --proto-redir '=https' --retry 3 \
    "$url" -o "$tmp/gh.tgz"
tar -xz -C "$tmp" -f "$tmp/gh.tgz"
src="$tmp/gh_${version}_linux_${gh_arch}/bin/gh"
if [ ! -x "$src" ] && [ ! -f "$src" ]; then
    printf '%s\n' 'GitHub CLI archive did not contain bin/gh' >&2
    exit 1
fi
mkdir -p "$dest"
cp "$src" "$dest/gh"
chmod 755 "$dest/gh"
if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$dest" >> "$GITHUB_PATH"
fi
printf 'status=installed\n'
