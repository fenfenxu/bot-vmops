# 实施状态：实时与历史监控、内嵌面板与文件管理

## 文件预览交付：2026-10-16

文件树、列表和上下文打开入口统一按格式分流。图片直接预览；PDF 由随前端打包的 PDF.js 在 canvas 中分页渲染，不依赖浏览器内置 PDF 插件，也不把带 `frame-ancestors 'none'` 的响应嵌入 iframe。MP4/MOV/WebM 通过浏览器控件播放并支持单段 Range；Markdown 默认源码，顶部按钮切换到净化后静态渲染。HTML 默认源码，选择“运行预览”后通过短时只读 capability 加载所在目录的文件，在 opaque-origin sandbox iframe 中执行脚本，并用精确到 capability 路径的 CSP 限定 CSS、JavaScript、图片、媒体和 fetch；不允许访问主页面、应用 API、目录外文件或外部网络。XLS/XLSX/CSV 在可终止 Web Worker 中解析，限制 16 MiB 输入、32 个工作表、每表 20,000 单元格及 10 秒解析时间，显示最多 500 行、40 列。DOCX/PPTX 由前端库在本地浏览器解析和渲染，Office 输入限制 16 MiB，并校验 ZIP 条目数、单项和总解压大小；DOC/PPT 提示另存为新版格式。预览内容不会发送给第三方，也不需要主机安装办公套件。

音频 MP3、M4A、AAC、WAV、OGG、OGA、Opus 和 FLAC，以及视频 MP4、MOV、WebM，使用 Video.js 10.3.0 默认皮肤（`video-skin` / `audio-skin`）。控制条是库自带的浮层：播放、进度、音量、全屏和倍速。视频进度条上方居中有 ±15 秒按钮；按住画面临时 2 倍速，松开恢复。拖动进度条时用第二路 Range 取当前时间的一帧，交给皮肤的缩略图预览。音频窄屏仍显示 `audio-skin` 的 ±10 秒按钮，放在进度条上方。方向键快进快退 10 秒，Shift+方向键再跳 15 秒。按钮文案走 Video.js 的 `zh-CN` 语言包。封面区跟随控制台与审阅页的浅色、深色或系统主题；视频画面沿用默认皮肤。读不到有限时长时，播放器外的状态行会说明。读取、解码或播放失败按音频或视频分别显示在播放器外；成功播出画面后不再留下「不支持播放」或过期的播放拒绝，网络、解码和中断错误仍保留。「不支持播放」只在媒体错误证明还解不出画面时出现。音频封面在播放器上方。媒体仍通过同源认证预览接口按需 Range 读取。扩展名与文件签名均需匹配；容器或 codec 不受浏览器支持时仍可能无法解码。

预览 API 复用认证、capability 授权根目录、审计及文件操作并发控制；媒体 MIME 同时核对扩展名与签名。Office 文件经现有受限下载接口取回后在浏览器中解析，库和静态资源随前端构建内嵌；无 LibreOffice/Office 服务依赖。应用 CSP 只为预览需要，在 `img-src` 加入 `blob:`，以显示 PPTX 内嵌并由本地 renderer 创建的图片；外部网络源仍未开放。浏览器验收使用合成 DOCX/PPTX/PDF 文件验证解析和页面渲染链路；真实办公文档的复杂版式、缺失字体及未实现的格式特性尚未验收，视觉结果可能与桌面软件不同。

更新：2026-11-07。此记录描述已实现的行为；完整目标仍见 [设计](../design.md)。

HTML 文件夹运行预览：保存后点击“运行预览”，服务生成 256 位随机 capability，固定映射到入口 HTML 所在目录，30 分钟过期、最多同时 16 个；资源接口只提供 GET/HEAD/OPTIONS，仍复用目录句柄、软链接与硬链接拒绝、受保护路径规则及 64 MiB 单资源限制。Chromium 浏览器回归用临时 HTML、CSS、JavaScript 和 SVG 验证动态 DOM、相对资源和 opaque sandbox 隔离。外部 CDN、跨目录引用、表单、弹窗和顶层跳转不在支持范围。

