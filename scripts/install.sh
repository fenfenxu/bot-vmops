#!/bin/sh
# Prepared releases fill these two defaults; the source template has none.
set -eu
umask 077
version=''
base_url=''
bin_dir=''
asset_dir=''
work_dir=''
stage_dir=''

fail() { printf 'bot-vm-ops installer: %s\n' "$*" >&2; exit 1; }
cleanup() {
    [ -z "$work_dir" ] || rm -rf "$work_dir"
    [ -z "$stage_dir" ] || rm -rf "$stage_dir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

usage() {
    cat <<'EOF'
Usage: sh install.sh [options]
  --version VERSION    Exact release version (e.g. 0.1.0)
  --base-url URL       HTTPS release root; downloads from URL/vVERSION/
  --bin-dir PATH       Install directory (default: $HOME/.local/bin)
  --asset-dir PATH     Use already-downloaded assets and SHA256SUMS, offline
  --help               Show this help

Environment:
  BOT_VM_OPS_RELEASE_BASE  Optional override for --base-url. Loopback HTTP
                           (127.0.0.1, localhost, ::1) is allowed only when
                           this variable is set, for local smoke tests.
                           Production installs still require HTTPS.

Installs only the native binary. Never invokes sudo, starts a process,
changes PATH, registers services, or deletes configuration/history.
EOF
}
while [ "$#" -gt 0 ]; do
    case "$1" in
        --help) usage; exit 0 ;;
        --version|--base-url|--bin-dir|--asset-dir)
            [ "$#" -ge 2 ] && [ -n "$2" ] || fail "missing value for $1"
            case "$1" in
                --version) version=$2 ;;
                --base-url) base_url=$2 ;;
                --bin-dir) bin_dir=$2 ;;
                --asset-dir) asset_dir=$2 ;;
            esac
            shift 2 ;;
        *) fail "unknown option: $1" ;;
    esac
done
printf '%s\n' "$version" | LC_ALL=C grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || fail 'provide an exact stable --version'
[ "$(uname -s)" = Linux ] || fail 'only Linux is supported'
case "$(uname -m)" in
    x86_64|amd64) architecture=x86_64 ;;
    aarch64|arm64) architecture=aarch64 ;;
    *) fail 'only Linux x86_64 and aarch64 are supported' ;;
esac
if [ -z "$bin_dir" ]; then
    [ -n "${HOME:-}" ] || fail 'HOME is unset; provide --bin-dir'
    bin_dir=$HOME/.local/bin
fi
case "$bin_dir" in /*) ;; *) fail '--bin-dir must be an absolute path' ;; esac
target=$bin_dir/bot-vm-ops
[ ! -L "$target" ] || fail 'destination is a symlink; select another --bin-dir (npm may own this command)'
[ ! -e "$target" ] || [ -f "$target" ] || fail 'destination is not a regular file'
asset=bot-vm-ops-v$version-linux-$architecture
work_dir=$(mktemp -d "${TMPDIR:-/tmp}/bot-vm-ops-download.XXXXXX")

if [ -n "${BOT_VM_OPS_RELEASE_BASE:-}" ]; then
    base_url=$BOT_VM_OPS_RELEASE_BASE
fi
if [ -n "$asset_dir" ]; then
    cp "$asset_dir/SHA256SUMS" "$work_dir/SHA256SUMS"
    cp "$asset_dir/$asset" "$work_dir/$asset"
else
    proto=''
    loopback_http=0
    case "$base_url" in
        https://?*) proto=https ;;
        http://127.0.0.1|http://127.0.0.1/*|http://127.0.0.1:*) loopback_http=1 ;;
        http://localhost|http://localhost/*|http://localhost:*) loopback_http=1 ;;
        http://\[::1\]|http://\[::1\]/*|http://\[::1\]:*) loopback_http=1 ;;
    esac
    if [ "$loopback_http" = 1 ]; then
        [ -n "${BOT_VM_OPS_RELEASE_BASE:-}" ] || fail 'provide an HTTPS --base-url or an offline --asset-dir'
        proto=http
    fi
    [ -n "$proto" ] || fail 'provide an HTTPS --base-url or an offline --asset-dir'
    command -v curl >/dev/null 2>&1 || fail 'curl is required for downloads'
    for file in SHA256SUMS "$asset"; do
        curl --fail --silent --show-error --location --proto "=$proto" --proto-redir "=$proto" \
            --connect-timeout 15 --max-time 180 --retry 2 \
            "${base_url%/}/v$version/$file" -o "$work_dir/$file"
    done
fi
expected=$(awk -v asset="$asset" '
    $2 == asset {
        if (NF != 2 || length($1) != 64 || $1 ~ /[^0-9a-fA-F]/) exit 1
        hash = tolower($1); matches++
    }
    END { if (matches != 1) exit 1; print hash }
' "$work_dir/SHA256SUMS") || fail 'missing, malformed, or duplicate checksum entry'
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$work_dir/$asset" | awk '{ print $1 }')
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$work_dir/$asset" | awk '{ print $1 }')
else
    fail 'sha256sum or shasum is required'
fi
[ "$actual" = "$expected" ] || fail 'SHA-256 mismatch; existing installation was not changed'

# Stage beside the destination so replacement is atomic on the same filesystem.
mkdir -p "$bin_dir"
stage_dir=$(mktemp -d "$bin_dir/.bot-vm-ops-install.XXXXXX")
cp "$work_dir/$asset" "$stage_dir/bot-vm-ops"
chmod 755 "$stage_dir/bot-vm-ops"
[ ! -L "$target" ] || fail 'destination became a symlink'
mv -f "$stage_dir/bot-vm-ops" "$target"
printf 'Installed bot-vm-ops %s at %s\n' "$version" "$target"
printf 'Run: "%s" --help\n' "$target"
printf 'If the command is not on PATH, use its absolute path or add %s to PATH.\n' "$bin_dir"
