# Bot VM Ops：Rust 单机环境管理工具

更新：2026-10-13。采用用户补充的 Rust 路线；本文件是当前实施依据。原 Go 草案保留在 [归档](docs/research/design-go-original.md)。

## 目标与选型依据

为 Grokbot 云主机提供轻量、长期运行的 Linux Web 管理工具，同时让 AI Agent 通过 CLI 管理自身环境。覆盖实时系统和进程监控、历史趋势、文件管理，以及 Bot 资源关联、日志和异常诊断。

项目由 AI 编写代码，选型优先比较运行资源、最终产物、长期稳定性、AI 编译测试与修复效率、功能覆盖；不以人工开发难度作为 Go/Rust 的主要取舍依据。

采用 Rust + Vue 3 + SQLite，不引入 Go 服务或 Go 运行依赖。目前没有本项目 Go/Rust 同等负载对比数据；内存、CPU 和稳定性必须实测。Rust 仍可能出现引用环、任务堆积、缓存增长及 FFI 相关问题。

## 技术栈

| 模块 | 选择 | 实施要求 |
| --- | --- | --- |
| 系统监控 | sysinfo + 必要的 `/proc`、`/sys` 读取 | 按需刷新、保留采样状态，Linux 专项补充 |
| Web API | Axum | REST API + WebSocket，统一错误模型 |
| CLI | clap + serde_json | Agent 接口优先，支持稳定 JSON 输出 |
| 异步运行时 | Tokio | 控制线程、任务及队列数量 |
| 历史存储 | SQLite + rusqlite | bundled SQLite，专用数据库线程，批量写入 |
| Web 前端 | Vue 3 + TypeScript + Vite | 编译后内嵌 Rust 二进制；对外产品介绍站在 `site/`，静态构建、不嵌入二进制 |
| 产品站 | 静态 HTML + `scripts/build_site.py` | 首页 / 产品 / 快速开始 / 更新；版本与 changelog 来自 Cargo.toml / CHANGELOG.md；Cloudflare Workers 发布到产品站主机名（面板隧道入口使用另一个主机名，不混用） |
| 图表 | ECharts | 实时曲线、历史筛选、限制数据点 |
| 文本编辑 | CodeMirror 6 | 限制可编辑文件大小 |
| 文件管理 | std::fs / tokio::fs / tokio::io | 授权根目录、审计、有界传输与媒体/文档预览 |
| Bot 集成 | Adapter + CLI，后续 MCP | 资源关联、日志定位及诊断 |
| 发布 | 单二进制 + npm 入口 + 用户目录安装脚本 | Linux x86_64、ARM64；免 sudo，systemd 按环境可选 |

正式实现选择已发布且兼容固定 Rust 工具链的 crate 版本，并提交 Cargo.lock。参考源码的默认分支快照不等于发布依赖版本。

## 单进程架构

`Vue 静态资源 / CLI 客户端 → Axum API → 应用服务 → collector / files / bot / storage`

一个可执行程序提供 `serve` 和管理子命令。生产环境仅 `serve` 常驻；CLI 默认连接本机同一服务，复用认证、权限和审计，避免每次启动 CLI 都另开采样任务或数据库写入器。初始化和离线检查提供明确子命令。

- collector 保持单一采样状态及有界最新快照缓存，同步采集放在专用工作线程。
- WebSocket 为每个客户端设置有界队列，慢客户端丢弃旧快照或断开，避免内存积累。
- storage 由专用线程持有 rusqlite 连接，通过有界消息队列处理批量写入与查询，不在 Tokio 工作线程直接执行同步数据库操作。
- files 流式读写，限制请求大小、并发和文本编辑大小；同步遍历等重工作隔离并限制并发。
- Tokio 的线程数和并发限制可配置，通过实测确定默认值。

rusqlite 的 `bundled` feature 在构建时编译 SQLite C 源码并链接，部署无需独立 SQLite 服务或系统 SQLite 动态库；构建仍需目标平台 C 工具链。可执行程序为单文件，数据库、配置和日志保存在外部目录。

## 采集策略

保持一个长期存在的 sysinfo `System` 实例，使用 `refresh_specifics` / `refresh_processes_specifics` 刷新所需字段，不默认循环 `refresh_all`。CPU 用量需要连续采样，首次结果标记为预热，遵循所选版本的 `MINIMUM_CPU_UPDATE_INTERVAL`。

