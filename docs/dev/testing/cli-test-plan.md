# CLI 测试计划

本文列出 `bot-vm-ops` 0.3.8 命令行的可观察契约，以及本轮自动化覆盖。命令定义在 [src/cli.rs](../../../src/cli.rs)，退出码和输出在 [src/main.rs](../../../src/main.rs)。测试跑编译出来的二进制，使用临时目录、临时 `--token-file` / `--config-dir` / `--data-dir` / `--file-root` 和 `127.0.0.1:0`。不使用端口 9876，不读写 `/workspace/bot-vm-ops/data`，不操作真实 Bot。

## 退出码和输出

| 退出码 | 含义 |
| --- | --- |
| 0 | 成功 |
| 1 | 运行错误（业务校验、连接失败、文件拒绝等） |
| 2 | clap 参数解析错误（未知命令、缺必填、非法取值） |
| 3 | HTTP 401，凭据被拒绝 |
| 4 | HTTP 503，服务预热、文件管理未启用或其他不可用 |

`--json` 时成功结果只写 stdout，形如 `{"schema_version":1,"data":...}`。失败时 stdout 为空，stderr 一行 `{"schema_version":1,"error":{"code":"...","message":"..."}}`。人不加 `--json` 时，成功输出是文本或 data 的 pretty JSON；失败以 `error: ` 开头写 stderr。clap 错误始终是英文帮助格式，即使带了 `--json`。

全局参数：`--server`（默认 `http://127.0.0.1:9876`）、`--config-dir`、`--token-file`、`--json`、`-h/--help`。`--version` 只挂在根命令上。除 `update` 以外，子命令再写 `--version` 时 clap 报 `unexpected argument '--version'`，退出码 2，并打印该子命令的 Usage。`update --version` 是安装指定版本的选项，缺值时退出码 2，提示需要 `<VERSION>`。这是当前契约，不是本套件要改的产品行为。

客户端只接受数字回环 `http` URL，拒绝主机名、HTTPS、用户信息、路径、查询和片段。凭据不走代理、不跟随重定向。

## 命令清单