本次预览回归：`BOT_VM_BROWSER_CHANNEL=chrome npm run --prefix web browser-smoke` 通过，使用含嵌入图片的 PPTX 验证 `blob:` 图片成功解码；报告与截图位于 `.artifacts/browser/2026-10-16T15-10-17.421Z/`。`make verify` 与 `make verify-app` 均通过，报告分别位于 `.artifacts/verify/20261016T151123Z-d3afc03e/report.json` 和 `.artifacts/verify/20261016T151228Z-e2af3934/report.json`。浏览器测试使用合成 PDF、DOCX、PPTX；尚未用用户的真实 Office/PDF 文件验收复杂版式兼容性。

HTML 文件夹运行预览回归：`BOT_VM_BROWSER_CHANNEL=chrome npm run --prefix web browser-smoke` 通过，报告 `.artifacts/browser/2026-10-16T15-44-06.945Z/report.json` 验证同目录 CSS、JavaScript、SVG 图片及父文档隔离。新增文件服务/API 行为测试通过；最终 `make verify-app` 报告 `.artifacts/verify/20261016T155033Z-024d6a8b/report.json` 和 `make build` 报告 `.artifacts/verify/20261016T155134Z-de79d54e/report.json` 均通过。该验证来自 macOS arm64 + Chrome，不替代 Linux 原生文件系统专项和 Firefox/WebKit 检查。

## 本次成功条件

- 一个常驻采集器提供真实系统指标和进程缓存；CLI 和 Web 读取同一应用服务。
- CLI 支持 JSON 输出、稳定退出码和凭据验证；stdout 不混入日志。
- Vue 面板包含实时总览、有限长度曲线、进程搜索/排序/分页和可撤销登录会话。
- 前端资源内嵌 release 二进制；复制到脱离源码的临时目录仍能使用页面、API 和 CLI。
- 统一应用检查通过，生成 Linux x86_64 / aarch64 静态产物；目标系统运行验收单独记录。

## 已实现

系统 CPU、内存、Swap、负载、磁盘容量、网卡速率，以及低频采样的 PID/启动时间、进程 CPU/RSS/用户等信息。Linux 块设备 I/O 通过 `/proc/diskstats` 读取；无法读取或匹配的设备返回 null。系统、进程、磁盘分别有采样时间，首次 CPU 和计数器差值为 null。

进程 CPU 使用累计 CPU 时间和自身采样间隔，避免系统 CPU 每 2 秒、进程每 10 秒刷新时的基准串用。测试涵盖双频采样与独立 OS CPU 记账对照、PID 复用、计数器重置及多核百分比。

采集由专用线程持有复用状态，客户端读取最新不可变快照。输出进程缓存、分页、会话、WebSocket 消息、连接数和等待时间均设置上限。sysinfo 的进程发现和内部状态仍与可见进程总量相关，不能将输出缓存上限理解为所有内部数据的固定内存上限。

服务默认仅监听回环地址。管理 token 文件检查类型和权限；Web 使用 HttpOnly / SameSite=Strict 会话、准确 Origin/Host 校验及退出 CSRF 校验。管理 token 不进入浏览器持久存储。退出撤销已有流连接；SIGTERM 等待有时间上限。

CLI、API 和 WebSocket 具有真实临时服务的集成测试。Vue 总览用六张卡片同时呈现当前值和当前连接最近 60 秒趋势，覆盖 CPU、内存、Swap、进程数、所选网卡收发和所选 Linux 磁盘读写。Swap 复用内存百分比计算，进程曲线仅在进程快照时间变化时落点；磁盘曲线保留自身采样时间。网络需要连续采样才能计算速率，磁盘 I/O 目前仅支持 Linux；页面对等待基线、不可用和不支持状态分别说明，不把缺值显示为零。刷新后重新累计。历史页面从 SQLite 查询系统历史，支持预设及自定义时间范围。页面支持桌面和 390px 手机宽度。

## 验证记录

执行命令和完整日志由 [工程入口](dev/engineering.md) 保存。报告目录被 Git 忽略，以下路径相对于项目根目录，需保留当前机器上的文件查看：

