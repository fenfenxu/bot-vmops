# Grok box 自动发现适配器

实现依据是本机观察到的 Grok box 目录和进程现象，并非平台公开契约。发现只注册整台 box，不把每个 agent 注册成独立 Bot。

## 事实来源和适用范围

### 官方事实

当前研究材料没有提供 Grok 官方文档、接口规范或持久身份保证。下面的目录、进程和权限现象不能写成官方保证。实现没有使用平台凭据，也不请求 sudo。

### 调研记录中的实机观察

| 观察 | 本次如何使用 |
| --- | --- |
| hostname 使用 `grok-bot-vm-` 前缀 | 使用该前缀识别 box |
| `/home/box/agent-data/agents/` 有 35 个 UUID 子目录 | 只作 box 佐证和有界计数，不读取 `profile.json`、数据库或附件 |
| 存在多个 `/exec-daemon/node /exec-daemon/index.js serve` | 只检查参数前三项的精确前缀，不把实例或 PID 当成 Bot |
| 大量进程都叫 `node` 或 `bash`，没有 systemd | 不使用进程名或 systemd unit 匹配 |
| agent 侧 cgroup 为 `/agent`，PID 1 的路径有 pod 后缀 | 本卡不设置 cgroup 匹配，也不采集 box 资源 |
| 工作目录为 `/workspace`，平台日志多在 `/tmp/sand-*.log` | 单独核对工作目录授权，不读取日志 |

调研时的 35 个 agent、187 个 `node`、免密 sudo 和目录可见性只描述那台机器的那次观察，不能推广到其他 box。

### 项目推断与实现策略

- 将一台 box 映射成一个 `BotDefinition`，不区分当前对话的 agent。
- 将匹配 hostname 的后缀变成 ID，例如 `grok-box-test`。ID 不包含 PID、端口、启动 ID、当前 agent 或 agent 数量。
- 相同 hostname 下重新发现会生成相同 ID。已有同 ID 的定义优先，自动发现不覆盖它，也不重复注册。
- hostname 缺失或不匹配时，目录和 exec-daemon 只能证明环境相似，不能提供稳定 box 身份。此时返回 `unavailable`，不猜测一个 ID。
- Unix 可读权限不等于文件操作授权。`/tmp` 在 `/workspace` 之外，不能由 `--file-root /workspace` 推出日志可读。

### 待实测

- hostname 后缀在 box 冷启动、重建和镜像更新后是否保留。
- `/agent` cgroup 前缀是否跨上述操作保持不变。
- 实际服务进程可否读取 OS hostname、`/etc/hostname`、`/proc` 和授权 agents 目录。
- 平台是否有机外集中日志，以及具体授权方式。

macOS 上的临时目录和模拟 `/proc` 只证明解析、授权边界、合并与降级行为。它们不提供 Linux 内核、真实 Grok box 或跨重建身份稳定性的证据，现场验收由 E01 补充。

## 启动和授权

`serve` 先校验并加载可选的 `bots.json`。文件服务初始化后，在阻塞工作线程执行 `discover_local_and_register`，再把合并后的同一份 registry 传给 Bot API 和 collector。发现只在启动时执行，不写回 `bots.json`，也不提供热加载或写 API。

Linux 启动探针读取 OS hostname，必要时读取固定的 `/etc/hostname`。固定 `/proc` 探针沿用本机监控的系统元数据范围。它们不递归扫描用户目录。agents 探针只通过现有 `FileService` 授权检查，不因为 `/home/box` 在操作系统层面可读就自动打开它。

默认工作目录候选为 `/workspace`，必须位于 `--file-root` 内且能经 `FileService` 打开。`BotDefinition.working_dir` 保存相对路径；当文件根为 `/workspace` 时保存空字符串，当文件根为 `/` 时保存 `workspace`。没有启用文件服务、授权根不包含 `/workspace`、目录不可用或有软链接时，自动注册降级，人工定义保持不变。

使用 `--file-root /workspace` 时，可以仅凭匹配 hostname 注册 box，agents 计数标 `unavailable`。B11 不要求扩大文件根到 `/home/box` 或 `/`。确有目录授权时，才将 `/home/box/agent-data/agents` 转成相对路径交给文件服务。

