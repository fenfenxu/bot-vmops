# 安装

安装只放下 `bot-vm-ops` 程序，不启动服务，不改 shell 配置，也不删除已有数据。请安装 GitHub Releases 或 npm 上的 **latest**。

已发布渠道目前只提供 **Linux x86_64 / ARM64** 二进制。不需要 sudo、Docker 或本机 Rust。npm 渠道需要 Node.js 18+。

## npm

一次性试用：

```sh
npx --yes @chufa/bot-vm-ops --version
```

全局安装：

```sh
npm install -g --include=optional --ignore-scripts @chufa/bot-vm-ops
bot-vm-ops --version
```

装到 `$HOME/.local`：

```sh
npm install -g --prefix "$HOME/.local" --include=optional --ignore-scripts @chufa/bot-vm-ops
"$HOME/.local/bin/bot-vm-ops" --version
```

必须保留 optional dependencies，平台包才会带上对应架构的原生程序。可以禁用 lifecycle scripts。启动时 Node 只负责找到二进制，随后由原生程序接手。

## GitHub Release 安装器

```sh
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o /tmp/bot-vm-ops-install.sh
sh /tmp/bot-vm-ops-install.sh
"$HOME/.local/bin/bot-vm-ops" --version
```

常用选项：

```sh
sh /tmp/bot-vm-ops-install.sh --help
sh /tmp/bot-vm-ops-install.sh --bin-dir "$HOME/.local/bin"
```

指定版本时，下载**同一 Release** 的 `install.sh`，或给源码里的 `scripts/install.sh` 传入 `--version` 和 HTTPS `--base-url`。不要混用不同版本的二进制和校验文件。

离线安装：先下载该版本的二进制和 `SHA256SUMS`，再运行：

```sh
sh scripts/install.sh --version X.Y.Z --asset-dir /absolute/path/to/assets \
  --bin-dir "$HOME/.local/bin"
```

把 `X.Y.Z` 换成实际版本号。

npm 入口如果已经占用同一个路径上的软链接，二进制安装器会拒绝覆盖。先卸载旧渠道，或换一个 `--bin-dir`。

## 从源码构建

```sh
python3 scripts/verify.py deps
python3 scripts/verify.py build
./target/release/bot-vm-ops --version
```

需要固定的 Rust 工具链、C 编译器（编译内置 SQLite）、Python 3.11+ 和 Node.js 22。没有 `make` 时直接用上面的 `python3 scripts/verify.py`。开发细节见 [工程文档](../dev/engineering.md)。

## 给 Agent 安装 CLI 和 Skill

```sh
set -eu
install_dir="$(mktemp -d)"
trap 'rm -rf "$install_dir"' EXIT
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o "$install_dir/install.sh"
sh "$install_dir/install.sh" --bin-dir "$HOME/.local/bin"
npx skills add fenfenxu/bot-vm-ops --skill bot-vm-ops --agent codex --global --yes
```

只装 Skill：

```sh
npx skills add fenfenxu/bot-vm-ops --skill bot-vm-ops --agent codex --global --yes
```

装完后按 [SKILL.md](../../skills/bot-vm-ops/SKILL.md) 的 Setup 启动服务并探活。Skill 安装需要能访问公开的 GitHub 仓库。

## 下一步

[快速开始](getting-started.md)
