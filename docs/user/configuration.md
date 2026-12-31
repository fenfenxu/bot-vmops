# 配置参考

未特别说明时，路径按当前用户的 XDG 目录解析，不依赖启动时的工作目录。

## 全局 CLI 参数

这些参数写在子命令前面或作为全局选项：

| 参数 | 默认 | 含义 |
| --- | --- | --- |
| `--server` | `http://127.0.0.1:9876` | CLI 连接的本机服务，必须是 HTTP 数字回环地址 |
| `--config-dir` | `$XDG_CONFIG_HOME/bot-vm-ops` 或 `$HOME/.config/bot-vm-ops` | 配置目录 |
| `--token-file` | 配置目录下的 `token` | 旧布局凭据路径，覆盖 `--config-dir` 的 token 位置 |
| `--json` | 关闭 | JSON 写 stdout，日志和错误写 stderr |

## `serve` / `server start` 参数

| 参数 | 默认 | 含义 |
| --- | --- | --- |
| `--bind` | `127.0.0.1:9876` | 监听地址，必须是回环 IP |
| `--web-origin` | 无 | 浏览器实际 Origin，用于隧道或反向代理 |
| `--public-base` | 无 | 审阅包分享链接的源站，覆盖 `--web-origin` |
| `--trusted-proxy` | 无 | 允许提供 `CF-Connecting-IP` 的对端地址，可重复，也可用逗号分隔 |
| `--file-root` | 无 | 文件管理根目录；省略则文件接口关闭 |
| `--data-dir` | `$XDG_DATA_HOME/bot-vm-ops` 或 `$HOME/.local/share/bot-vm-ops` | 数据目录，须已存在 |
| `--log-dir` | `$XDG_STATE_HOME/bot-vm-ops` 或 `$HOME/.local/state/bot-vm-ops` | 日志 / 状态目录，须已存在 |
| `--history-db` | 数据目录下的 `history.sqlite` | 历史库路径 |
| `--history-retention-days` | `30` | 历史保留天数，1–365 |
| `--sample-interval-ms` | `2000` | 系统采样间隔 |
| `--process-interval-ms` | `10000` | 进程采样间隔 |
| `--disk-interval-ms` | `10000` | 磁盘采样间隔 |
| `--max-cached-processes` | `4096` | 进程输出缓存上限 |
| `--worker-threads` | `1` | Tokio 工作线程，1–8；`1` 为 current-thread |
| `--max-stream-connections` | `32` | 实时 WebSocket 上限，1–256 |
| `--grok-agent-root` | 无 | 可选的按 agent 发现目录，需同时提供 `--grok-window-assignments`，仅 Linux |
| `--grok-window-assignments` | 无 | 可选的窗口分配文件，仅 Linux |
| `--no-grok-discovery` | 关闭 | 关闭内置的只读 Grok 发现授权 |

系统采样间隔不得低于采集库的 CPU 最小刷新间隔，且不超过 60 秒。进程和磁盘间隔不得低于系统间隔，且不超过 1 小时。进程缓存上限为 1–16384。

显式传入的 `--config-dir`、`--data-dir`、`--log-dir` 必须指向**已经存在**的目录。默认 XDG 目录会在需要时以 0700 创建。目录不能是软链接，也不能对组或其他用户可写。

只传 `--token-file`、不传 `--data-dir` / `--history-db` 时，历史库放在 token 文件旁边。

## `server log`

| 参数 | 默认 | 含义 |
| --- | --- | --- |
| `--lines` | `100` | 最近行数，1–1000 |
| `--follow` | 关闭 | 持续输出 |

## `roots add`

| 参数 | 默认 | 含义 |
| --- | --- | --- |
| `path` | 必填 | 绝对路径 |
| `--mode` | `ro` | `ro` 或 `rw` |
| `--purpose` | `files` | `files` 或 `grok-agents` |
| `--label` | 目录名 | 显示名称 |

最多 32 个根。根 ID 由路径生成，出现在 `roots list` 中。

## 环境变量

