#!/bin/sh
set -eu
umask 077

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
version=${1:-latest}
package='@chufa/bot-vm-ops'
package_dir=$root/npm/node_modules/@chufa/bot-vm-ops
bin_dir=$root/bin
target=$bin_dir/bot-vm-ops
stage=''

fail() { printf 'bot-vm-ops installer: %s\n' "$*" >&2; exit 1; }
cleanup() { [ -z "$stage" ] || rm -f -- "$stage"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

case "$version" in
    latest) ;;
    *) printf '%s\n' "$version" | LC_ALL=C grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || fail 'version must be latest or an exact stable X.Y.Z' ;;
esac
if [ "$#" -gt 1 ]; then fail 'usage: install-bin.sh [latest|VERSION]'; fi
command -v npm >/dev/null 2>&1 || fail 'npm is required'
command -v node >/dev/null 2>&1 || fail 'Node.js is required'

# Install under a disposable npm tree. The durable executable is copied below,
# outside node_modules, so a platform restore can discard npm's dependency tree.
npm install --prefix "$root/npm" --no-save --package-lock=false --include=optional \
    --ignore-scripts --no-audit --no-fund "$package@$version"
[ -f "$package_dir/resolve-binary.cjs" ] || fail 'npm install did not provide the launcher and optional platform binary'
binary=$(node "$package_dir/resolve-binary.cjs") || fail 'could not resolve the installed native binary'
[ -f "$binary" ] && [ -x "$binary" ] || fail 'resolved native binary is missing or not executable'

mkdir -p -- "$bin_dir"
[ ! -L "$target" ] || fail 'destination is a symlink; remove it before installing'
[ ! -e "$target" ] || [ -f "$target" ] || fail 'destination is not a regular file'
stage=$(mktemp "$bin_dir/.bot-vm-ops.XXXXXX")
cp -- "$binary" "$stage"
chmod 755 "$stage"
[ ! -L "$target" ] || fail 'destination became a symlink during installation'
mv -f -- "$stage" "$target"
stage=''
printf 'Installed native bot-vm-ops at %s\n' "$target"
printf 'Start it with: %s/run.sh\n' "$root"
