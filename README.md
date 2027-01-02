# Bot VM Ops

在自己的 Linux 机器上跑一个轻量运维控制台：看 CPU / 内存 / 磁盘 / 进程，管理授权目录里的文件，并把本机目录做成带有效期的审阅链接发给别人。服务默认只监听本机回环地址。把下面这段话复制给你的 AI Agent，它会自己装好并启用。

English: [README.en.md](README.en.md)

## 用 Agent 安装

把下面整段复制给你正在用的 Agent（Codex、Claude Code、Cursor、Grok Bot 等）：

```
请在这台 Linux 机器上安装并启用 Bot VM Ops。运行：npx --yes skills add fenfenxu/bot-vmops --skill bot-vm-ops --yes
然后打开刚安装的 bot-vm-ops Skill，严格按其中的 Setup 执行：若缺少 bot-vm-ops 二进制，用 Skill 自带的 scripts/install.sh 安装；接着启动服务、完成初始配置并做健康检查。完成后用一两句话汇报结果。不要打印登录 token，也不要读取 token 文件内容。
Setup 成功后，询问我是否要从手机或另一台电脑打开控制台。如果要，按 Skill 的 Remote access 做 Cloudflare 访问：先说明两条路——不用账号的临时 trycloudflare.com 链接，以及登录 Cloudflare 后绑定域名的稳定地址。我同意后再执行。不要向我要 Cloudflare 密码。远程访问可用后，把链接发给我，并告诉我可以登录控制台、看监控、浏览文件、做审阅包、列出 Bot。
```

Skill 会自己下载 Linux 二进制、校验 SHA-256、装到用户目录、启动服务并探活。不需要 sudo，也不需要你再单独装一遍 CLI。

已发布安装包面向 **Linux x86_64 和 ARM64**。公开仓库 [fenfenxu/bot-vmops](https://github.com/fenfenxu/bot-vmops) 已上线，Release [v0.3.8](https://github.com/fenfenxu/bot-vmops/releases/tag/v0.3.8) 已发布。上述 Prompt 可以从 GitHub 拉取 Skill 和二进制。

## 从手机或其他电脑访问

服务始终只在这台机器的本机地址上监听。要从手机打开面板，用 Cloudflare Tunnel 把公网 HTTPS 转到本机端口。有两种做法：

1. **先试用，不用注册 Cloudflare。** Agent 可以开一条临时的 `https://….trycloudflare.com` 链接。链接在隧道进程停掉后失效，拿到链接的人都能看到登录页，真正进入控制台仍要 token。适合先看一眼。
2. **要长期固定地址。** 用 Cloudflare CLI（`cf`）登录。没有账号时，在登录页自己注册；Agent 只把链接和一次性验证码给你，不会向你要密码。登录后，如果你已经把域名放到这个 Cloudflare 账号上，就绑一个主机名，例如 `ops.example.com`。Cloudflare **不会**给命名隧道一个可直接打开的默认域名：`*.cfargotunnel.com` 不能当网址用，`*.workers.dev` 是 Workers 的地址，也不是 Tunnel 默认域名。没有域名时，继续用临时链接，或先把域名加入 Cloudflare。

细节见 [远程访问](docs/user/remote-access.md)。

## 通过 Agent 使用

装好之后，直接对 Agent 说你想做的事。例如：

**监控**
- 「现在 CPU、内存和磁盘怎么样？」
- 「看看过去一小时的 CPU 和内存曲线。」

**进程**
- 「哪些进程最占内存？」
- 「看看 PID 1234 是什么进程。」

**文件**
- 「列出家目录里的文件。」
- 「预览一下 notes/todo.md。」
- 「找出最近改过的文件。」

**审阅包**
- 「把这个目录做成一个 24 小时有效的分享链接。」
- 「用刚才那个公网地址生成审阅链接，发给我。」
- 「撤销刚才那个审阅链接。」

**Bot 管理**
- 「列出这台机器上登记的 Bot。」
- 「看看 worker-a 最近的日志。」

**排障**
- 「跑一下 doctor，看这台机器缺什么。」
- 「服务好像停了，帮我检查并重新拉起来。」

**手机远程访问**
- 「我想用手机打开面板。」
- 「先给我一个临时链接，不用注册 Cloudflare。」
- 「我已经有 Cloudflare 域名，帮我绑一个固定地址。」
- 「打开那个链接，确认能看到登录页。」

## 更想用网页控制台？

本机浏览器打开 `http://127.0.0.1:9876`。若已经做好远程访问，打开 Agent 给你的 `https://` 链接。登录 token 在 `$HOME/.config/bot-vm-ops/token`（权限 0600）。只使用路径，不要把 token 发到聊天或日志里。

登录后可以看总览监控、翻文件、管理审阅包。把审阅链接发给别人之前，确认对方能打开同一个公网源站。

## 手动安装

习惯自己敲命令时，用 npm、GitHub Release 安装器或源码构建。步骤见 [安装说明](docs/user/install.md)。安装只放下程序；启动可用 `bot-vm-ops server start --file-root "$HOME"`。

## 在 Grok Bot 里运行

只有当你的环境把项目放在 `/workspace/bot-vm-ops` 时才需要这一节。普通 Linux 主机请用上面的 Agent Prompt。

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
| [安装](docs/user/install.md) | Agent Prompt、npm、Release 安装器、源码 |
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
