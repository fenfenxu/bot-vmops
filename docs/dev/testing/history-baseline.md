# 历史监控基础能力核对

核对日期：2026-10-16（Asia/Shanghai）。本基线固定为 H01 交付时工作树中的 Rust + Vue + SQLite 代码。当时 `HEAD` 为 `d307ad4121a25b208dc46d502508198fdddcb501`（分发功能提交），`src/history.rs` 尚未进入该提交；仓库有其他任务的未提交修改，本核对未改动它们。旧 Linux 产物不代表当前 SQLite 历史能力。

后续演进：H02 已实现 v1→v2 事务迁移、JSON 有效性约束、大库迁移临时余量与压实，以及真实 Rust 子进程中断回滚测试，专项证据位于 `.artifacts/task-loop/H02/`。当前 schema 和升级限制见[工程文档](../engineering.md)；下列 v1 描述和差距表保留为 H01 的规划基线。

H03 后续补齐服务层查询拒绝计数、存储错误传播、关闭时间预算、准入/关闭交错和阻塞日志回归，专项证据位于 `.artifacts/task-loop/H03/`；当前关闭与计数语义同样以工程文档为准。

H04 后续补齐四层实际查询的加权/峰值/null/稀疏窗口/幂等矩阵、24h/7d/30d 阈值两侧选层及公共服务乱序/回拨/重开证据，位于 `.artifacts/task-loop/H04/`。这些场景没有暴露需要修改生产聚合算法的反例；不替代 Linux 或长期资源验收。

## H01 基线时的实现

### Schema 与数据

- SQLite 由 `rusqlite` 持有在专用 `history-storage` 线程中。新库设置 `application_id=0x42564f50`、`user_version=1`；现有库必须匹配这两个标识，否则报 `unsupported history database schema`。这提供版本识别和未来版本拒绝，但当前只有 v1 初始化，没有版本迁移流程。
- v1 只有 `system_history` 表：`resolution_ms INTEGER`、`bucket_unix_ms INTEGER`、JSON `data TEXT`（最多 16 KiB），主键为 `(resolution_ms, bucket_unix_ms)`，`WITHOUT ROWID`。每个 JSON 桶包含样本区间、总样本数，以及 CPU、内存百分比/字节、Swap 百分比/字节和三个负载周期的均值、峰值、有效样本数。
- 采样来自 collector 的 `snapshot.system`。每 10 秒最多接收一个时间桶；同桶重复/回退样本被去重。不可用或非法指标保留为空摘要，零 Swap 总量对应 Swap 百分比 unavailable，而原始用量/总量仍可为 0。
- 默认数据路径为应用数据目录中的 `history.sqlite`；可用 `--history-db` 指定。只传旧式 `--token-file` 时沿用 token 同级数据库位置。数据库、WAL、SHM、journal 和锁文件会从文件管理器中保护。

实现入口：[`src/history.rs`](../../../src/history.rs)、[`src/collector/mod.rs`](../../../src/collector/mod.rs)、[`src/config.rs`](../../../src/config.rs)、[`src/main.rs`](../../../src/main.rs)。

### 写入、查询与聚合边界

| 项目 | 当前行为 |
| --- | --- |
| 写入线程/队列 | 一个 SQLite 专用线程；容量 64 的同步队列同时承载写入和查询。采集写入使用 `try_send`，队列满时丢样并增加 `dropped_samples`，不阻塞 collector。 |
| 查询并发/时限 | 最多 4 个并发查询；队列满返回 busy，等待响应最多 3 秒。SQLite 锁等待为 250 ms，SQL progress handler 预算 750 ms。API 将 busy 映射为 429、存储不可用映射为 503。 |
| 结果上限 | 单次输入 `limit` 为 1–2000，默认 1000；最多扫描 11,000 个源桶。响应包含选择的 `resolution_ms`、图表 `bucket_width_ms`、保留期、采样间隔、丢样数及数据点。 |
| 聚合层 | 10 秒、1 分钟、5 分钟、1 小时。每个新 10 秒桶在同一事务中向后三层累积；均值按有效样本数加权并保留峰值。查询按时间跨度选层，再按请求点数聚桶。 |
| 清理/存储界限 | 默认保留 30 天，配置范围 1–365 天。各层清理窗口分别不超过 1 天、7 天、30 天和总保留期；采样写入至少每分钟触发一次清理。页数上限 65,536（4 KiB 页约 256 MiB）、SQLite cache 约 2 MiB、WAL journal size limit 4 MiB、每 256 页自动 checkpoint；清理后执行 incremental vacuum 和 WAL truncate checkpoint。它们是代码配置界限，不是 Linux 资源实测结论。 |
| 停止/恢复 | 正常停止会等待 worker 结束，尽量写完已接收的队列样本并 checkpoint；重开数据库后按主键继续查询。 |

