# 常见问题

CLI 帮助和错误信息目前是英文。

## `doctor` 退出码是 1

`doctor` 在任一项不是 `available` 时退出 1。常见原因：

- 找不到 systemd 用户或系统 socket。没有 systemd 仍可运行 `serve` 或 `server start`。
- 默认端口 `127.0.0.1:9876` 已被占用。换 `--bind`，或先停掉占用端口的进程。
- 配置 / 数据 / 状态目录权限过宽，或不存在且无法按默认规则创建。

看 JSON 里每一项的 `status`、`evidence` 和 `recommendation`。

## 端口已被占用

```text
cannot bind local service port
```

或 doctor 报告端口 unavailable。换端口：

```sh
bot-vm-ops server start --bind 127.0.0.1:9988 --file-root "$HOME"
bot-vm-ops --server http://127.0.0.1:9988 health --json
```

浏览器也要打开对应端口。

## `history database is already used by another service`

同一个历史库同时只能有一个服务写入。即使换了端口，只要还是同一个 `HOME` 和默认数据目录，第二个 `serve` 也会失败。

先停掉已有实例：

```sh
bot-vm-ops server status
bot-vm-ops server stop
```

或找出仍在运行的 `bot-vm-ops serve`。不要对同一数据目录启动两个实例。

## 忘记 token 在哪

默认：`$HOME/.config/bot-vm-ops/token`。

若启动时用了 `--token-file` 或 `--config-dir`，token 在你指定的位置。程序不会把 token 打印到日志。文件丢失后，停服并移走旧文件，再启动会生成新 token；旧会话全部失效。

## 登录被锁定

同一来源 15 分钟内失败 5 次后，再登录会得到 429，并需等待约 15 分钟。确认 token 后再试。

## `roots add` 时出现历史库占用警告

`roots` 不需要 token，服务没启动也可以列出、追加和删除授权根。服务正在运行时，审计可能写不进已被占用的历史库，于是出现：

```text
warning: cannot open history for roots audit: history database is already used by another service
```

授权本身已经保存。这不是第二个服务启动失败。

## 审阅包链接打不开

- 确认链接未过期、未被撤销。
- 确认链接源站是对方能访问的地址。优先级是 `--public-base`，然后 `BOT_REVIEW_PUBLIC_BASE`，然后 `--web-origin`。都未设置时，链接使用申请预览时的请求 Host；没有可用 Host 时只给出相对路径。
- 外网访问需要隧道或反向代理，并且 `serve --web-origin` 与浏览器 Origin 一致。
- 单文件超过 512 MiB 时无法预览。
- 本机可把链接主机换成 `http://127.0.0.1:9876` 再试。

## 打开网站根路径看到 302

若前面有 Cloudflare Access，未登录时根路径 302 到 Access 登录页是预期行为。先完成 Access 登录，再输入 Bot VM Ops token。

## 第二个实例或数据库迁移失败

启动失败时先看 `bot-vm-ops server log` 或前台 `serve` 的 stderr。停服后再备份或移动 `history.sqlite`，并同时考虑 `-wal` / `-shm` 文件。

## 已发布版本和文档不一致

请安装 **latest**。若 latest 仍是较旧版本，其中可能没有审阅包等当前文档描述的功能。以你实际安装的 `bot-vm-ops --version` 为准。

## 独立二进制不能 `update`

```text
use the npm-installed bot-vm-ops launcher for updates; standalone installations must run the new release's install.sh
```

Release 安装的程序请重新运行新版本的 `install.sh`。

## 文件操作被拒绝

路径必须落在授权根内。软链接、保留目录（如 `.git`、`node_modules`）和服务自己的凭据文件不能通过文件管理访问。只读根不能写入。
