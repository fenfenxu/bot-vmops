# 进程与线程验证

进程列表、总览计数和排行只包含进程。采集器显式使用 sysinfo 的 `without_tasks()`，避免 Linux 工作线程进入进程集合。线程明细由采集工作线程读取 `/proc/<pid>/task/<tid>/stat`，随进程采样更新；API 请求只读取缓存。

Linux 进程页和总览可在进程名下方显示入口提示。采集器仅为 RSS 缓存中、且进程名命中提取规则表（node/nodejs、deno、bun、python 系列、java、ruby/jruby、perl、php、bash/sh/zsh/dash/ksh、dotnet、tini、busybox）的进程读取最多 4096 字节的 `/proc/<pid>/cmdline`，并按可执行文件类型分派提取：Node 系取脚本参数；Java 只识别 `-jar app.jar`；Python 跳过 `-u`/`-O` 等选项但拒绝 `-c`/`-m`；shell 拒绝 `-c`/`-s`；tini/busybox 会解开包装层重新分派。所有路径只取 basename，经扩展名白名单、字符白名单和 80 字符上限过滤；脚本路径、其余参数、内联代码、无法读取或无法确认进程身份时不返回提示。命令提示可用于搜索。

进程详情（展开线程时）还展示可执行文件路径和工作目录，采样时通过 sysinfo 的 `exe()`/`cwd()` 读取；读取失败或受限时省略字段。完整命令行与环境变量不采集。进程搜索匹配名称、入口提示、可执行路径、工作目录、PID、状态和用户 ID。

浏览器默认收起线程，点击进程左侧箭头后请求 `/api/processes/<pid>`，在该进程行下展示线程。JSON CLI 的 `processes show` 复用同一详情。`data.threads.status` 为 `available`、`unavailable` 或 `unsupported`。可用结果包含 `threads` 和 `cache_truncated`，每个线程提供 TID、启动 ticks、名称、状态和单核百分比 CPU。主线程标记为“主线程”，RSS 只在进程行显示。

线程每个进程最多缓存 256 条，全部进程合计最多 4096 条，按进程 RSS 缓存顺序分配。超过上限、线程退出或部分线程不可读时标记 `cache_truncated`；耗尽全局额度的进程可以返回空的截断列表。线程 stat 文件读取上限为 4096 字节。不支持的平台明确返回 `unsupported`，无法读取目录或进程身份改变时返回 `unavailable`。

线程 CPU 按各自累计 CPU ticks 和两次线程采样间隔计算。首次发现、线程身份改变、所属进程身份改变或计数器回退时为 null。采样前后复核所属进程启动 ticks，线程基线同时记录所属进程和线程的启动 ticks。Web 展开结果另核对 PID 与进程启动时间，收起或切换身份时取消旧请求。

## 自动回归

- `src/collector/threads.rs` 的临时 proc fixture 验证主线程和工作线程归属、独立 CPU 差值、首次采样、TID/PID 复用、计数器回退、线程消失、不可读取、格式错误以及两层缓存上限。fixture 可以在 macOS 运行，只证明解析与缓存逻辑。
- `tests/api.rs` 验证列表计数不包含嵌套线程、详情鉴权、截断标记、线程无独立进程详情以及不重复输出 RSS。
- `tests/process_threads.rs` 在 Linux 创建并停止测试自身的工作线程，验证它不进入进程列表、可在所属进程下读取，且主线程存在。该用例在非 Linux 不编译执行。
- `scripts/browser_smoke.cjs` 验证展开前没有详情请求、展开与收起、真实平台支持状态、标记为 fixture 的嵌套线程展示及手机页面宽度，并保存截图。fixture 截图不证明 Linux 采集。

从仓库根目录运行 `make verify` 和 `make verify-app`，非零退出或报告中任何 fail 都表示验收失败。`make build` 构建前端与内嵌资源的 release 程序，非零退出或构建报告 fail 表示失败。随后运行 `BOT_VM_BROWSER_CHANNEL=chrome npm --prefix web run browser-smoke`，非零退出、报告 outcome 不为 pass 或缺少线程检查项都表示浏览器验收失败。

Linux 专项在原生 Linux 运行 `cargo test --offline --locked --test process_threads -- --nocapture`，必须实际执行 `worker_threads_never_appear_as_processes` 且测试成功；非零退出、零用例或该用例缺失均不能通过。此命令不安装工具链或依赖。

## 当前证据范围

本次开发主机为 macOS arm64。临时 proc fixture 与浏览器响应 fixture 不提供 Linux 内核运行证据。Docker daemon 未启动，Linux 工作线程归属专项仍待原生 Linux 环境执行。