| 命令 | 参数 | 成功时看到什么 | 常见失败 |
| --- | --- | --- | --- |
| `serve` | `--bind`（默认 `127.0.0.1:9876`）、`--web-origin`、`--file-root`、`--data-dir`、`--log-dir`、`--history-db`、`--history-retention-days` 1–365、`--sample-interval-ms`、`--process-interval-ms`、`--disk-interval-ms`、`--max-cached-processes`、`--grok-agent-root`、`--grok-window-assignments`、`--worker-threads` 1–8、`--max-stream-connections` 1–256、`--no-grok-discovery` | stderr 出现 `listening on http://…`；在该地址上 `health` 最终为 ready | 非回环 bind、采样间隔、缓存上限、非法 Origin：退出码 1，且失败发生在创建 token 之前。越界数值：退出码 2 |
| `server start` | 与 `serve` 相同 | JSON/文本含 `status`、`pid` | 非 Linux 拒绝启动（无 pidfd）。本套件不重复启动，见既有测试 |
| `server stop` | 无 | `status=stopped` | 非 Linux 退出码 1 |
| `server restart` | 无 | 用已保存的 serve 参数拉起 | 没有保存的配置：退出码 1，`no saved service configuration` |
| `server status` | 无 | `status` 为 `stopped` 或 `running` | 不创建运行目录。既有测试覆盖 |
| `server log`，别名 `logs` | `--lines` 1–1000（默认 100）、`--follow` | `data.text`；没有日志文件时为空字符串 | `--lines` 越界退出码 2。`--follow` 会一直阻塞，自动化不启动跟随 |
| `doctor` | 无 | 文本或 `schema_version` + 检查列表 | 有 unavailable 检查时退出码 1。行为测试在 `tests/doctor.rs` |
| `mcp` | 无 | 无成功路径 | 退出码 1，说明子命令已禁用，不产生协议输出 |
| `health` | 无 | 文本 `ready (v0.3.8)`；JSON 含 `status`、`version`、`sampled_at_unix_ms` | 连不上：退出码 1，`cannot reach service`。未就绪：退出码 4 |
| `update` | `--check`、`--version <版本>` | 本二进制没有成功安装路径 | 退出码 1，提示使用 npm 安装器。不会连接本机服务 |
| `system current` | 无 | 文本含 `CPU:`、`Memory:`；JSON 含 `schema_version`、`memory_total_bytes`、`platform`、`scope=visible_os` | 缺 token：退出码 1。错 token：退出码 3，`unauthorized`。服务不在：退出码 1 |
| `processes list` | `--sort` memory\|cpu\|pid、`--limit` 1–500、`--offset` 0–100000、`--name` | JSON 含 `processes`、`matched_count`、`sort`；文本有 PID 表头 | 非法 sort/limit/offset：退出码 2。`--name` 超过 128 字节：退出码 1 |
| `processes show <pid>` | pid ≥ 1 | JSON 含 `process.pid`、`process.name`、`threads.status` | 不在缓存：退出码 1，`process_not_found`。pid 0 或非数字：退出码 2 |
| `bots list` | `--page`、`--per-page` | JSON 列表 | 既有 `tests/cli_bots.rs` |
| `bots show <bot_id>` | Bot ID | JSON 定义 | 缺 ID：退出码 2。业务错误见既有测试 |
| `bots logs <bot_id>` | `--path` 必填，`--tail-lines`、`--max-bytes`、`--since-unix-ms`、`--until-unix-ms` | 有界日志 JSON | 缺 `--path`：退出码 2 |
| `bots diagnose <bot_id>` | `--from`、`--to` 必填，`--limit` | 诊断 JSON | 缺时间窗：退出码 2 |
| `files list [path]` | 相对路径，默认空 | JSON 含 `entries`、`root_id`、`path` | 未配置文件根：退出码 4，`files_disabled` |
| `files read <path>` | 相对路径 | `data.content`、`data.revision` | `..`、绝对路径、反斜杠：退出码 1，`invalid_path`。软链接和硬链接不可读。mode 000（非 root）为 `file_permission_denied` |
| `files mkdir <path>` | 相对路径 | `success` | 只读根：退出码 1，`read_only`，目录不被创建 |
| `files move <path> <destination>` | `--confirm` 才执行 | 不带 `--confirm` 时 `preview=true` 且不移动 | 目标逃出根目录：退出码 1，源文件仍在 |
| `files delete <path>` | `--confirm` 才删除 | 不带 `--confirm` 时 `preview=true` 且文件还在 | 既有 `tests/cli.rs` 覆盖确认后的删除 |
| `files upload <source> <path>` | 本地源文件，根内目标 | `success` | 只读根拒绝，目标文件不出现 |
| `files download <path> <output>` | 根内路径，本地新文件 | 字节数和输出路径 | 输出已存在则失败。既有测试覆盖 |
| `files write <path> <source>` | `--revision` 必填，`--confirm` 才写入 | 写入后内容变化 | 没有 `--confirm`：退出码 1，磁盘内容不变。缺 `--revision`：退出码 2 |
| `history query` | `--from`、`--to` 必填；`--limit` 1–2000；`--object` system\|network\|disk\|process；`--resolution`；`--device-id`；`--pid` 与 `--start-time-unix-seconds` 成对 | `schema_version=1`，`data.points` | 时间颠倒、pid 不成对、非法 device id：退出码 1，且不发起请求。成功路径和错 token 见 `tests/cli.rs` |
| `audit query` | `--from`、`--to` 必填；`--limit` 1–200；`--cursor` ≥ 1；`--operation` mkdir\|delete\|move\|upload\|edit；`--outcome` attempt\|allowed\|failure\|denied\|success | JSON 含 `from_unix_ms`、`to_unix_ms`、`limit`、`items`。条目有 `operation`、`outcome`、`actor`，不含文件正文 | 非法过滤：退出码 1，不发起请求。错 token：退出码 3 |
| `roots list` | 无 | 空文档时文本 `No authorized roots configured.`；JSON `data.roots` | 只读写 `--config-dir` 下的 `roots.json` |
| `roots add <path>` | `--mode` ro\|rw（默认 ro）、`--purpose` files\|grok-agents（默认 files）、`--label` | JSON 含 `id`、`mode`、`added_by=cli`；文件权限 0600 | 相对路径、软链接、`/etc`、不存在的路径、普通文件、带 `.` 的非规范路径：退出码 1。重复添加：退出码 1，`duplicate`。服务没在跑时 stderr 可以有 `warning:`，退出码仍为 0 |
| `roots remove <id>` | 根 ID | `data.roots` 不再包含该项 | 未知 ID：退出码 1，`root not found` |

