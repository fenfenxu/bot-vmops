#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
binary=$root/bin/bot-vm-ops
[ -x "$binary" ] || {
    printf 'bot-vm-ops: native binary is missing; run %s/install-bin.sh first\n' "$root" >&2
    exit 1
}
exec "$binary" serve "$@"