非 Linux 平台不运行真实主机探针，返回 `unavailable`。fixture 可显式传入临时目录能力，不提供生产环境的任意探针路径参数或环境变量。

## 探测顺序和边界

1. 匹配 OS hostname，失败后检查 `/etc/hostname`。只接受最长 63 字节的单个主机名标签，后缀必须是非空的字母、数字或连字符，首尾不能是连字符。大小写归一化；文件读取最多 253 字节，拒绝软链接和特殊文件。
2. 在已授权 agents 目录中检查 UUID 子目录。沿用 `FileService.list` 的 2,000 条扫描上限，不递归，不跟随软链接，不读取 agent 配置。截断时计数是下界；无法读取时计数为 `None`，不会伪造为零。
3. 在已授权的 `/proc` 中最多检查 512 个目录条目。每个数字 PID 子目录用不跟随软链接的方式打开，最多读取 1,024 字节 cmdline。只接受前三项为 `/exec-daemon/node`、`/exec-daemon/index.js`、`serve` 的 NUL 分隔参数。超长、不可读或路径替换导致读取失败时降级。原始参数、端口和 PID 不保存到结果。

这三个信号按上述顺序保存在 `GrokDiscovery.evidence`，分别给出 `available` / `unavailable`、原因及截断标记。启动 stderr 记录结果和证据，不向 stdout 输出发现日志。弱佐证成功不表示某个 PID 已归属 box。

| 场景 | 自动发现结果 |
| --- | --- |
| hostname 匹配，工作目录已授权，其他探针完整 | 注册一个 box，并报告 agents 计数及 exec-daemon 佐证 |
| hostname 匹配，agents 或 `/proc` 无授权、不可读或缺失 | 仍注册 box，缺失的佐证标 `unavailable` |
| OS hostname 不匹配，但 `/etc/hostname` 匹配 | 使用文件中的主机名识别 box |
| 两个 hostname 来源均缺失或不匹配 | 不注册，即使目录或进程佐证成功也返回 `unavailable` |
| 所有信号缺失 | 不注册，不尝试其他用户目录、日志、环境凭据或全盘搜索 |
| 已存在同 ID 定义 | 保留人工配置，自动注册报告 `unavailable` 和未覆盖原因 |
| registry 已满或工作目录未授权 | 自动注册报告 `unavailable`；服务继续使用原 registry |

## 能力声明

| 字段 | B11/B12 状态与含义 |
| --- | --- |
| `process_discovery` | `supported`，box 条目表示支持发现并注册 box；agent 条目表示支持 DISPLAY 环境匹配 |
| `resource_usage` | box 条目 `unsupported`；agent 条目 `supported`，通过进程集合求和提供 RSS/CPU |
| `logs` | `unsupported`，`/tmp` 平台日志需要单独明确授权 |
| `diagnostics` | `unsupported`，尚无 Grok 专用诊断实现 |

自动 box 定义的 `match_conditions` 为空，`log_root` 为 `None`。既有 collector 因无匹配条件而返回进程关联 `unavailable`，不会把所有 `node`、所有 agent 或 `/agent` 当成当前 Bot。B13 处理日志授权。

## Per-agent 发现（B12，opt-in）

每个 agent 的所有进程都携带 `DISPLAY=:N` 环境变量（N 为其虚拟桌面号），进程名（Xvfb、x11vnc、node、bash、Chrome…）跨桌面重复且不在同一进程树下，cgroup 也不区分 agent。因此 B12 使用**环境变量精确匹配**而非进程名匹配：

- `BotMatchConditions.env` 新增可选映射，例如 `{"env":{"DISPLAY":":12"}}`。最多 8 个键，键/值有界且校验。
- collector 仅在至少一个 Bot 配置 env 匹配时，才在 Linux 进程刷新后按 PID+启动时间读取 `/proc/<pid>/environ`（上限 64 KiB），只提取 registry 中配置过的键，其余内容立即丢弃；权限错误或进程退出记为无匹配，不报错。
- env 匹配的 Bot 属于**进程集合**：所有匹配的进程都属于该 Bot，`root` 为 `None`，RSS 与 CPU 按成员求和；同一 PID 被两个 Bot 认领是 `multiple_bots_for_process` 冲突。样本新增 `process_count`。
- 该集合没有单一代次，`generation` 为 `None`；成员重启通过 `process_count` 变化体现，不触发 `ProcessRestarted` 事件。