- `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 make verify-app`：`.artifacts/verify/20261014T044813Z-09a65886/report.json`，25 个 Rust 行为测试、3 个前端测试、33 个工程工具测试，fmt / clippy / lint / typecheck / build 全部通过。调试信息覆盖仅用于节约本机磁盘，release 配置保持不变。
- `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 make verify`：最终报告 `.artifacts/verify/20261014T050002Z-35a68947/report.json` 全部通过。此前 `.artifacts/verify/20261014T045708Z-bf24bc05/report.json` 的服务测试因沙箱禁止监听回环端口失败，实际启动错误为 `Operation not permitted`；保留失败报告，并在允许本机监听的环境中重跑成功。
- `make build`：`.artifacts/verify/20261014T045338Z-8851d2b4/report.json`，前端先构建，随后 Rust release 构建通过。
- `BOT_VM_PLAYWRIGHT_MODULE=<已安装模块路径> BOT_VM_BROWSER_CHANNEL=chrome node scripts/browser_smoke.cjs`：`.artifacts/browser/2026-10-14T04-54-16.980Z/report.json`，复制二进制到临时目录后验证拒绝错误凭据、登录、真实指标和曲线、会话恢复、进程搜索/排序、移动布局、退出撤销及无页面异常，保留截图。

- `python3 scripts/smoke_monitor.py --duration 60`：`.artifacts/monitor/20261014T045437Z-cd57c68c/report.json`，macOS ARM64、默认采样间隔、无浏览器、每秒一次指标查询。60 秒内 RSS 为 8.81–9.28 MiB、单核 CPU 平均 0.43%、API p95 1.40 ms，CLI 和 SIGTERM 退出通过。短测负载与时长必须连同结果读取；短测成功不能证明 24 小时稳定性。
- `BOT_VM_LEAN_BUILD=1 sh scripts/build_linux.sh`：`.artifacts/linux-build.log` 和 `.artifacts/linux-build-report.json`，两个 Linux musl 目标的 all-targets 检查及 release 构建通过；ELF 架构和无动态解释器检查通过。x86_64 产物 5,143,168 字节，aarch64 产物 5,028,200 字节；未在 Linux 运行。lean 模式只回收临时编译缓存，保留最终二进制。

## 剩余范围

进程/网卡/磁盘的持久历史、SQLite 完整持久审计、Bot Adapter / cgroup 归属 / 日志诊断和后续 MCP 尚未实现。本次不提供进程信号操作。

面向 Bot / Agent 操作已实现 CLI 的 Skill 位于 `skills/bot-vm-ops/`，含 Setup（启服务 / 探活）以及现有系统、进程、历史和授权目录文件命令。它不提供项目尚未实现的 Bot Adapter、进程信号。Skill 与 Linux 二进制的一键安装命令见 [README](../README.md)；产品站 For Agent Prompt 为「装 CLI → 装 Skill → 跑 Setup」。`v0.2.0` GitHub Release 已包含双架构二进制和安装器。

当前运行和浏览器证据来自 macOS ARM64。Linux 两个架构的交叉构建只证明编译和静态链接；Linux 实机运行、`/proc` 专项、不同权限环境、慢客户端长测和至少 24 小时资源趋势仍未验证。GitHub 双架构原生检查和分发进度见 [分发维护](dev/distribution.md)；本次 SQLite 变更仍待该环境验证。

源码通过 Cargo 依赖 sysinfo 和 bundled rusqlite，未摘取参考应用代码。参考仓库及固定 commit 见 [参考清单](research/open-source-projects.md)。`v0.2.0` GitHub Release 与 npm 包已发布；本项目源码现采用 Apache-2.0，见 [LICENSE](../LICENSE)。该版本 npm 元数据在许可证决定前生成，仍记录当时的 `UNLICENSED`；后续发布使用 Apache-2.0 元数据。

## 文件管理交付：2026-10-14 晚间

已增加 `serve --file-root <现有目录>`，不要求创建新目录。Web 与 JSON CLI 通过同一鉴权 API 提供目录浏览/搜索、创建文件/目录、上传下载、CodeMirror 6 UTF-8 文本编辑、移动/重命名、确认删除。服务已在本机以项目根目录启动，访问 `/files`；会话在重启后失效，token 文件不变。

文件访问通过 cap-std / cap-fs-ext 4.0.3 的目录句柄逐级拒绝软链接，严格检查相对路径及移动两端；硬链接文件不开放读取/编辑。凭据、审计文件及构建/Git 缓存为保留路径。上传/下载上限 64 MiB、文本上限 1 MiB、遍历上限 2000 条；HTTP 入站和文件操作各有 4 个并发名额。上传使用临时文件和非覆盖发布，失败/断开清理，移动也不覆盖目标。编辑执行版本校验与原子替换；删除支持普通文件和空目录。