| 数据 | 初始建议间隔 | 历史写入 |
| --- | --- | --- |
| CPU、内存、Swap | 2 秒 | 10 秒 |
| 网络、磁盘 I/O | 2 秒 | 10 秒 |
| 磁盘容量 | 10 秒 | 60 秒 |
| 进程发现 | 10 秒，可配置 | 更新元数据 |
| 已登记 Bot、已跟踪 PID | 3–5 秒 | 30 秒 |
| 全进程榜单 | 请求时刷新并限频，定期低频发现 | Bot 与 Top N 采样 |

只启用必需 crate features。命令行、工作目录和用户信息按需采集；浏览器关闭后仍保留必要历史采样。计数器差分处理设备增删、重置、重启和时间间隔变化。低频发现新进程及变化，避免只跟踪当前高内存进程而漏掉逐渐增长的 Bot。

当前实现每 2 秒生成一次系统实时快照。进程列表和磁盘 I/O 约每 10 秒刷新一次。网络速率用相邻网卡字节计数器的差值除以实际经过的秒数。

历史库每个 10 秒时间桶最多保存一份系统快照，包含 CPU、内存、Swap、负载、可见进程数，以及各网卡和磁盘的 I/O 速率。CPU、内存和 Swap 在实时页与历史页使用相同计算公式；网络与磁盘速率沿用采集器的计数器差值结果。进程与磁盘样本超过 20 秒未更新时记为 unavailable。按设备分别保存和选择网卡、磁盘速率，不跨接口求和；每类最多记录 16 个设备，超限会标记截断。较长范围会按有效样本数计算加权均值，并保留峰值。采样时间和统计窗口不同，所以实时当前值与历史均值或峰值不保证逐点相等。既有数据库的旧 JSON 行通过默认空字段保持可读，新指标只从升级后开始积累，不回填。页面百分比最多显示两位小数，末尾的零会省略。API 保留原始指标值。

容器中区分当前 namespace 可见资源与宿主机资源；无法访问的数据标为 unavailable，不伪造为 0。Linux 专用采集不能以 macOS 编译或运行成功作为验收。

## 进程与 Bot

进程展示 PID、PPID、名称、可执行文件路径、工作目录、用户、CPU、RSS、启动时间和状态，默认隐藏或脱敏完整命令行。Linux 上对缓存中的解释器与包装进程（Node.js、Deno、Bun、Python、Java、Ruby、Perl、PHP、shell、dotnet、tini、busybox 等）可选显示入口提示：采集器按可执行文件类型分派提取规则，只读取有界命令行片段，只返回业务入口（脚本、jar、dll）的 basename，不展示路径和参数；内联代码、模块方式、无法安全识别或进程身份无法确认时省略。进程身份使用 PID + 启动时间，统一存储单位；发送信号前重新读取并复核身份。

列表、进程计数和资源排行只包含进程，所属线程在进程行下展开查看。Linux 线程明细使用独立的有界采样，展示 TID、名称、状态和 CPU，包含可读取的主线程；RSS 保留在进程行，避免重复展示共享内存。线程不可读取、平台不支持和缓存截断分别标明。

Bot 根据配置的工作目录、启动命令、systemd 单元、容器或 cgroup 关联。优先使用可访问的 cgroup 资源统计；父子进程 RSS 总和单独标注，避免将共享内存重复计入后当作独占用量。重启后的进程可关联到同一个 Bot。

Adapter 定义发现、资源关联、工作目录、日志定位及诊断能力。先实现配置驱动的通用 Bot 和 Grok Bot 适配；日志读取限行数、字节数和时间范围。诊断输出标明证据、时间窗口及不可获取的信息。后续 MCP 复用相同应用服务和权限模型。

## 文件管理

支持浏览、详情、上传、下载、文本编辑、创建目录、移动、重命名及删除。配置可操作根目录；托管虚拟机默认以现有普通用户运行，范围限于其可访问目录。自管主机可选专用非 root 用户及 `/opt/bots` 等授权目录。

