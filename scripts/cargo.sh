#!/bin/sh
set -eu
task_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$task_root"
if ! command -v cargo >/dev/null 2>&1; then
    export CARGO_HOME="$task_root/.cache/rust/cargo"
    export RUSTUP_HOME="$task_root/.cache/rust/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
exec cargo "$@"