相关实现和现有单测见 [`src/history.rs`](../../../src/history.rs)；工程文档已有的行为说明见 [`docs/engineering.md`](../engineering.md) 的“历史存储验收”。

### API、CLI 与 UI

- API：受认证的 `GET /api/system/history?from=<unix-ms>&to=<unix-ms>&limit=<n>`。`from < to`，结束时间最多超前 1 分钟，范围最多 365 天，时间戳不可超过 SQLite 有符号整数范围，点数为 1–2000。未知查询字段会拒绝。成功响应使用通用 `schema_version: 1`。
- CLI：`bot-vm-ops history query --from ... --to ... [--limit ...] --json` 只连接现有服务并复用同一 API，不启动第二个 collector 或 SQLite writer。JSON 写 stdout，失败走错误输出和非零退出码。
- Web：完整“历史监控”页绘制 CPU、内存、Swap、1 分钟负载；概览页紧凑卡片只绘制 CPU/内存。提供 1/6/24 小时、7/30 天、自定义时间、手动刷新和非自定义范围的 10 秒自动刷新；显示均值/峰值、样本/图表点数、保留期、加载/错误/空数据和丢样状态。请求使用取消信号、序号保护和 5 秒超时；缺失指标画为空值/曲线断点。
- 现有 Web 没有磁盘、网络或进程历史，也没有设备/进程对象过滤和显式分辨率选择。

接口与组件入口：[`src/api.rs`](../../../src/api.rs)、[`src/cli.rs`](../../../src/cli.rs)、[`src/main.rs`](../../../src/main.rs)、[`web/src/HistoryPanel.vue`](../../../web/src/HistoryPanel.vue)、[`web/src/HistoryChart.vue`](../../../web/src/HistoryChart.vue)、[`web/src/history.ts`](../../../web/src/history.ts)。

## 证据与平台范围