文件预览沿用同一授权根目录：图片直接显示；视频使用原生控件及单段 Range；Markdown 默认显示源码并可切到净化后的静态渲染；HTML 默认显示源码，可选择在只读的文件夹运行预览中加载同目录 CSS、JavaScript 和媒体资源。HTML 脚本运行于 opaque-origin sandbox，配合短时目录 capability 与精确 CSP，不能读取主页面、会话或目录外文件，外部网络资源默认不加载；PDF 在内嵌视图查看。表格预览限制输入与显示规模；DOCX/PPTX 在浏览器本地解析与渲染，不上传到第三方，也不依赖服务主机安装办公套件。旧版 DOC/PPT 二进制格式提供下载与另存为新版格式提示。Office 解析对输入大小、ZIP 条目数和解压总量设上限；复杂版式或未覆盖的 OOXML 特性允许出现近似效果，并给出明确错误，不影响文件管理和下载。

- 上传下载采用有上限的缓冲区，避免整个文件载入内存；限制单文件大小与并发，断开连接清理临时文件。
- 小文本编辑采用临时文件和原子替换，检查版本或修改时间，避免覆盖外部更新。
- 路径约束覆盖读取、写入、移动两端、软链接及后续归档条目；不能只使用字符串前缀或一次 canonicalize 就认定安全。
- 关键操作处理检查与使用之间的路径变化，使用能约束目录访问的文件描述符或 capability 方式，配套软链接与竞态测试。
- 危险操作在 Web 二次确认；CLI 支持预览和显式确认参数，执行时再次鉴权并审计。
- 服务自身的 token、历史库、数据/日志/配置目录与安装目录属于保留路径；`--file-root` 与所有 `roots.json` 根目录共用同一保护名单，重叠的根目录在启动和热加载时忽略。运行预览响应强制 CSP `sandbox` 与 `Cross-Origin-Opener-Policy`，直接打开预览 URL 也不获得面板同源权限。

## 历史监控

SQLite 默认保留 30 天，可配置。使用 WAL、批量事务和有界查询，单次历史曲线限制约 1,000–2,000 点。系统明细、进程明细、Bot 定义与关联、聚合桶和操作审计分别建表。

初始分层：最近 24 小时保留 10 秒系统数据，7 天内按 1 分钟，30 天内按 5 分钟聚合。更长保存期可配置小时聚合，各层服从总保留期限。进程历史只记录已登记 Bot 和 Top N，单独设置数量上限和保留策略。

聚合记录有效样本数和窗口，按样本数或时长加权，不简单平均平均值。保留峰值，避免降采样隐藏内存尖峰。定时清理并控制数据库/WAL 增长；并行采样、写入和查询时验证开销。

## Web 与 CLI 接口

API 提供当前/历史系统指标、进程列表及详情、进程信号、Bot 汇总及诊断、文件浏览/传输/操作、审计事件、本机审阅包登记与令牌预览，以及 WebSocket stream。

系统、进程、文件和历史查询子集已实现；Bot CLI 已支持 list、show、logs 和 diagnose，连接现有服务读取注册表、日志与诊断结果：

```text
bot-vm-ops serve
bot-vm-ops system current --json
bot-vm-ops processes list --json
bot-vm-ops bots list --json
bot-vm-ops bots diagnose <bot-id> --from <unix-ms> --to <unix-ms> --json
bot-vm-ops files list <path> --json
bot-vm-ops history query --from <time> --to <time> --json
```

JSON 输出提供 schema/version、数据时间戳、错误码和退出状态；stdout 输出机器可读结果，日志写 stderr。Web、CLI 与后续 MCP 共享鉴权及审计。

## 认证、发布与兼容性

默认绑定 127.0.0.1，支持 SSH 隧道或现有反向代理。Web 使用可撤销会话、受保护 Cookie、CSRF 防护；CLI 使用权限受限的本机接口或凭据。默认不提供任意 shell 执行。Web 登录成功、失败和被限流的尝试都写入审计并记录客户端地址；同一来源 15 分钟内失败 5 次后锁定 15 分钟，返回 429 与 `Retry-After`。地址优先取 Cloudflare 的 `CF-Connecting-IP`，缺失时归入有界的 `local` 桶；限流状态在内存中，重启后清空。

发布两套 Linux 二进制：x86_64、aarch64。Vue dist 在构建时通过 `include_bytes!`、`rust-embed` 或 `include_dir` 嵌入。npm 入口用固定版本的平台可选包提供二进制，Node 仅定位程序后退出；直接二进制渠道无需 Node.js，两种渠道都无需在虚拟机编译 Rust。GNU/musl 链接目标、TLS 和原生依赖需核对；通用分发使用经过验证的静态 Linux 构建，交叉编译后仍需在两种 Linux 架构实际运行。