| 变量 | 作用 |
| --- | --- |
| `HOME` | 未设置 XDG 变量时的用户目录 |
| `XDG_CONFIG_HOME` | 配置根，必须是绝对路径 |
| `XDG_DATA_HOME` | 数据根，必须是绝对路径 |
| `XDG_STATE_HOME` | 状态 / 日志根，必须是绝对路径 |
| `XDG_RUNTIME_DIR` | `doctor` 探测 systemd 用户 socket 时使用 |
| `BOT_REVIEW_ROOT` | 可选。允许登记审阅包的根目录 |
| `BOT_REVIEW_PUBLIC_BASE` | 审阅链接使用的源站，只写 Origin，不带路径。未设置时依次回退到 `--web-origin`、请求 Host 或相对路径 |
| `BOT_TRUSTED_PROXY` | 额外的可信代理地址，逗号分隔，作用同 `--trusted-proxy` |

## 默认文件

在默认目录下：

| 文件 | 位置 |
| --- | --- |
| `token` | 配置目录 |
| `bots.json` | 配置目录，可选 |
| `roots.json` | 配置目录，由 `roots` 命令维护 |
| `history.sqlite` | 数据目录 |
| `review.sqlite` | 与历史库同一目录 |
| `server.json` / `server.log` | 日志 / 状态目录 |

token、数据库及其辅助文件权限为 0600。

## `bots.json`

UTF-8 JSON 对象，顶层字段为 `bots` 数组，最多 128 个 Bot，文件最多 1 MiB。文件缺失时使用空列表。JSON 无效、字段无效、ID 重复或出现未知字段时，`serve` 会在监听端口前退出。修改后需重启服务。

每项必须包含 `id`、`name`、`adapter_kind`、`working_dir` 和全部四项 `capabilities`。`match_conditions` 和 `log_root` 可省略。`working_dir` 与 `log_root` 相对于文件授权根；空路径表示该根自身。

`id` 为 1–64 字节，仅 ASCII 字母、数字、`-`、`_`。

`match_conditions` 可含 `process_name`、`systemd_unit`、`cgroup`、`env`（最多 8 个环境变量键）。

`capabilities` 的每一项为 `{ "status": "supported" }` 或 `{ "status": "unsupported", "reason": "..." }`。启用日志需要 `logs` 为 supported，并设置 `log_root` 和文件根。启用诊断需要 `diagnostics` 为 supported。

示例：

```json
{
  "bots": [
    {
      "id": "worker-a",
      "name": "Worker A",
      "adapter_kind": "generic",
      "working_dir": "bots/worker-a",
      "log_root": "bots/worker-a/logs",
      "match_conditions": { "process_name": "worker-a" },
      "capabilities": {
        "process_discovery": { "status": "supported" },
        "resource_usage": { "status": "supported" },
        "logs": { "status": "supported" },
        "diagnostics": { "status": "supported" }
      }
    }
  ]
}
```

Linux 上，服务还可能在内存中自动发现部分 Grok 环境中的 Bot，不会写回 `bots.json`。可用 `--no-grok-discovery` 关闭内置授权。

## `roots.json`

由 `bot-vm-ops roots add|remove|list` 维护，权限 0600。不要手改，除非你清楚校验规则。HTTP `GET /api/roots` 只读返回当前根，其中包括启动参数 `--file-root`（`added_by` 为 `startup`，且锁定）。`roots list` 只打印 `roots.json` 中的条目，不含启动根。启动根不能用 `roots remove` 删除。

字段包括 `id`、`path`、`label`、`mode`（`ro` / `rw`）、`purposes`（`files` / `grok-agents`）、`added_at_unix_ms`、`added_by`。

## 安装器参数

`scripts/install.sh` 以及 Release 中的 `install.sh`：

| 参数 | 含义 |
| --- | --- |
| `--version` | 精确版本 `X.Y.Z` |
| `--base-url` | HTTPS 发布根地址 |
| `--bin-dir` | 安装目录，默认 `$HOME/.local/bin` |
| `--asset-dir` | 离线使用已下载的文件和 `SHA256SUMS` |
| `--help` | 帮助 |

Release 里的脚本已填好版本和下载地址。源码中的脚本需要显式传入 `--version` 和 `--base-url`，或使用 `--asset-dir`。