| 范围 | 证据 | 可证明的内容与限制 |
| --- | --- | --- |
| 当前 Mac 本地定向 | `.artifacts/task-loop/H01/contract-test.log`、`lib-restart-contract.log`、`api-contract.log` | 当前工作树通过临时 SQLite 服务契约：v1 标识、CPU/内存/Swap/负载采样值、重复查询、停止/重开后查询；既有 worker 去重/重启单测和 API 参数/鉴权测试通过。新契约不启动网络监听，不访问用户目录。 |
| 当前 Mac 定向检查 | `.artifacts/task-loop/H01/format-check.log`、`clippy.log` | 新增测试文件单独 rustfmt 检查和 `cargo clippy --test history_contract -D warnings` 通过。 |
| Mac 历史验收报告 | `.artifacts/verify/20261015T114930Z-f50cc520/report.json`、`.artifacts/verify/20261015T114859Z-9f6f0d6a/report.json`、`.artifacts/browser/2026-10-15T11-53-03.866Z/report.json` | 2026-10-15 的 macOS 15.7.2 arm64 应用检查（Rust 1.99.0）及 Darwin release 构建通过；cargo test 日志含历史 worker、API、CLI 测试通过。分离的 Darwin 二进制 SHA 为 `eaa7fc505afea9711032d54ca58e923bec70a77b2c2f322845bfca090c34ed06`，浏览器报告使用同一 SHA，覆盖历史刷新/页面重载、范围筛选、自定义空范围、桌面与 390px 手机页面。只证明对应 Mac 构建/运行行为。 |
| 当前 Mac 真实 HTTP 服务重启与 CLI | `.artifacts/task-loop/H01/dispatcher-runtime-restart.log`、`dispatcher-cli-contract.log` | 调度者在允许 loopback 监听的授权环境中，使用临时 HOME/XDG/凭据及 `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0` 补跑：`sh scripts/cargo.sh test --offline --locked --test runtime_paths xdg_credentials_and_history_survive_a_change_in_install_working_directory -- --exact --nocapture` 与对应的 `--test cli history_cli_queries_the_services_persisted_samples_with_json_and_limits -- --exact --nocapture`，均 exit 0、各 1 passed。最初本会话的同两项运行仍分别 exit 101；其原始日志为 `.artifacts/task-loop/H01/runtime-paths-restart.log`、`cli-contract.log`，探针 `.artifacts/task-loop/H01/local-bind-probe.log` 记录 `cannot bind local service port: Operation not permitted (os error 1)`。初次失败原因是该执行环境的 loopback 限制，调度者补跑后当前 Mac HTTP/CLI 行为已有通过证据。 |
| 旧 Linux 原生 CI | `.artifacts/github/ci-main/verification-evidence-x86_64/verify/20261015T105821Z-395141ab/report.json`、`.artifacts/github/ci-main/verification-evidence-aarch64/verify/20261015T105816Z-06fceec4/report.json` | x86_64/aarch64 Linux runner 在 2026-10-15 10:58–11:00 UTC 的 verify pass 证明当时 checkout 的应用范围。报告没有当前 SQLite 历史功能的版本/二进制 SHA；当前 `HEAD` 本身不含 `src/history.rs`，该功能位于后加的未提交工作树，因此这些旧 Linux 通过不能作为本功能的 Linux 证据。 |
| 旧 Linux 交叉构建 | `.artifacts/files-linux-build-report.json`、`.artifacts/history-linux-build.log` | Oct 14 的 Mac 交叉构建报告输入快照为 `20cec6e9…`，且明确 `linux_runtime_verified: false`；它早于 SQLite 历史功能，不能证明当前产物包含历史。当前 SQLite 尝试因缺少 `x86_64-unknown-linux-musl` C 编译器失败，日志不是通过报告。 |
| 原生 Linux 历史专项 | 无 | 没有当前 SQLite 历史功能在 Linux x86_64 或 aarch64 的原生运行、重启查询或资源长测证据。 |

当前代码位于未提交工作树；上述历史报告不等同于对当前混合工作树运行的公共验收。`SKIP`、旧 commit 的构建或 Mac 结果均不替代原生 Linux 证据。

## H02–H09 后续卡差距与建议

区分“已有实现”“已有实现但缺专项证据”和“缺失能力”。调度者已依据本基线更新 H02–H09 卡片并完成 render/validate；具体变更记录为 `.artifacts/task-loop/H01/catalog-adjustments.json`。