面向 Grok Bot、Muse、Dot 的托管环境，默认安装到用户可写目录，不要求 sudo、Docker 或 systemd。安装与常驻分开，提供前台 `serve`，用户服务及平台进程管理按实际能力选择。安装器校验下载并原子替换程序，保留配置与历史数据，不自动启动或重启服务。配置、数据、日志可指定平台持久目录；不能假定用户 home、安装包或进程跨平台重建仍保留。

Grok Bot 的 npm 工作区安装需兼容回灌时 `node_modules` 被清除：部署脚本将 npm 平台包中的原生可执行文件复制到 `/workspace/bot-vm-ops/bin/bot-vm-ops`，启动脚本只从此持久工作区路径运行。恢复或升级后可重跑安装脚本重建副本；token、历史库等应用数据仍独立保存在 `data/`。

`doctor --json` 提供只读的系统可见性、目录权限、默认端口及 systemd socket 检查，明确 available/unavailable/unsupported，并复用配置与旧 token 布局的目录规则。各平台是否允许下载、执行、常驻和持久化分别验证，不能以安装完成代替兼容验收。用户安装说明见 [安装](docs/user/install.md)；发布维护见 [分发维护](docs/dev/distribution.md)。

npm 渠道的 `update` 由启动器调用 npm，在当前全局安装 prefix 更新固定版本的平台依赖；支持只读检查、明确版本和 JSON 结果。应用数据与凭据置于安装目录外，升级后由平台机制重启服务。直接二进制渠道复用新 Release 的原子安装器。标签发布依次通过双架构构建、隔离 npm 安装/升级、registry 发布和真实安装验收，再公开 GitHub Release。

## AI 开发与验收

| 项目 | 验收目标 |
| --- | --- |
| 空闲内存 | 服务启动完成预热、无浏览器连接时 RSS < 30 MB |
| 常规监控内存 | 固定测试负载下尽量保持 RSS < 50 MB，超出则记录来源并优化 |
| CPU | 固定负载下平均目标 < 1% 单核，记录采样开销和峰值 |
| 部署 | 每套架构一个可执行文件，前端内嵌，无 Go/Node/独立数据库常驻进程 |
| 历史 | 默认 30 天可配置，聚合、清理和查询上限有效 |
| 功能 | Web + JSON CLI，监控/历史/进程/文件/Bot 基础能力 |
| 兼容性 | Linux x86_64、ARM64 实际运行验证 |

以上是目标，尚未压测，也不是 Rust 自动保证。使用 release 构建，在固定 CPU、RAM、内核、进程/文件数量、采样间隔和客户端数下测量 RSS/PSS、CPU、文件描述符、线程、查询/传输延迟及数据库增长。

AI 在有效代码变更后自动运行适用检查：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。集成测试覆盖 PID 复用、路径越界与软链接竞态、上传中断、数据库清理和慢客户端。性能测试覆盖采样、历史查询、大文件传输，以及至少 24 小时持续运行的资源趋势；两种 Linux 架构分别验证。锁定工具链并保留失败日志。

## 实施顺序与参考

1. Rust 单进程、JSON CLI、系统指标与进程榜单，先测量采集开销。
2. Axum Web、内嵌 Vue 前端、认证和实时推送，建立资源基线。
3. rusqlite 历史记录、聚合、清理及有界查询。
4. 授权目录内的文件管理与审计。
5. Bot Adapter、资源关联、日志与异常诊断，后续 MCP。

完成度以本地代码和验证报告为准，设计目标不等于已实现能力。

参考 sysinfo、dufs、bottom、below 的 Rust 实现。已有 Quantum、Beszel、node_exporter 和 1Panel 用于行为与算法对照，不作为 Go 运行依赖。源码、许可证及 commit 见 [开源参考清单](docs/research/open-source-projects.md)，官方技术细节见 [Rust 补充调研](docs/research/rust-monitoring-notes.md)。

实施前验证目标 Grokbot 环境允许常驻程序、访问 `/proc` 及工作目录、访问或转发端口；受限容器的可见性和操作范围须如实呈现。
