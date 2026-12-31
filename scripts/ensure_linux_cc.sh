#!/bin/sh
# Ensure C compilers for a Linux musl target on the current Linux host.
# Already-present tools are left untouched. apt runs only with passwordless
# sudo, and only to install a missing host compiler or native musl-tools.
# aarch64-linux-musl-gcc does not come from musl-tools; it is taken from
# PATH, $MUSL_CROSS_ROOT, or a musl.cc download that does not need sudo.
set -eu

usage() {
    printf '%s\n' 'Usage: sh scripts/ensure_linux_cc.sh --target <x86_64-unknown-linux-musl|aarch64-unknown-linux-musl> [--host-cc] [--dry-run]' >&2
    exit 2
}

target=
host_cc=0
dry=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --target)
            [ "$#" -ge 2 ] || usage
            target=$2
            shift 2
            ;;
        --host-cc) host_cc=1; shift ;;
        --dry-run) dry=1; shift ;;
        *) usage ;;
    esac
done
[ -n "$target" ] || usage

case "$target" in
    x86_64-unknown-linux-musl) arch=x86_64 ;;
    aarch64-unknown-linux-musl) arch=aarch64 ;;
    *) printf '%s\n' "Unsupported target: $target" >&2; exit 2 ;;
esac

host=$(uname -m)
case "$host" in
    amd64) host=x86_64 ;;
    arm64) host=aarch64 ;;
esac

tool="$arch-linux-musl-gcc"
root=${MUSL_CROSS_ROOT:-$HOME/.local}
cache_bin="$root/$arch-linux-musl-cross/bin"

note_path() {
    dir=$1
    if [ -n "${GITHUB_PATH:-}" ]; then
        printf '%s\n' "$dir" >> "$GITHUB_PATH"
    fi
    printf 'path=%s\n' "$dir"
}

musl_present() {
    if command -v "$tool" >/dev/null 2>&1; then
        printf 'musl=present tool=%s\n' "$tool"
        return 0
    fi
    if [ "$arch" = "$host" ] && command -v musl-gcc >/dev/null 2>&1; then
        printf 'musl=present tool=musl-gcc\n'
        return 0
    fi
    if [ -x "$cache_bin/$tool" ]; then
        note_path "$cache_bin"
        printf 'musl=cache tool=%s\n' "$cache_bin/$tool"
        return 0
    fi
    return 1
}

host_present() {
    if command -v cc >/dev/null 2>&1 || command -v gcc >/dev/null 2>&1; then
        printf 'host_cc=present\n'
        return 0
    fi
    return 1
}

if musl_present; then
    musl_state=ready
else
    musl_state=missing
fi
if [ "$host_cc" -eq 0 ] || host_present; then
    host_state=ready
else
    host_state=missing
fi

if [ "$dry" -eq 1 ]; then
    if [ "$musl_state" = missing ]; then
        if [ "$arch" = "$host" ]; then
            printf 'musl=missing action=apt-or-download package=musl-tools triple=%s-linux-musl\n' "$arch"
        else
            printf 'musl=missing action=download triple=%s-linux-musl\n' "$arch"
        fi
    fi
    if [ "$host_cc" -eq 1 ] && [ "$host_state" = missing ]; then
        printf 'host_cc=missing action=apt package=build-essential\n'
    fi
    exit 0
fi

if [ "$musl_state" = ready ] && [ "$host_state" = ready ]; then
    exit 0
fi

passwordless_sudo() {
    command -v sudo >/dev/null 2>&1 && sudo -n true >/dev/null 2>&1
}

set --
if [ "$host_state" = missing ]; then
    set -- "$@" build-essential
fi
if [ "$musl_state" = missing ] && [ "$arch" = "$host" ]; then
    set -- "$@" musl-tools
fi
if [ "$#" -gt 0 ]; then
    if passwordless_sudo; then
        if sudo env DEBIAN_FRONTEND=noninteractive apt-get update \
            && sudo env DEBIAN_FRONTEND=noninteractive apt-get install --yes "$@"; then
            printf 'apt=%s\n' "$*"
        else
            printf '%s\n' "apt install failed for: $*" >&2
        fi
    else
        printf '%s\n' 'passwordless sudo unavailable; skipped apt' >&2
    fi
fi

if [ "$host_cc" -eq 1 ] && ! host_present; then
    printf '%s\n' 'Host C compiler is missing. Install build-essential (gcc/cc) for the runner user.' >&2
    exit 1
fi

if musl_present; then
    exit 0
fi

mkdir -p "$root"
url="https://musl.cc/${arch}-linux-musl-cross.tgz"
printf 'downloading %s\n' "$url" >&2
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl --fail --show-error --location --retry 3 --proto '=https' --proto-redir '=https' \
    "$url" -o "$tmp/toolchain.tgz"
tar -xz -C "$root" -f "$tmp/toolchain.tgz"
if [ ! -x "$cache_bin/$tool" ]; then
    printf '%s\n' "Musl C compiler still missing: $tool" >&2
    printf '%s\n' "One-time setup: put $tool on PATH, or extract ${arch}-linux-musl-cross into $root." >&2
    if [ "$arch" = "$host" ]; then
        printf '%s\n' 'On Debian/Ubuntu with passwordless sudo: sudo apt-get install --yes musl-tools' >&2
    else
        printf '%s\n' 'The musl-tools package does not provide a cross compiler. aarch64 needs aarch64-linux-musl-gcc.' >&2
    fi
    exit 1
fi
note_path "$cache_bin"
printf 'musl=download tool=%s\n' "$cache_bin/$tool"
