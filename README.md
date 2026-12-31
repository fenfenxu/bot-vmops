# Bot VM Ops

在自己的 Linux 机器上跑一个轻量运维控制台：看 CPU / 内存 / 磁盘 / 进程，管理授权目录里的文件，并把本机目录做成带有效期的审阅链接发给别人。服务默认只监听本机回环地址。

English: [README.en.md](README.en.md)

> 控制台截图尚未放入本仓库。安装并登录后，浏览器打开 `http://127.0.0.1:9876` 即可看到实时总览、文件管理和审阅包页面。

## 适合谁

- 在 Linux 主机或虚拟机上跑 Bot / Agent，需要看机器状态、翻工作目录、给别人发审阅链接。
- 希望程序装在用户目录、用自己的普通用户运行，不需要 root。
- 需要从手机或另一台电脑打开面板时，再自行加 SSH 转发或 Cloudflare Tunnel。

已发布的安装包面向 **Linux x86_64 和 ARM64**。macOS 可用于从源码构建和开发验证；官方 npm 包与 GitHub Release 安装器目前只提供 Linux 二进制。

## 安装

三种方式任选其一。安装只放下程序，不会自动启动服务。请使用 GitHub Releases 或 npm 上的 **latest** 版本。

### npm（需要 Node.js 18+）

```sh
npx --yes @chufa/bot-vm-ops --version
npm install -g --include=optional --ignore-scripts @chufa/bot-vm-ops
bot-vm-ops --version
```

装到用户目录、避免改系统全局 prefix：

```sh
npm install -g --prefix "$HOME/.local" --include=optional --ignore-scripts @chufa/bot-vm-ops
"$HOME/.local/bin/bot-vm-ops" --version
```

### GitHub Release 安装器（不需要 Node、Rust 或 Docker）

```sh
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o /tmp/bot-vm-ops-install.sh
sh /tmp/bot-vm-ops-install.sh
"$HOME/.local/bin/bot-vm-ops" --version
```

安装器按架构下载对应二进制并校验 SHA-256，默认装到 `$HOME/.local/bin`。

### 从源码构建

需要 Rust（见 `rust-toolchain.toml`）、C 编译器、Python 3.11+，以及 Node.js 22（见 `web/.nvmrc`）。

```sh
python3 scripts/verify.py deps
python3 scripts/verify.py build
./target/release/bot-vm-ops --version
```

更完整的安装选项见 [安装说明](docs/user/install.md)。在 Grok Bot 工作区里安装，见下面单独一节。

## 三步开始用

```sh
bot-vm-ops doctor --json
bot-vm-ops server start --file-root "$HOME"
bot-vm-ops health --json
```

1. 浏览器打开 `http://127.0.0.1:9876`。
2. 用 token 登录。默认 token 在 `$HOME/.config/bot-vm-ops/token`（权限 0600）。不要把 token 发到聊天或日志里。
3. 登录后可看总览、进程、历史、文件、Bot 和审阅包。

没有 systemd 时，`doctor` 仍可能退出码 1，这不代表安装失败。前台运行可用 `bot-vm-ops serve --file-root "$HOME"`。详见 [快速开始](docs/user/getting-started.md)。

## 日常能做什么

- 实时监控和历史曲线
- 授权目录内的文件浏览、上传下载、文本编辑、预览
- 审阅包：登记本机目录，生成带有效期的分享链接
- Bot 列表、日志和诊断（需配置 `bots.json`）
- `bot-vm-ops doctor` 检查本机能力

说明：[日常使用](docs/user/daily-use.md)、[审阅包](docs/user/review-packs.md)、[配置参考](docs/user/configuration.md)。

## 在 Grok Bot 里运行

只有当你的环境把项目放在 `/workspace/bot-vm-ops` 时才需要这一节。普通 Linux 主机请用上面的安装方式。

```sh
cd /workspace/bot-vm-ops
./install-bin.sh
mkdir -p data
./run.sh --token-file /workspace/bot-vm-ops/data/token --file-root /workspace
```

`install-bin.sh` 把 npm 平台包里的原生程序复制到工作区的 `bin/`，避免依赖可能被清掉的 `node_modules`。更新时重新运行 `./install-bin.sh`，再按平台方式重启服务。细节见 [在 Grok Bot 中运行](docs/user/grok-bot.md)。

## 后台、远程访问、升级

- 后台：`bot-vm-ops server start|stop|restart|status|log`。这不会在开机时自动拉起。常驻示例见 [作为服务运行](docs/user/service.md)。
- 远程：服务仍绑定回环地址。用隧道或反向代理时设置 `--web-origin`。审阅链接源站可用 `--public-base` 或 `BOT_REVIEW_PUBLIC_BASE`。见 [远程访问](docs/user/remote-access.md)。
- 升级 / 卸载 / 数据位置：见 [升级与卸载](docs/user/upgrade.md)。

## 文档

| 文档 | 内容 |
| --- | --- |
| [快速开始](docs/user/getting-started.md) | 首次启动、token、登录 |
| [安装](docs/user/install.md) | npm、Release 安装器、源码 |
| [日常使用](docs/user/daily-use.md) | 控制台、文件、Bot、历史、doctor |
| [审阅包](docs/user/review-packs.md) | 登记、预览链接、撤销 |
| [作为服务运行](docs/user/service.md) | `server` 命令、systemd、launchd、守护脚本 |
| [远程访问](docs/user/remote-access.md) | Tunnel、Access、`--web-origin` |
| [升级与卸载](docs/user/upgrade.md) | 各渠道升级、降级、数据清理 |
| [配置参考](docs/user/configuration.md) | 全部 serve 参数、环境变量、目录、`bots.json`、`roots.json` |
| [常见问题](docs/user/faq.md) | doctor 退出码、端口占用、数据库占用等 |
| [English README](README.en.md) | English overview |

开发与验收说明在 [docs/dev/](docs/dev/engineering.md)。贡献方式见 [CONTRIBUTING.md](CONTRIBUTING.md)。安全问题见 [SECURITY.md](SECURITY.md)。

本项目采用 [Apache-2.0](LICENSE)。