| 卡片 | 当前实际状态 | 建议调整重点 |
| --- | --- | --- |
| H02 schema 迁移 | **部分已有实现**：v1 `application_id/user_version` 初始化、重复打开现有 v1、拒绝其他版本；**缺失能力**：无版本迁移/回滚流程，尚无旧版本升级、迁移失败及中断测试。 | 将 v1 作为迁移起点；明确首个目标 schema 版本和实际需迁移字段。用临时 v1 库测试升级保留数据、失败事务回滚、重复打开、未来版本拒绝。不要重写现有标识初始化。 |
| H03 队列背压与故障 | **已有实现**：64 项共享有界队列、collector 非阻塞丢样计数、最多 4 个并发查询、查询等待 3 秒、worker 停止时排空已接收样本；已有队列满/查询槽测试。**缺专项证据/可观察缺口**：未注入磁盘写错、worker 异常和慢存储；查询拒绝无独立计数，停止时间上限没有行为证明。 | 保留单 writer 和现有容量；补可控 SQLite 故障/慢操作/退出行为测试。若 AC1 需要查询拒绝计数，先定义并复用现有服务状态的计数接口，避免重做队列。明确 worker 写入失败恢复后的可查询语义。 |
| H04 分层聚合 | **已有实现**：四层桶、事务内聚合、按有效样本数加权、峰值/样本数/缺失保留，当前测试覆盖不等权样本、峰值、null 和点数上限。**缺专项验证**：非顺序时间、跨桶/跨日首尾边界和稀疏窗口的查询无重复测试。 | 以已有聚合逻辑为基线，优先补固定时钟边界与乱序/重复输入契约；只有反例证明结果不正确时再改算法。不要重新开发 SQLite 分层聚合。 |
| H05 保留与磁盘/WAL | **已有实现**：1–365 天配置、默认 30 天、各层清理上限、缩短保留期回归、页数/WAL 参数、incremental vacuum 与 checkpoint。**缺能力/证据**：过期行目前一事务全量删除，非分批；慢盘/只读/写满恢复、数据库/WAL 增长和并发负载未实测。 | 复用已有保留策略和缩短期限测试；把实现缺口收窄到分批清理、失败恢复（若仍是验收目标）和增长观测。Linux 数据库/WAL/并发结果单独实测，不能由现有页数上限代替。 |
| H06 设备历史 | **缺失能力**：当前系统快照有 disks/networks，但历史 schema 与 `HistoryPoint` 没有设备记录；无设备身份、速率/容量的历史查询。 | 新增按设备/接口稳定身份存储，明确单位、unavailable、设备新增/消失和计数器重置行为；按批次/点数上限测试。当前代码只证明实时指标存在，不要算作历史已完成。 |
| H07 进程历史 | **缺失能力**：进程当前列表存在，但历史 schema 只有系统表；没有按 PID+启动时间分离的进程历史、Top N 限额历史写入或长期发现曲线。 | 明确 Top N/登记 Bot 的输入、记录频率、PID 启动时间键、缓存和保留上限；测试 PID 复用及低频发现补捉逐渐增长进程。不要改写系统历史存储。 |
| H08 API/CLI 扩展 | **已有实现**：系统历史共享 API/CLI 查询；有鉴权、时间/点数验证、schema_version 1、错误码与结果分辨率/窗口元数据。**缺失能力**：只查系统指标，没有设备/进程对象、过滤器或显式分辨率。 | 保留当前路由、认证、JSON envelope 和基础边界；等 H06/H07 提供对象后增加对象/分辨率参数和 CLI 对照测试。避免重做现存系统历史 query。 |
| H09 UI 扩展 | **已有实现且有 Mac 浏览器证据**：CPU/内存/Swap/负载图、范围/自定义日期、刷新/自动刷新、峰值/null gap、请求取消与桌面/390px 布局。**缺失能力/专项验证**：没有设备/进程筛选和分辨率选择；请求竞态逻辑尚无直接前端 fixture。 | 在现有历史面板上增加 H08 暴露的设备/进程/分辨率控件；新增 stale-response/取消、空值与点数 fixture，并在浏览器验收筛选结果及手机布局。不要重建基础 CPU/内存趋势页。 |

## 本卡定向验证记录

- 通过：`cargo test --offline --locked --test history_contract -- --nocapture`。
- 通过：`cargo test --offline --locked --lib history::tests::worker_persists_without_a_browser_flushes_and_deduplicates_after_restart`。
- 通过：`cargo test --offline --locked --test api history_requires_auth_validates_bounds_and_survives_collector_unavailability`。
- 通过：`cargo clippy --offline --locked --test history_contract -- -D warnings`；`rustfmt --edition 2024 --check tests/history_contract.rs`。
- 本会话最初运行的 `runtime_paths::xdg_credentials_and_history_survive_a_change_in_install_working_directory` 和 `cli::history_cli_queries_the_services_persisted_samples_with_json_and_limits` 因 loopback bind 被 sandbox 拒绝，均 exit 101；原始失败日志及探针见本节前证据表。调度者随后在授权监听环境用临时 HOME/XDG/凭据补跑，两项各 1 passed、exit 0，日志分别为 `.artifacts/task-loop/H01/dispatcher-runtime-restart.log` 和 `.artifacts/task-loop/H01/dispatcher-cli-contract.log`，因此当前 Mac 真实服务重启与 CLI 查询已有通过证据。Linux 历史功能仍未验证。
- 未运行全仓 `make verify` / `make verify-app`、全量 Cargo 测试、Linux 构建或长测；公共验收由调度者执行。