修改需要浏览器 Origin + CSRF 或 CLI Bearer token。文件操作尝试/成功和下载写入 0600 的 `file-audit.jsonl`，不记录内容；超过 8 MiB 后清空旧段，所以当前审计并非无限期完整历史。编辑属于乐观版本校验，不能提供与非协作外部写入的强事务隔离；Linux 实机、不同权限、崩溃清理和慢客户端长期行为仍需专项验证。

- `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 make verify-app`：`.artifacts/verify/20261014T121603Z-9f37061e/report.json` 通过，包含 34 个 Rust 测试（新增 8 个文件边界/HTTP 测试和 1 个真实 CLI 工作流）、3 个前端测试及工程工具测试。
- 同样调试信息覆盖下执行 `make verify`：`.artifacts/verify/20261014T122630Z-b7d33832/report.json` 全部通过；此时工作区还包含其他任务的分发检查工具。
- `make build`：`.artifacts/verify/20261014T122219Z-c3daae75/report.json` 通过。
- `node scripts/browser_smoke.cjs`（现有 Playwright + Chrome）：`.artifacts/browser/2026-10-14T12-19-24.298Z/report.json`，脱离源码的二进制验收通过；实际执行上传、编辑保存、下载并核对内容、重命名、确认删除、创建文件/目录及导航，桌面/手机截图保存；报告 SHA256 与最终本机二进制一致。
- `python3 scripts/smoke_files.py`：`.artifacts/files/20261014T122630Z/report.json` 通过。一次 64 MiB 上传及下载、客户端每块 64 KiB/间隔 2 ms，耗时约 5.63 秒、内容 SHA256 一致；macOS ARM64 服务 RSS 从 8.97 MiB 增至峰值 12.92 MiB，完成后 12.14 MiB。这是短时传输证据，不是 Linux 或长期资源验收。
- Linux musl 双架构 all-targets 检查、release 构建和 ELF 检查通过：`.artifacts/files-linux-build-final.log`、`.artifacts/files-linux-build-report.json`。Linux 非覆盖移动使用 `renameat2` syscall，避免 bundled musl 缺少函数包装导致链接失败。保留此前失败日志 `.artifacts/files-linux-build.log`；构建脚本被并行工作更新后，使用 `.artifacts/files-build-linux-snapshot.sh` 固定本次输入完成构建。仍未在 Linux 运行文件管理。

## 文件树与列表视图：2026-10-15

文件管理默认显示左侧文件树、右侧 CodeMirror 编辑区，提供“文件树 / 列表”切换。目录按需加载，支持方向键导航及展开、收起所有目录、右键或条目按钮下载/移动/重命名/删除。列表保留当前目录搜索、大小和修改时间。切换视图保留当前编辑文件和未保存内容；切换文件、关闭编辑器前确认丢弃修改，支持 `Ctrl+S` / `⌘S` 保存。新建/上传的目标目录显示在顶部路径。

文件树缓存最多 32 个目录、8000 个条目，同时最多读取 4 个目录；收起时释放子树缓存并中止相关请求，失败可单独重试。非当前目录的右键操作保存完整目标路径，避免把同名文件误当成当前目录下的文件。删除当前编辑文件会清除其编辑器，移动当前编辑文件会更新编辑路径。

执行记录（macOS ARM64）：

- `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 make verify`：`.artifacts/verify/20261015T111550Z-fb5ad068/report.json`，全部通过。
- 相同调试信息覆盖执行 `make verify-app`：`.artifacts/verify/20261015T111703Z-ae05331b/report.json`，全部通过。
- `make build`：`.artifacts/verify/20261015T111759Z-422ac5ae/report.json`，前端和内嵌资源的 Rust release 构建通过。
- `BOT_VM_PLAYWRIGHT_MODULE=<已安装 Playwright 路径> BOT_VM_BROWSER_CHANNEL=chrome node scripts/browser_smoke.cjs`：`.artifacts/browser/2026-10-15T11-18-47.504Z/report.json` 通过。独立临时目录中的二进制实际验证多级目录按需加载、方向键展开、内联编辑、两种视图来回切换保留未保存内容、拒绝丢弃修改、保存快捷键，以及从其他当前目录对嵌套文件右键重命名；同时复测列表上传/编辑/下载/移动/删除/新建流程。32 目录缓存上限、收起释放缓存与重试成功均有浏览器行为证据。保留桌面文件树/列表及 390px 手机截图，未发现水平页面溢出或运行时异常。