审阅包没有 CLI 子命令。页面和 HTTP 在 `tests/review_api.rs`，不在本计划的命令清单里。

## 风险

- 默认 `--server` 和默认 XDG 目录会碰到正在运行的服务或用户数据。测试必须改 `HOME` / `XDG_*`，并显式传入临时 `--server`、`--config-dir`、`--token-file`。
- `server start` 会按 PID 和启动时间发信号。本套件不调用 start/stop/restart 的成功路径，避免误伤进程。无配置的 `restart` 在发信号前就失败。
- 文件命令把路径交给已打开的目录能力。`..`、绝对路径、软链接目录和硬链接必须在读到外部字节之前失败。测试用只存在于临时目录里的标记字符串证明没有读出去。
- 只读根是产品权限，不依赖 Unix mode。mode 000 只在测试用户不是 root 时有意义，因为 root 忽略权限位。
- `--follow`、真实 npm 升级、Grok 发现目录和真实 Bot 注册表都会走出临时环境。本套件不碰它们。
- 历史和审计的过滤在发 HTTP 之前校验。这类失败即使用了关闭的端口，也不应出现连接错误。

## 覆盖矩阵

| 命令 | 用例 | 自动化 | 位置 |
| --- | --- | --- | --- |
| 全部子命令 | `--help` 退出码 0，stdout 含 Usage 和关键参数 | 是 | `tests/cli_surface.rs` |
| 根命令 | `--version` 打印 `bot-vm-ops 0.3.8` | 是 | `tests/cli_surface.rs` |
| 除 `update` 外的子命令 | `--version` 退出码 2，stderr 含 unexpected argument 和 Usage。`update --version` 缺值同样退出码 2 | 是，记录当前契约 | `tests/cli_surface.rs` |
| 全部命令组 | 未知子命令、缺必填、非法取值，退出码 2，stderr 有 error 或 unrecognized | 是 | `tests/cli_surface.rs` |
| `serve` | 公网 bind、过短采样、非法 Origin、缓存 0；失败且不创建 token | 是 | `tests/cli_offline.rs` |
| `serve` | 成功监听、预热、SIGTERM | 是，既有 | `tests/cli.rs`、`tests/runtime_threads.rs` |
| `server start/stop/status/log` 生命周期 | 是，既有，Linux | `tests/server_commands.rs` |
| `server restart` | 没有保存的配置 | 是 | `tests/cli_offline.rs` |
| `server logs` | 别名帮助；停止状态下 `data.text=""` 且不创建日志文件 | 是 | `tests/cli_surface.rs`、`tests/cli_offline.rs` |
| `server log --follow` | 阻塞跟随 | 否。会挂住测试进程；非跟随路径已覆盖 |
| `doctor` | JSON、权限、不创建 XDG、不读凭据 | 是，既有 | `tests/doctor.rs`。本套件只检查帮助 |
| `mcp` | 禁用，人读和 JSON | 是 | `tests/cli_offline.rs`。协议边界在 `tests/mcp_process.rs` |
| `health` | ready 的文本和 JSON；服务关闭 | 是 | `tests/cli_session.rs`、`tests/cli_offline.rs` |
| `update` | 独立二进制拒绝安装，人读和 JSON | 是 | `tests/cli_offline.rs`，`--check --json` 亦见 `tests/cli.rs` |
| `update` 真实 npm 升级 | 否。会改安装前缀，不属于隔离 CLI 测试 |
| `system current` | JSON 形状、人读文本；缺 token；服务关闭 | 是 | `tests/cli_session.rs`、`tests/cli_offline.rs`。错 token 的系统查询见 `tests/cli.rs` |
| `processes list/show` | 自己启动的 `sleep` 副本出现在 `--name` 和 `show` 里；退出后 `process_not_found`；空过滤；超长名称 | 是 | `tests/cli_session.rs` |
| `bots *` | 列表、详情、日志、诊断、错误码、stdout 不含凭据 | 是，既有，不重复 | `tests/cli_bots.rs`。本套件覆盖帮助和缺参 |
| `files` | 上传、读写、确认后删除 | 是，既有 | `tests/cli.rs` |
| `files` | 未启用文件根；路径逃逸；软链接文件和目录；硬链接；非 root 的 mode 000；无 `--confirm` 的写入不改字节；预览删除不删文件 | 是 | `tests/cli_session.rs` |
| `history query` | 与 HTTP JSON 一致、上限、非法对象、错 token | 是，既有 | `tests/cli.rs` |
| `history query` | 时间颠倒、pid 不成对、非法 device id，且不连接 | 是 | `tests/cli_offline.rs` |
| `audit query` | 稳定 JSON、条目不含正文；非法 operation/outcome；错 token；服务关闭 | 是 | `tests/cli_session.rs`、`tests/cli_offline.rs` |
| `roots` | 空列表、添加、重复、软链接、系统目录、非规范路径、删除、未知 ID、0600。当前必须先有可读 token 文件，见下方缺陷 | 是，除无 token 的期望行为 | `tests/cli_offline.rs` |
| 只读 `roots` + 运行中的 `serve` | `list`/`read` 成功，`mkdir`/`upload` 为 `read_only` 且磁盘不变 | 是 | `tests/cli_session.rs` |
| 坏 URL | example.com、localhost、https、带路径、带用户信息 | 是 | `tests/cli_offline.rs` |
| 错 token / 服务关闭 | 审计查询 401；health、system、processes、audit 连接失败 | 是 | `tests/cli_session.rs`、`tests/cli_offline.rs` |
| 审阅包 | 无 CLI | 否。没有子命令可测 |
| Grok 发现 | 真实 agent 目录 | 否。测试服务带 `--no-grok-discovery`，不读取真实分配文件 |

