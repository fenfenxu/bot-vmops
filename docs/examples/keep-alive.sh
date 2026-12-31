#!/bin/sh
# Restart bot-vm-ops serve if it exits. This does not survive a platform
# rebuild, and it is not a substitute for systemd or launchd.
set -eu

bin=${BOT_VM_OPS_BIN:-bot-vm-ops}
delay=${BOT_VM_OPS_RESTART_DELAY:-3}

if ! command -v "$bin" >/dev/null 2>&1 && [ ! -x "$bin" ]; then
    printf 'keep-alive: cannot find %s\n' "$bin" >&2
    exit 1
fi

trap 'exit 0' INT TERM

while :; do
    "$bin" serve "$@" || true
    printf 'keep-alive: serve exited; restarting in %s seconds\n' "$delay" >&2
    sleep "$delay"
done