### 启动参数

per-agent 发现默认关闭，需要同时显式提供两个参数（仅 Linux 生效）：

```text
bot-vm-ops serve \
  --grok-agent-root /home/box/agent-data/agents \
  --grok-window-assignments /home/box/.sand-window-assignments.json
```

- `--grok-agent-root`：列出其中 UUID 子目录，读取每个 `profile.json` 的 `name` 字段（上限 16 KiB，不解析其他字段）。
- `--grok-window-assignments`：只解析 `assignments` 对象（agent UUID → `window`），得到 `DISPLAY=:N` 匹配值。文件中的 `tokens` 段在解析时被丢弃，**绝不记录、存储或输出**。
- 每个 agent 注册 `grok-agent-<uuid>`，名称为 `"<profile name> (win N)"`（缺失 profile 或窗口时降级为 UUID 名称、无匹配条件）。最多注册 64 个 agent；手工 `bots.json` 中的同 ID 定义优先，自动条目不写回配置文件。
- box 级 `grok-box-*` 条目保留不变。发现只在启动时执行一次，新增 agent 需要重启 `serve`。

macOS 上的临时目录 fixture 只证明解析、合并与降级行为；Linux `/proc/<pid>/environ` 读取、真实 Grok box 的端到端归属由现场验收补充。

## 只读管理卡片

发现仍只在 `serve` 启动时注册，上限仍是 64 个 agent。名称、简介、头像、分组、置顶、隐藏、会话活跃度、磁盘和例程在列表与详情请求时读取，缓存约 15 秒（磁盘 60 秒，且 30 秒内不重复全量扫描）。这些字段缺失或未授权时为 unavailable，不写成 0，也不让列表失败。

| 信息 | 来源 | 不会返回 |
| --- | --- | --- |
| 身份卡片 | `agents/<uuid>/profile.json`、`avatar.png`/`avatar.jpg`、每个 bot 的 `settings.json` | 长简介超过 160 字的后半段 |
| 分组与置顶 | agent 根目录的父目录里的 `settings.json` | `machineId` 等其余字段 |
| 会话活跃度 | 同一父目录的 `search-index.db`，只聚合 `messages` 的 `max(timestamp_ms)` 与 user/assistant 计数 | `body` 或任何消息正文 |
| 磁盘 | 有界遍历 `agents/<uuid>` 的文件大小；可选 `/cursor/stores` 下该 bot 的目录 | 附件内容 |
| 例程 | `automations/*/automation.json` 与 `runs.json` 的名称、cron、开关、上次运行和最近状态；可选 `store.db` 的 `automation_completion_inbox` 计数 | prompt、运行输出 |
| 桌面在线 | 现有 DISPLAY 进程采样里的 Xvfb、x11vnc、exec-daemon | 不新开数据源 |

账号级只读白名单只有 `settings.json` 和 `search-index.db`。它们必须是 agent 根的父目录下的普通文件，软链接不授予。`box-secrets.json`、`host-secrets.json`、`gateway.json`、`teach-queue-key.json`、`chrome-cookie-*` 不在白名单里。头像走已登录的 `GET /api/bots/{id}/avatar`，不把 agent-data 加成文件管理器根。

`DISPLAY=:1` 是 box 主桌面。发现不会把它写进用户 agent 的匹配条件；进程关联也会拒绝把 `:1` 的 RSS 算给任何已注册 Bot。列表单独给出「box 主桌面」。窗口分配文件里的 `tokens` 仍然在解析时丢弃。

本地例程响应固定带 `completeness=disk_may_be_incomplete`。磁盘上没有例程，只说明本地文件里没有，不说明 App 里没有。

## 专项证据

`tests/grok_adapter.rs` 使用临时目录和模拟进程参数，覆盖完整 box、hostname 单信号、缺失或受限环境、稳定 ID、软链接与越界、探针上限、人工配置保留和 registry 容量。临时 `serve` 测试验证发现失败后服务继续启动、API 保留人工定义，以及服务重启不修改 `bots.json`。

运行 `sh scripts/cargo.sh test --offline --locked --test grok_adapter`。退出非零、测试汇总为零或有失败用例均不能作为通过证据。实际命令、结果和平台限制写入验证报告；公共应用验收使用 `make verify-app`。
