# Bundled SQLite 的 Linux musl 构建

`rusqlite` 固定为 `=0.40.2` 并启用 `bundled`；`Cargo.lock` 固定 `libsqlite3-sys`、`cc` 和其他传递依赖。`scripts/build_linux.sh` 用 `--offline --locked` 编译，缺少 Cargo 缓存时会直接失败，不会静默更新依赖。

SQLite 编译需要能为所选目标生成 Linux musl 对象文件的 C 编译器。脚本优先使用 `CC_<target>`，随后兼容 `TARGET_CC` / `CC`；未设置覆盖项时，它会查找目标前缀编译器，或只在匹配的原生 Linux 主机上查找 `musl-gcc`。Cargo 检查或构建失败时，脚本保留 Cargo 的原始诊断，并补充目标、阶段和原始退出码。

## 准备工具链

在对应架构的 Ubuntu/Debian Linux 主机上安装 `musl-tools`，并为该主机目标安装 Rust 标准库：

```sh
sudo apt-get update
sudo apt-get install --yes musl-tools
TARGET=x86_64-unknown-linux-musl # aarch64 主机改用 aarch64-unknown-linux-musl
rustup target add "$TARGET"
```

在 macOS 等跨编译环境，可安装 Zig。注意 Rust `cc` crate 会追加 Rust target triple（例如 `x86_64-unknown-linux-musl`），而 Zig 0.17 不接受其中的 `unknown`。下面的临时包装器移除该参数，再传入 Zig 接受的 triple；缓存也放在可写的临时目录：

跨编译前，先安装 Rust 的两个 Linux 标准库 target。`make deps` 只安装前端 npm 依赖并抓取 Cargo 锁定依赖；`make build` 先构建前端，再以默认主机 target 构建 Rust release；`brew install zig` 只安装 Zig。它们都不会替代 `rustup target add` 安装 musl target 的 Rust 标准库。先运行下面的 `rustup target add` 命令，再执行对应架构的 Zig 构建。

```sh
brew install zig
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
set -eu
task_zig_dir=$(mktemp -d "${TMPDIR:-/tmp}/bot-vm-ops-zig.XXXXXX")
trap 'rm -rf "$task_zig_dir"' EXIT
mkdir -p "$task_zig_dir/global" "$task_zig_dir/local"
cat > "$task_zig_dir/zig-cc" <<'SH'
#!/bin/bash
set -euo pipefail
case "${ZIG_TARGET:?set ZIG_TARGET}" in
  x86_64-linux-musl|aarch64-linux-musl) ;;
  *) printf 'Unsupported Zig target: %s\n' "$ZIG_TARGET" >&2; exit 2 ;;
esac
args=()
while (($#)); do
  case "$1" in
    --target=*) shift ;;
    --target) shift; (($#)) && shift || true ;;
    *) args+=("$1"); shift ;;
  esac
done
exec zig cc -target "$ZIG_TARGET" "${args[@]}"
SH
chmod +x "$task_zig_dir/zig-cc"

ZIG_GLOBAL_CACHE_DIR="$task_zig_dir/global" ZIG_LOCAL_CACHE_DIR="$task_zig_dir/local" \
  ZIG_TARGET=x86_64-linux-musl \
  CC_x86_64_unknown_linux_musl="$task_zig_dir/zig-cc" \
  sh scripts/build_linux.sh --target x86_64-unknown-linux-musl
ZIG_GLOBAL_CACHE_DIR="$task_zig_dir/global" ZIG_LOCAL_CACHE_DIR="$task_zig_dir/local" \
  ZIG_TARGET=aarch64-linux-musl \
  CC_aarch64_unknown_linux_musl="$task_zig_dir/zig-cc" \
  sh scripts/build_linux.sh --target aarch64-unknown-linux-musl
```

如果编译器需要独立归档工具，再为同一目标设置 `AR_<target>`。跨编译依赖准备仍需先运行 `make deps`；release 二进制构建前按工程流程先构建前端并运行 `make build`。

## 构建与 ELF 检查

```sh
sh scripts/build_linux.sh
```

无参数时顺序构建 `x86_64-unknown-linux-musl` 和 `aarch64-unknown-linux-musl`；可以传 `--target <target>` 单独构建。脚本会分别运行离线锁定的 `cargo check --all-targets` 和 release 构建。CI 的两个目标分别在 `ubuntu-latest` 与 `ubuntu-24.04-arm` 上构建。主机架构与二进制一致时，`scripts/smoke_distribution.py` 复用 `scripts/prepare_release.py` 的 `validate_binary()` 检查 64 位小端 Linux ELF、预期 `e_machine`、程序头边界、可执行 `PT_LOAD` 和不存在 `PT_INTERP`（动态解释器），再做离线安装和服务冒烟。若主机架构与目标不一致，产物使用 `--elf-only` 做同一套 ELF 检查，不执行二进制。编译器的一次性准备见 [分发与安装](../distribution.md)。

这些 ELF 条件只证明二进制格式和无动态解释器，不证明 Linux 上的运行行为。`smoke_distribution.py` 的默认模式只接受原生 Linux x86_64 / aarch64，并在临时目录执行离线安装和服务冒烟；`--elf-only` 的跨编译结果不能代替它，也不能称为目标 Linux 实机通过。

构建脚本的工具 fixture 位于 `tests/test_verify.py`，覆盖缺少目标 C 编译器、目标 `cargo check` / `cargo build` 失败诊断及退出码传播。ELF 架构与动态解释器的拒绝用例位于 `tests/test_distribution.py`。