当前编辑区一次打开一个文件，视图偏好和展开状态不跨页面重载保存。上述证据来自 macOS，Linux 专项及长时验收仍待完成。


## 系统历史交付：2026-10-15

总览与新增 `/history` 页面支持 CPU、内存、Swap、负载的持久历史，提供 1/6/24 小时、7/30 天及自定义起止时间，展示均值、峰值和有效样本数。每 10 秒时间桶记录一个快照，默认保留 30 天，可通过 `--history-db` / `--history-retention-days` 指定数据库及 1–365 天保存期。关闭浏览器仍记录，刷新或正常重启服务后已有记录保留；启用前的数据不能追溯恢复。`history query --from <Unix毫秒> --to <Unix毫秒> --limit 1000 --json` 与 Web 复用同一鉴权 API。

独立线程持有 bundled rusqlite 0.40.2 连接，WAL 模式，每次事务同时更新 10 秒、1 分钟、5 分钟、1 小时桶。各层按有效样本数加权并保留峰值，保留窗口分别为 24 小时、7 天、30 天和配置期限，所有层都受总期限约束；每分钟清理。查询最多 2000 点、11000 个源桶及 365 天范围；队列最多 64，查询并发最多 4。数据库配置上限 256 MiB，缺失指标与预热 CPU 为 null，历史缺口不补零，丢失样本计数显示在页面。数据库和 WAL/SHM/journal/锁文件受文件管理保护，拒绝不安全权限、软链接/硬链接及第二写入服务。

执行记录（macOS ARM64）：

- `sh scripts/cargo.sh fetch`：获取并锁定新增依赖；默认沙箱无法解析 registry，在允许网络的环境完成。
- `make verify`：`.artifacts/verify/20261015T114507Z-9a5e29fc/report.json` 全部通过。
- `make verify-app`：最终 `.artifacts/verify/20261015T114930Z-f50cc520/report.json` 全部通过，包含 43 个 Rust 测试、5 个前端测试及工程工具测试。覆盖落盘/重开/去重、有效样本加权及峰值、四层清理、查询与队列边界、数据库保留路径、API 鉴权和真实 CLI 查询。
- `make build`：最终 `.artifacts/verify/20261015T114859Z-9f6f0d6a/report.json`，前端先构建，随后 Rust release 构建通过。
- `BOT_VM_PLAYWRIGHT_MODULE=<已安装模块路径> BOT_VM_BROWSER_CHANNEL=chrome node scripts/browser_smoke.cjs`：最终 `.artifacts/browser/2026-10-15T11-53-03.866Z/report.json` 通过。脱离源码的二进制验证有效 CPU 历史数据、刷新 `/history` 后仍读取原记录、24 小时筛选、自定义空范围及非法日期、桌面和 390px 手机布局；同时复测进程和完整文件树/列表工作流，无运行时异常或水平溢出。截图位于同目录。
- 本机 `127.0.0.1:9876` 预览在核对旧进程 PID、启动时间及参数后正常重启，沿用原凭据和授权根目录。`.artifacts/history-preview-report.json` 记录历史接口落盘确认；预览与浏览器验收二进制 SHA256 一致。
- `sh scripts/build_linux.sh --target x86_64-unknown-linux-musl`：因本机缺少目标 musl C 编译器而明确失败，日志 `.artifacts/history-linux-build.log`。构建脚本和原生 Linux CI 已补充 bundled SQLite 的 C 编译器要求；先前 Linux 产物记录对应引入 SQLite 之前的版本，不能用于证明本次功能。

首次完整检查受沙箱回环监听限制失败，日志 `.artifacts/verify/20261015T113659Z-3866d670/cargo-test.log` 已保留，随后在允许临时本机监听的环境完成上述验证。浏览器验收曾定位并修复 `/history` 直接刷新路由缺失，文件保护测试曾定位并修复 macOS 目录别名下尚未创建的辅助文件保护路径；最终报告覆盖修复后的代码。

当前未保存进程历史；系统历史包含网卡与磁盘 I/O。A01 已把文件操作审计写入历史 SQLite worker，使用 `operation_audit` 表和 50,000 条保留上限。允许事件在修改前持久化；若队列或数据库失败，修改不会开始并返回错误。Linux 两架构实际运行、长期数据库增长、磁盘写满/只读和慢磁盘场景仍待验证。
