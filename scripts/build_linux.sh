#!/bin/sh
# SQLite is compiled and linked statically; a target musl C compiler is required.
set -eu
task_targets='x86_64-unknown-linux-musl aarch64-unknown-linux-musl'
if [ "$#" -gt 0 ]; then
    [ "$#" -eq 2 ] && [ "$1" = --target ] || {
        printf '%s\n' 'Usage: sh scripts/build_linux.sh [--target <Linux musl target>]' >&2
        exit 2
    }
    case "$2" in
        x86_64-unknown-linux-musl|aarch64-unknown-linux-musl) task_targets=$2 ;;
        *) printf '%s\n' 'Unsupported target; expected Linux x86_64 or aarch64 musl' >&2; exit 2 ;;
    esac
fi
task_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$task_root"
if ! command -v cargo >/dev/null 2>&1; then
    export CARGO_HOME="$task_root/.cache/rust/cargo"
    export RUSTUP_HOME="$task_root/.cache/rust/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
task_sysroot=$(rustc --print sysroot)
task_host=$(rustc -vV | sed -n 's/^host: //p')
task_lld="$task_sysroot/lib/rustlib/$task_host/bin/rust-lld"
if [ ! -x "$task_lld" ]; then
    printf '%s\n' "Rust bundled linker not found: $task_lld" >&2
    exit 1
fi
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$task_lld"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$task_lld"
export RUSTFLAGS="${RUSTFLAGS:-} -C linker-flavor=ld.lld -C link-self-contained=yes"
task_build_dir=""
if [ "${BOT_VM_LEAN_BUILD:-0}" = 1 ]; then
    task_build_dir=$(mktemp -d "$task_root/target/.linux-build.XXXXXX")
    export CARGO_TARGET_DIR="$task_build_dir"
    export CARGO_PROFILE_DEV_DEBUG=0
    trap 'rm -rf -- "$task_build_dir"' EXIT
fi
for task_target in $task_targets; do
    task_cc_name="CC_$(printf '%s' "$task_target" | tr '-' '_')"
    task_cc=$(printenv "$task_cc_name" || true)
    if [ -z "$task_cc" ] && [ -z "${TARGET_CC:-}" ] && [ -z "${CC:-}" ]; then
        task_arch=${task_target%%-*}
        if command -v "$task_arch-linux-musl-gcc" >/dev/null 2>&1; then
            task_cc="$task_arch-linux-musl-gcc"
        elif [ "$(uname -s)" = Linux ] && [ "$(uname -m)" = "$task_arch" ] && command -v musl-gcc >/dev/null 2>&1; then
            task_cc=musl-gcc
        else
            printf '%s\n' "SQLite requires a target C compiler for $task_target. Set $task_cc_name (and target AR if needed), or install musl-tools on a matching native Linux host." >&2
            exit 1
        fi
    fi
    if [ -n "$task_cc" ]; then export "$task_cc_name=$task_cc"; fi
    task_run_cargo() {
        task_stage=$1
        shift
        if cargo "$@"; then
            return 0
        else
            task_status=$?
            printf '%s\n' "Linux build failed for $task_target during cargo $task_stage (exit $task_status)." >&2
            exit "$task_status"
        fi
    }
    task_run_cargo check check --offline --locked --all-targets --target "$task_target"
    task_run_cargo build build --offline --locked --release --target "$task_target"
    if [ -n "$task_build_dir" ]; then
        mkdir -p "$task_root/target/$task_target/release"
        cp "$task_build_dir/$task_target/release/bot-vm-ops" "$task_root/target/$task_target/release/bot-vm-ops"
        rm -rf -- "$task_build_dir/$task_target"
    fi
done