## 怎么跑

```sh
make test-cli
```

等价于：

```sh
sh scripts/cargo.sh test --offline --locked --test cli_surface --test cli_offline --test cli_session
```

`make verify-app` 里的 `cargo test` 也会编译并执行这些文件。CI 的 `.github/workflows/linux.yml` 在原生 x86_64 GitHub 托管 runner（`ubuntu-latest`）上于 `make verify-app` 之后再跑一次 `make test-cli`。aarch64 作业不跑这个目标。

## `roots` 与 token

`roots list`、`roots add`、`roots remove` 只读写本地配置，不构造带鉴权的 HTTP 客户端。配置目录里还没有 token 文件时，`roots list` 仍应退出 0 并打印 `No authorized roots configured.`。对应用例是 `roots_list_does_not_require_a_token_file`。

## 已知缺口

- `server log --follow` 不自动化。
- `server start` 的成功、幂等和重启复用配置只在 `tests/server_commands.rs`，并且只在 Linux 上跑。
- Bot 命令的成功和错误体不在本套件重复。
- `doctor` 的三态和权限只在 `tests/doctor.rs`。
- 不安装 npm 包，不升级真实安装。
- 不覆盖 WebSocket、浏览器、审阅包 HTTP，也不读取真实 Bot 或生产数据库。
- 子命令没有自己的 `--version`。若要每个子命令都打印版本，需要给 clap 打开 `propagate_version`，那是产品改动，本轮不做。
