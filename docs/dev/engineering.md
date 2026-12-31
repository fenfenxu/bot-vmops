# 工程与验证

`AGENTS.md` 约束工作流程，`design.md` 定义产品和架构，`scripts/verify.py` 执行检查。工程入口建立期间 Rust 应用也开始初始化；应用完成度以实际代码和报告为准，性能目标需要另行实测。

## 统一入口

基础入口依赖 Python 3.11+ 和 Make，使用 Python 标准库；无需安装新的构建框架。可以直接运行 `python3 scripts/verify.py <mode>`，不依赖调用者的工作目录。

| 命令 | 范围与完成条件 |
| --- | --- |
| `make doctor` | 检查文档与参考清单，展示工具版本和 Git 状态；缺少可选工具标 SKIP，不代表应用构建环境就绪 |
| `make verify` | 检查项目文档、清单、工程工具回归测试；存在应用时追加 Rust/前端检查；尚无应用时明确 SKIP。用于工具/基础工程验收 |
| `make verify-app` | 与 `make verify` 同一套完整检查，但应用必须存在；用于应用验收，替代同一轮里的 `make verify` |
| `make verify-refs` | 对照 manifest 检查所有参考仓库 HEAD 与工作区；缺少 checkout 或工作区变化返回非零，只读、无需联网 |
| `make test-tools` | 测试验证工具和分发工具的失败传播、安装边界及 npm 离线打包安装 |
| `make test-skills` | 对照可分发 CLI Skill 与钉住的 review-pack Skill 跑漂移检查和隔离 serve 场景。计划见 [用法技能测试](testing/skills-test-plan.md)。需要本机 curl；`web/dist/index.html` 不存在时才构建前端。`make verify-app` 的 `cargo test` 也会执行这些用例；本命令是同一批用例的专项入口 |
| `make test-cli` | 只运行 CLI 行为测试（`tests/cli_surface.rs`、`tests/cli_offline.rs`、`tests/cli_session.rs`）。命令是 `sh scripts/cargo.sh test --offline --locked` 加上这三个 `--test` 目标。不替代 `make verify-app`；`verify-app` 的 `cargo test` 也会执行它们。计划见 [CLI 测试计划](testing/cli-test-plan.md) |
| `make deps` | 应用初始化后显式下载锁定依赖：npm ci 和 cargo fetch --locked |
| `make build` | 应用初始化后先构建前端，再构建 Rust release；缺少应用构建契约时返回非零 |
| `make e2e` | 构建前端和 `target/e2e` release 二进制，安装 Playwright Chromium，对隔离的临时服务跑 `web/e2e`。不包含在 `verify` / `verify-app` 中 |
| `make site` | 构建对外产品站到 `site/dist/`（版本取自 `Cargo.toml`，更新页由 `CHANGELOG.md` + `CHANGELOG.zh-CN.md` 生成双语正文并校验版本窗口一致）；与内嵌控制台 `web/` 分离，不嵌入二进制 |
| `make site-deploy` | `make site` 后用 Wrangler 发布 Worker `bot-vm-ops-site`。自定义域在 `site/wrangler.jsonc` 按需配置。需要环境变量 `CLOUDFLARE_API_TOKEN` 与 `CLOUDFLARE_ACCOUNT_ID`；CI 见 `.github/workflows/cloudflare-site.yml` |
| `make clean` | 删除本地构建产物与验证证据：`target/`、`web/dist/`、`site/dist/`、`web/node_modules/`、`.cache/`、`data/`、根目录 `verification-evidence-*/` 及 `.artifacts/{verify,monitor,distribution,browser,e2e}/`；保留 `.artifacts/github/` 下刻意下载的 CI 证据 |
| `make pre-release VERSION=X.Y.Z` | 发布前预检：版本与锁文件一致、无未提交改动、分支与上游同步、`make verify-app` 通过；本机有 musl 工具链时追加 Linux target `cargo check`（覆盖 `cfg(target_os = "linux")` 盲区）。全绿才打标签推送 |

每次 doctor、verify、refs、deps、build 都写入独立的 `.artifacts/verify/<UTC时间>-<ID>/`，保存命令日志及 `report.json`，其中包含平台、架构、阶段、实际命令、耗时、退出码和 pass/fail/skip。时间用 UTC 保证跨主机对照。目录默认忽略；交付时给出报告路径，CI 将其作为 artifact 保留，即使检查失败也上传。

### 验证范围与时机

任务会话先运行任务卡要求的专项检查；文档、前端、Rust 和工具改动按受影响区域选择定向命令，不在每个会话中重复整套应用检查。所有写入会话停笔后，由调度者按任务卡的公共验收级别运行一次集成检查；同一批任务可共用报告。`tools` 使用 `make verify`，`app` 使用 `make verify-app`，`build` 使用 `make verify-app` 和 `make build`。`make verify-app` 已包含 `make verify` 的检查，不要在同一轮重复运行两者。

验证入口不会根据 Git diff 自动筛选文件。GitHub CI 在 PR、`workflow_dispatch` 和 push 到 `main` 时，于 GitHub 托管 runner 上执行 Linux 双架构构建：x86_64 使用 `ubuntu-latest`，aarch64 使用 `ubuntu-24.04-arm`。同一分支只保留最新一次 CI。功能分支在开 PR 前不自动跑 CI。发布工作流按版本标签触发，不同标签互不取消；npm 发布放在受保护的 `release` environment 中。推送前本机 `make doctor` 与 `make verify-app` 仍然有用。原生 x86_64 作业在 `make verify-app` 之后再运行 `make test-cli`；aarch64 作业在原生 ARM runner 上构建并做离线安装冒烟。

PASS 表示本次范围内的检查通过。foundation 阶段的 PASS 只证明工程基础；SKIP 不提供被跳过项的证据。doctor 是诊断入口。应用交付使用 `verify-app`；其报告记录 `require_app: true`，任务队列据此确认应用检查没有被跳过。文档检查只检查项目文档中的普通本地 Markdown 文件链接和清单结构，不验证远端 URL、锚点、所有 Markdown 语法或开源许可合规。

Rust 检查和 release 构建使用 `--offline --locked`，依赖准备单独执行 deps。验证入口不自动安装工具或拉取上游源码。工具查找优先使用 PATH；若 PATH 没有 cargo 且 `.cache/rust/cargo/bin/cargo` 存在，则子命令使用仓库内 CARGO_HOME/RUSTUP_HOME，无需修改 shell 配置。Rustup shim 仍可能在缺少固定工具链或 component 时尝试下载，首次准备环境应显式完成对应安装。npm 项目脚本仍可能自行联网，应保持 lint/typecheck/test/build 在本地执行且不会持续 watch。默认每个命令超时 900 秒，覆盖可使用 `python3 scripts/verify.py verify --timeout 1800`。

前端检查中 lint/typecheck/test 失败只记录各自 fail，不阻塞后续 Rust 检查（fmt/clippy/test 照常运行以保留独立证据）；只有前端 `build` 失败才将 Rust 检查记为 SKIP，因为 Rust release 需要嵌入 `web/dist`。前端 lint 以 `eslint src --max-warnings 0` 执行，与 Rust 侧 `-D warnings` 同为零容忍。

## 首次实现时接入

按 `design.md` 的实施顺序，先初始化根目录 Rust 应用与 JSON CLI；到 Web 阶段再创建 `web/`。避免为了让工程入口变绿而创建空应用或返回成功的测试脚本。

首次 Rust 实现需提交 `Cargo.toml`、`Cargo.lock`、固定到确切发行版本的 `rust-toolchain.toml`，包含 rustfmt 和 clippy components。版本在实施时按所选依赖兼容性决定。验证入口运行 fmt、clippy all-targets（warnings 视为失败）、cargo test。CI 与本机使用同一入口，发布用 release 构建。

创建 `web/` 时提交 `package.json`、`package-lock.json` 和固定 Node 版本约定，提供非交互的 lint、typecheck、test、build scripts。测试脚本执行一次后退出。前端验证最后生成 dist；成功后 Rust 编译才能读取嵌入资源。其他包管理器或目录布局变更时一起更新脚本、测试和文档。

根目录已初始化 Git，`.github/workflows/check.yml` 在 PR、手动触发和 push 到 `main` 时调用 `.github/workflows/linux.yml`。功能分支 push 不触发该工作流。检查、构建和发布作业使用 GitHub 托管 runner：x86_64 为 `ubuntu-latest`，aarch64 为 `ubuntu-24.04-arm`。各作业按 `rust-toolchain.toml` 安装固定 Rust 工具链，并缓存 cargo。x86_64 运行 deps、verify-app、build 和原生 musl 构建；aarch64 在原生 ARM runner 上构建 `aarch64-unknown-linux-musl`。`scripts/smoke_distribution.py --binary <Linux静态程序>` 在二进制架构与主机一致时校验 ELF、离线安装、版本及脱离源码后的页面/静态资源、指标、CLI 和正常退出；架构不一致时加 `--elf-only` 只检查静态 ELF。通过后保留二进制 artifact，失败时仍保留检查报告（上传显式包含 `.artifacts` 隐藏目录）。`.github/workflows/release.yml` 校验稳定版本标签，复用同一构建流程并自动创建带安装器和校验清单的 GitHub Release，详见 [分发与安装](distribution.md)。`v0.2.0` 的 [GitHub Release](https://github.com/fenfenxu/bot-vm-ops/releases/tag/v0.2.0) 已发布双架构二进制和安装器，三个 npm 包的真实 registry 安装也已验收。应用测试覆盖率、依赖审计和性能阈值后续接入，工具安装与数据库更新作为显式准备步骤。

## 测试从行为开始

| 改动区域 | 必须验证的边界 |
| --- | --- |
| collector / process | CPU 预热、计数器重置、设备消失、权限不足、PID 复用、信号前身份复核 |
| files | 读取/写入/移动两端越界、软链接替换竞态、编辑冲突、上传中断清理、大小与并发限制 |
| storage | 加权聚合、有效样本/峰值、保留期边界、清理、队列满、并行写入与查询 |
| API / WebSocket | 鉴权、CSRF/Origin、消息大小、慢客户端、断开连接后资源释放、API 404 与 SPA fallback |
| CLI / Bot | JSON schema/version、时间戳、错误码与退出状态、stdout/stderr 分离、Bot 重启与资源归属 |

单元测试使用固定时钟、样本和临时目录。系统集成测试使用隔离的 Linux 环境、临时进程与临时数据；带有真实破坏性副作用的测试单独显式执行。每个 bug 修复用旧实现会失败的回归用例证明原因，不用复制实现细节的断言增加测试数量。

Linux `/proc`、`/sys`、cgroup、信号和文件路径竞态需要 Linux 运行证据。macOS 上 cargo test 通过不证明 Linux 专项完成。跨编译也不替代目标架构实际运行。

进程列表与线程明细的边界、缓存上限和专项命令见[进程与线程验证](testing/process-threads.md)。浏览器验收检查进程行展开、收起、按需请求和手机页面宽度；非 Linux 上的线程列表使用明确标记的响应 fixture 验证展示，不替代原生 Linux 采集验收。

## 运行目录与验收工具

`tests/runtime_paths.rs` 在临时 HOME/XDG、临时服务和目录中验证配置/数据/审计路径的优先级、旧 `--token-file` 布局、安装工作目录切换后凭据和历史可读取，以及只读目录、软链接和错误文件类型。既有临时 token 服务的审计也必须留在临时目录，不能因 XDG 默认值写入真实用户目录。运行日志继续写 stderr，`--log-dir` 当前用于文件操作审计。

`serve` 从运行时配置目录读取可选的 `bots.json`。默认路径为 `$XDG_CONFIG_HOME/bot-vm-ops/bots.json`。如果未设置 `XDG_CONFIG_HOME`，路径为 `$HOME/.config/bot-vm-ops/bots.json`。使用 `--config-dir` 指定其他目录。

文件必须是 UTF-8 JSON 对象，顶层字段为 `bots` 数组。每项符合 `BotRegistry` schema，必须包含 `id`、`name`、`adapter_kind`、`working_dir` 和全部四项 `capabilities`。`match_conditions` 对象可以省略，省略时默认为空对象；对象内的字段也都可以省略。`log_root` 也可以省略。

加载器最多读取 1 MiB。`BotRegistry` 最多接受 128 个 Bot。JSON 无效、字段无效、ID 重复或出现未知字段时，`serve` 会在监听端口、创建 token 或 history 数据库、启动 collector 之前退出。文件缺失时，`serve` 使用空 registry。

`serve` 启动时读取一次文件。Linux 上随后会在阻塞线程尝试一次 Grok box 级本机发现，再把合并后的 registry 传给 API 和 collector；只有稳定主机名匹配且 `/workspace` 位于已授权文件根内时才自动注册。自动条目只保存在内存中，不覆盖同 ID 的人工配置，也不写回 `bots.json`。目录和进程佐证受有界探针与授权检查约束，缺失或不可读时报告 `unavailable`；没有稳定主机身份时不猜测 Bot ID。探测来源、降级条件和平台限制见 [Grok box 自动发现适配器](../platforms/grok-adapter.md)。修改 `bots.json` 后需重启 `serve` 才会生效。当前没有热加载或 registry 写入 API。配置中的 `id` 在服务重启后保持不变。

示例：

```json
{
  "bots": [
    {
      "id": "worker-a",
      "name": "Worker A",
      "adapter_kind": "generic",
      "working_dir": "bots/worker-a",
      "match_conditions": { "process_name": "worker-a" },
      "capabilities": {
        "process_discovery": { "status": "supported" },
        "resource_usage": { "status": "supported" },
        "logs": { "status": "unsupported", "reason": "No log source is configured" },
        "diagnostics": { "status": "unsupported", "reason": "Diagnostics are disabled for this Bot" }
      }
    }
  ]
}
```

`tests/bot_runtime.rs` 覆盖缺失、合法、损坏和超限注册表，并在临时目录启动 `serve`。临时 SQLite 数据库中的 Bot 资源样本证明 collector 收到了注册表。测试使用不会匹配真实 Bot 的进程名，空 `working_dir` 不会访问文件。

`tests/runtime_threads.rs` 验证 `serve --worker-threads` 的默认值 1、有效范围 1–8、非法值先于监听拒绝、默认 current-thread 与显式 worker pool 生效，以及 SIGTERM 后进程退出和 SQLite 完整性。doctor 在 Tokio runtime 创建前执行，其他 CLI 使用 current-thread。专项在 Darwin arm64 观察到默认服务总线程数 3、配置 3 个 worker 时总线程数 7；这些数值只对应本次临时服务场景，Linux 线程与退出行为仍需原生专项验证。

`tests/runtime_limits.rs` 用临时服务和有超时的模拟客户端验证实时连接默认上限 32、范围 1–256、非法值先于监听拒绝、未认证 401、满额即时 503、断开后名额复用及保持连接时 SIGTERM 退出。服务收到关闭信号后最多等待 HTTP 请求排空 4 秒，超时记录日志并继续停止采集和历史线程；剩余连接随服务退出关闭。测试需要确认进程退出与客户端 EOF，不能仅以关闭信号发送成功作为通过。当前专项证据来自 Darwin arm64，Linux 行为保留给原生验收。

应用的 `bot-vm-ops doctor --json` 在 API 客户端和凭据读取前检查本地能力；`make doctor` 继续用于工程环境诊断。`tests/doctor.rs` 用临时 HOME/XDG、目录权限和 socket 验证三态、有界输出、stdout/stderr/退出码、旧 token 布局，以及满连接队列和 user manager 回退。manager 连接单候选最多等待 100 ms，总等待最多 180 ms；内核目录检查实际打开读取能力，不遍历条目。macOS fixture 和本机冒烟只证明对应本机范围，Linux 内核文件系统与 socket backlog 行为仍需原生 Linux 专项证据。

性能采样器与 Linux 文件场景矩阵分别见 [固定负载采样](testing/performance.md) 和 [Linux 文件边界](testing/linux-files.md)。工具自身的 Python 回归由 `make verify` 的 test-tools 发现；临时 HTTP 服务验证性能工具拒绝重定向、不会转发凭据。fixture/非 Linux 工具测试不提供 Linux 应用行为或 24 小时稳定性证据。

### 审阅包

审阅包是本机目录，不是 R2 对象。外部过渡查看工具可单独使用，VM 控制台不调用它。

管理接口要求登录，变更操作沿用 Origin 与 CSRF：

| 方法 | 路径 | 作用 |
| --- | --- | --- |
| `POST` | `/api/admin/packs` | 登记绝对路径。正文为 `title`、`creator`、`path` |
| `GET` | `/api/admin/packs` | 列表，最多 200 条 |
| `GET` | `/api/admin/packs/{id}` | 详情 |
| `POST` | `/api/admin/packs/{id}/preview` | 申请预览。可选 `ttl_hours`（1–2160，默认 168）。未过期时沿用令牌并更新到期时间 |
| `POST` | `/api/admin/packs/{id}/revoke` | 撤销并使链接失效 |

公开读取不使用会话，凭 URL 中的令牌：

`GET /review/packs/{pack_id}/{token}/` 返回 Style 3 极简查看页（路径栏可切换浅色、深色或跟随系统（默认跟随系统；平时只显示当前项，点击后展开三个选项），偏好写入 `localStorage` 键 `bot-vm-ops.theme`，与控制台共用；无顶栏；宽屏左侧文件列表常驻展开；窄屏默认收起，点「文件」后从左侧滑出，选中文件、再次点击或按 Esc 后收起；上一个/下一个与路径面包屑）。同前缀下的其他相对路径返回包内普通文件，上限 512 MiB。没有 `Range` 的 GET/HEAD 返回 200，并带 `Accept-Ranges: bytes`；HEAD 不带正文。合法单段 `Range: bytes=`（`start-end`、`start-` 或 `-suffix`）在 GET 上返回 206、`Content-Range`、切片的 `Content-Length` 和仅该切片；同样的 HEAD 使用相同状态与头部，正文为空。多段或无法满足的 Range 返回 416 与 `Content-Range: bytes */长度`。Range 不能绕过大小上限。解析与文件管理媒体预览共用同一单段规则。软链接、`..` 和隐藏名不提供；普通文件的硬链接可以预览。超过上限返回 413，其他无法按文件打开的 `Invalid` 错误返回 400，页面正文是中文原因，而不是「链接无效或已失效」。打开查看页计一次访问。查看页 CSP 允许内联脚本和样式（`script-src 'unsafe-inline'`、`style-src 'unsafe-inline'`，以及同源图片、媒体和 `connect-src`），以便查看器拉取并播放同前缀文件。音频和视频优先使用与控制台文件预览相同的 Video.js 10.3.0 默认皮肤（`@videojs/html` 的 `video-skin` / `audio-skin`，由 `web/src/mediaPreviewRuntime.js` 挂载，播放器脚本内嵌在查看页）。控制条是 Video.js 自带的浮层：播放、进度、音量、全屏、倍速，以及自带快捷键（方向键快进快退 10 秒）。窄屏上，标题栏和「上一个 / 下一个」之间是舞台。竖屏，或画面高于这块舞台时，视频以 object-fit:contain 放进舞台，播放、进度和 ±15 叠在舞台底部，不需要滚动，也不会被底栏挡住。横屏且画面放得下时，播放器按画面比例显示，避免上下大块黑边。控制台文件预览共用同一规则，舞台是预览区本身。视频在进度条上方居中放两个 Video.js `media-seek-button`（快退/快进 15 秒），不放进底部图标栏。按住画面约 0.3 秒临时以 2 倍速播放，松开恢复原来的倍速，没有常驻按钮。拖动或悬停进度条时，皮肤自带的缩略图弹出层显示该时间点的画面；Video.js 的故事板需要现成的 VTT 精灵图，本地渐进 MP4 没有这张图，所以用第二个静音 `<video>` 按 Range 跳到指针时间，把那一帧画进皮肤的 `media-slider-thumbnail`。音频仍用 `audio-skin` 自带的 ±10 秒按钮；窄于 32rem 时皮肤会藏起它们，这里改到进度条正上方并保持可见。Shift+方向键仍再跳 15 秒。界面文案走 Video.js 的 `zh-CN` 语言包。MP3 用单段 Range 读取内嵌 ID3 封面（没有封面时用波形占位），封面在播放器上方。播放器本身用默认皮肤；页面的浅色、深色和跟随系统只改变封面区和周围背景。读取、解码或播放失败显示在播放器外的一行状态里，音频和视频各自用对应的文案。成功播出画面后清掉「不支持播放」和过期的播放拒绝；网络、解码和中断错误仍保留。视频元素里不放入那句不支持提示；「当前浏览器不支持播放此视频」只在 media.error 表示不支持、并且还没有解出画面时出现。全屏用 Video.js 自带实现（iPhone 走它的原生全屏）。`src` 在元素挂上文档之后才赋值。这段脚本和 Video.js 都单独 `try/catch`。Video.js 没有注册成功，或挂载抛错时，同一预览改用带 `controls` 的原生 `<video>` / `<audio>`（视频带 `playsinline`）。播放和下载仍然可用。下载链接使用 `?download=1`，响应是 `Content-Disposition: attachment` 和 `Content-Type: application/octet-stream`（iOS 会忽略并吞掉 `<a download>`）。桌面链接另外保留 `download` 属性。播放地址仍是 inline 和原来的媒体 MIME，Range 行为不变。共享播放器路径上的媒体元素不带原生 `controls`。焦点在播放器上时，Video.js 快捷键控制播放；焦点在播放器外时，左右方向键仍切换文件。`.md` / `.markdown` 在查看页内用内嵌的 marked 18.1.1 解析，再用 DOMPurify 3.4.17 消毒后插入预览；渲染失败时显示已转义的源码。不为此放宽包内文件响应。Video.js 与 Markdown 库都只内联在查看页，不写进包内文件。PDF 仍用 iframe。包内文件响应仍是 `script-src 'none'`，上传的 HTML 不能调用控制台接口。不带结尾斜杠的同一路径会 307 到带斜杠的查看页，相对文件地址才能落在令牌前缀下。从其他网站点开链接时允许 `Sec-Fetch-Site: cross-site`，错误的 `Origin` 仍然拒绝。

`path` 必须是已经规范化的绝对目录，位于 `BOT_REVIEW_ROOT` 或用途为文件管理的授权根之下，且不能等于该根。数据库在历史库旁边的 `review.sqlite`，权限 0600，由单独线程访问，队列上限 32。预览链接源站按 `--public-base`、`BOT_REVIEW_PUBLIC_BASE`、`--web-origin` 选择；都未设置时使用申请预览时的请求 Host，否则回退为相对路径。隧道主机名须通过 `serve --web-origin` 进入允许的 Host 列表。

`cargo test --offline --locked --test review_api` 用临时目录验证登记、预览、文件读取、访问计数和撤销。

### 本机 MCP stdio（入口已禁用）

产品对外不提供 MCP。`bot-vm-ops mcp` 仍可被 clap 解析，但在进入传输前固定失败并提示改用 JSON CLI / Skill；不启动 stdio 会话、不连接本机 `serve`、不开监听端口。`src/mcp/` 与底层传输测试暂时保留，便于后续决定删除或恢复；对外文档与官网不再描述该入口。

专项命令：`sh scripts/cargo.sh test --offline --locked --test mcp_process` 证明 CLI 入口拒绝启用；`sh scripts/cargo.sh test --offline --locked --test mcp_transport` 覆盖保留模块的传输边界。非零退出、出现失败用例或汇总为零测试均不算通过。公共验收由集成后的 `make verify-app` 完成。

### Bot 日志与诊断 HTTP 接口

两个只读接口复用启动时的 registry、文件授权根和历史 SQLite worker，不启动额外采集器，也不执行 Bot 命令或修复操作。路由与错误映射见 [API 实现](../../src/api.rs)，查询类型与能力检查见 [Bot 应用服务](../../src/bot/service.rs)。`bot_id` 是已登记的 ID，只允许 1–64 字节 ASCII 字母、数字、`-`、`_`。

上面的配置示例为此 Bot 关闭日志和诊断能力。启用日志需要将 `capabilities.logs` 设为 `{ "status": "supported" }`，配置 `log_root`，并为服务设置 `--file-root`。例如 `"log_root": "bots/worker-a/logs"` 相对于文件授权根，查询 `path=app.log` 就读取其下的 `app.log`。启用诊断需要将 `capabilities.diagnostics` 设为 `{ "status": "supported" }`，结果依据对应 Bot 的资源历史。没有样本仍可得到说明证据不足的成功响应。Grok 自动发现条目当前将两项能力标为 `unsupported`，不会自动开放平台日志，详见 [Grok box 自动发现适配器](../platforms/grok-adapter.md)。修改配置后需重启服务。

#### 读取日志

`GET /api/bots/{bot_id}/logs` 的参数如下。未知参数、缺少 `path`、重复字段或不能解析的数值返回 `400 invalid_query`；已解析的行数、字节数或时间顺序无效时返回 `400 invalid_path`。

| 参数 | 默认值 | 有效范围与含义 |
| --- | --- | --- |
| `path` | 必填 | 相对于该 Bot 的 `log_root` 的普通文件路径；单个路径及拼接后的授权根相对路径各最多 2048 字节 |
| `tail_lines` | `200` | `1–1000`，返回最新的匹配行 |
| `max_bytes` | `262144`，256 KiB | `1–1048576`，最多 1 MiB；只累计返回行文本的 UTF-8 字节，不含换行或 JSON 开销 |
| `since_unix_ms` | 无下界 | 可选 `u64` Unix 毫秒时间戳，包含下界 |
| `until_unix_ms` | 无上界 | 可选 `u64` Unix 毫秒时间戳，包含上界；两者同时提供时须 `since_unix_ms <= until_unix_ms` |

路径拒绝绝对路径、`..`、反斜杠、NUL、保留目录、服务凭据及审计路径。目录逐层以 no-follow 方式打开，文件拒绝软链接、特殊文件和多硬链接文件。即使其他 Bot 的目录位于同一授权根，`path` 也不能越出本 Bot 的 `log_root`。具体检查和结果字段见 [有界日志读取](../../src/bot/logs.rs) 与 [文件授权实现](../../src/files.rs)。

读取器从打开文件时的末尾向前最多扫描 4 MiB，缓冲块为 16 KiB。超过 64 KiB 的单行会被省略，不会拆成多行返回。时间过滤识别行首 RFC3339、整数 Unix 秒或毫秒，以及 JSON `time`、`timestamp` 字段；开启任一时间边界后，无可识别时间戳的行会被跳过。过滤只覆盖扫描范围，不搜索整个文件，也没有历史保留期或未来时间限制。

成功响应为 `{"schema_version":1,"data":{...}}`。`data.lines` 按文件中的先后顺序返回，每项含 `text` 和可为 `null` 的 `timestamp_unix_ms`，不按时间戳重新排序。`returned_bytes` 是文本字节数，`scanned_bytes` 是实际扫描字节数，`source_file_bytes` 是打开时的文件大小。`truncated` 表示行数、字节数、扫描范围或过长行造成省略；时间过滤跳过的行不单独触发该标记。`omitted_long_lines` 和 `skipped_without_timestamp` 分别计数过长行和被时间过滤跳过的无时间戳行。`rotated` 表示读完时路径已不指向打开的文件；仍返回已打开文件的内容。`appended_during_read` 表示文件在读取期间增长，本次不追读新增部分。

#### 诊断资源历史

`GET /api/bots/{bot_id}/diagnose` 使用与 `GET /api/bots/{bot_id}/history` 相同的查询类型和校验。

| 参数 | 默认值 | 有效范围与含义 |
| --- | --- | --- |
| `from` | `0` | `u64` Unix 毫秒时间戳，历史查询包含下界；实际请求需指定当前保留期内的起点 |
| `to` | `0` | `u64` Unix 毫秒时间戳，历史查询不含上界；须 `from < to <= i64::MAX`，最多比服务当前时间晚 60 秒 |
| `limit` | `1000` | `1–2000`，最多读取的资源样本数；另有最多 512 条关联事件的查询上限 |

范围最多 365 天，同时不能超过服务配置的历史保留天数，`from` 也不能早于当前保留期。默认保留 30 天。省略所有参数会因 `from == to == 0` 返回 `400 invalid_query`，不会自动选择最近窗口。未知或重复字段、数值解析失败、窗口或 `limit` 越界也返回该错误。查询按时间升序取样，达到 `limit` 后保留较早样本并标记截断；上限不是聚合后的点数。校验见 [BotHistoryQuery](../../src/history.rs)。

成功响应的 `data` 为 [BotDiagnosisResult](../../src/bot/diagnose.rs)，含 `bot_id`、`analyzed_at_unix_ms`、`analysis_window`、可为 `null` 的 `observed_window`、`sample_interval_ms`、`input_truncated`、`output_truncated`、`rules`、`findings` 和 `unavailable_metrics`。分析窗口的终点裁到诊断时的当前时间，观测窗口仅覆盖有效且已关联的样本。规则返回指标语义和阈值；发现类型包括持续内存增长、内存限额压力、CPU 峰值、进程重启和证据不足。每个发现含 `kind`、`severity`、证据和可为 `null` 的 `window`、`threshold`，最多 5 个发现，重启证据最多 4 项，不可用指标最多 16 项。资源历史采样间隔为 30 秒。cgroup 不可读、无限额、无进程身份、样本不足或历史截断会明确反映在结果中，不能将缺失证据当作健康结论。诊断只解释已有历史，macOS fixture 不证明 Linux cgroup 采集或真实 Bot 诊断已通过。

#### 鉴权、限额与读取审计

两个接口使用共享的 [会话鉴权](../../src/session.rs)。命令行请求提供 `Authorization: Bearer <token>`，浏览器使用有效会话 Cookie。未认证通常返回 `401 unauthorized`。GET 不要求 CSRF token。非导航请求若携带 `Origin`，必须唯一且与配置的 `web_origin` 完全一致，Bearer 请求也遵守此检查。`Host` 若存在须匹配监听地址或 Web Origin 的 authority；重复 Host 或不在允许列表中的 Host 得到 `403 invalid_origin`（未带 Host 头时不因该项拒绝）。非导航请求的 `Sec-Fetch-Site: cross-site` 同样得到 `403 invalid_origin`。顶层文档导航在 Host 已唯一且属于允许列表时，不会仅因跨站 `Sec-Fetch-Site`，或因 Origin 缺失、为字面量 `null`、或为外来源（例如 Cloudflare Access 登录页）被拒绝：方法须为 GET 或 HEAD，`Sec-Fetch-Mode` 为 `navigate` 或缺失，`Sec-Fetch-Dest` 为 `document` 或缺失，且不能是 `cors`、`empty`、fetch/XHR 或 WebSocket。两个 Fetch Metadata 头都缺失时，只有控制台文档（`/`、`/processes`、`/files`、`/history`、`/bots`、`/review-packs`）按这种导航处理，`/api/*` 仍拒绝外来 Origin。`/__preview/` 与 `/review/packs/` 维持原有例外。变更请求仍要求有效 Origin 与 CSRF。省略 Origin 的命令行请求仍需有效凭据。正常经过 browser guard 的响应带 `Cache-Control: no-store`。

两个接口共用 4 个读取名额，包括等待审计持久化的时间。名额满时立即返回 `429 bot_evidence_busy`，不排队；此拒绝发生在鉴权和创建审计事件之前。日志另外占用文件服务共用的 4 个操作名额，满额返回 `429 file_busy`。诊断复用历史服务的 4 个查询名额及 64 条命令队列，满额返回 `429 history_busy`；历史查询等待 3 秒超时也映射为该错误。各层上限相互独立，不能据此推断一定能同时成功处理 4 个请求。

读取监督任务先持久化 `attempt`，再给内部请求处理 3 秒预算，超时返回 `408 bot_evidence_timeout`。该预算不包含开始和结束的审计持久化等待，每次审计提交还可能等待最多 3 秒及阻塞线程调度，所以它不是端到端响应时限。请求 future 取消时，监督任务继续写入 `failure`，原因是 `cancelled`，结束后释放读取名额；超时的原因是 `timeout`。取消或超时会丢弃内部请求 future，日志 worker 在块间检查取消位后退出并释放文件名额，已开始的阻塞 I/O 无法立即强制中断。已入队且尚未开始的历史查询在接收端关闭后跳过；已执行的 SQLite 查询和已启动的诊断阻塞任务仍可能完成。客户端断开不保证 HTTP 服务立即取消请求 future。

HTTP 读取审计写入 `operation_audit`，operation 为 `download`，使用同一 correlation ID 记录 `attempt` 与终态。审计包含时间、规范化的 `/api/bots/{id}/logs` 或 `/diagnose` 路径、actor 和结果，不保存查询字符串、凭据、日志正文或诊断内容。无效 ID 记为 `invalid`；actor 为 `cli`、`web` 或 `anonymous`。成功记 `success`；401、403、404 等客户端拒绝记 `denied`；429、408 和服务错误记 `failure`。终态的 `destination` 保存 `http_<状态码>`、`cancelled` 或 `timeout`。日志成功读取还会由文件服务写入独立的 `read_log` 成功事件，包含授权根内的相对文件路径，同样不含正文。审计共用 SQLite 的最新 50,000 条保留上限，不保证无限期保留。

开始审计无法持久化时不执行读取，结束审计失败时不交付证据，统一返回 `503 audit_unavailable`。因此审计故障也可能覆盖本应返回的鉴权或业务错误，审计不可用时不能保证有完整的 attempt/终态事件对。

下表补充业务错误。错误响应为 `{"schema_version":1,"error":{"code":"...","message":"..."}}`，message 说明具体原因。

| HTTP 与 code | 条件 |
| --- | --- |
| `400 invalid_query` | Bot ID 或查询结构无效；诊断窗口或样本上限无效 |
| `400 invalid_path` | 已解析的日志读取选项无效，或路径不符合文件服务约束 |
| `403 protected_path` / `hard_link_denied` / `file_permission_denied` | 保留路径、多硬链接或操作系统权限拒绝 |
| `404 bot_not_found` / `file_not_found` | Bot 未登记或日志文件、目录不存在 |
| `409 log_changed_during_read` | 已打开日志在扫描期间被截短，读取遇到提前 EOF |
| `503 bot_evidence_unavailable` | 对应 capability 不支持、缺少 `log_root`、文件服务不可用或诊断 worker 失败 |
| `503 history_unavailable` | 历史 worker、通道或存储不可用 |
| `500 log_worker_failed` | 日志阻塞 worker 异常结束 |
| `400` 或 `500 file_operation_failed`，以及 `409 file_conflict` | 文件系统错误按 [FileError 映射](../../src/files.rs) 返回；软链接拒绝的具体错误也取决于系统错误类型 |

#### 请求示例与专项验证

以下请求假定已经登记 `worker-a`、启用相应 capability，并在其 `log_root` 下提供测试用 `app.log`。`BOT_VM_TOKEN` 由本地环境提供，示例不含实际凭据；`BOT_VM_API_BASE` 可覆盖默认回环地址。Python 3 只用于生成当前时间窗口，不读取用户文件。curl 非零退出表示 HTTP 或传输失败；成功响应仍需检查 `truncated`、`unavailable_metrics` 和发现内容。

```sh
set -eu
: "${BOT_VM_TOKEN:?请先在本地环境设置管理 token}"
bot_api_base=${BOT_VM_API_BASE:-http://127.0.0.1:9876}
curl --fail-with-body --get "$bot_api_base/api/bots/worker-a/logs" \
  --header "Authorization: Bearer $BOT_VM_TOKEN" \
  --data-urlencode 'path=app.log' \
  --data-urlencode 'tail_lines=200' \
  --data-urlencode 'max_bytes=262144'

bot_to_ms=$(python3 -c 'import time; print(time.time_ns() // 1_000_000)')
bot_from_ms=$((bot_to_ms - 300000))
curl --fail-with-body --get "$bot_api_base/api/bots/worker-a/diagnose" \
  --header "Authorization: Bearer $BOT_VM_TOKEN" \
  --data-urlencode "from=$bot_from_ms" \
  --data-urlencode "to=$bot_to_ms" \
  --data-urlencode 'limit=1000'
```

专项命令为 `sh scripts/cargo.sh test --offline --locked --test bot_evidence_api`，非零退出或未实际执行测试均不算通过。它使用临时目录、模拟 registry、历史样本及临时 HTTP 服务，覆盖响应上限、错误、鉴权、Origin 和无内容审计。`sh scripts/cargo.sh test --offline --locked --lib api::bot_evidence_tests` 覆盖监督任务的取消、超时与名额释放，非零退出或零测试均不算通过。Linux 的目录竞态、权限及 cgroup 行为仍须原生 Linux 验收。

## 历史存储验收

当前已交付范围、schema/队列边界和各平台证据见[历史基础能力核对](testing/history-baseline.md)。`tests/history_contract.rs` 使用临时 SQLite 验证 CPU、内存、Swap、负载、重复查询和 worker 重开后的读回；真实临时服务重启与 CLI 另有定向证据。后续历史任务沿用已有聚合、保留和 UI，聚焦迁移、故障/边界验证及设备/进程扩展。

当前 SQLite `user_version` 为 v4，`application_id=0x42564f50`。新库在一个事务中创建 `system_history`、`process_history`，并写入 application ID 与 v2 版本；随后的事务创建 `operation_audit` 及其 `(correlation_id, sequence)` 索引，并将版本更新为 v4。v1→v2 在事务中重建 `system_history`，为 `data` 增加 `json_valid(data)` 约束，同时保留原字段、主键和 16 KiB 长度限制；失败会回滚。v2→v3 在同一事务中创建审计表和索引、更新版本。v3→v4 在同一事务中通过 `ALTER TABLE` 为 `operation_audit` 添加 `actor` 列、更新版本。打开旧 v2 库时也会事务性补建缺失的 `process_history` 表。服务只接受匹配 application ID 且版本为 1–4 的数据库，未来版本或不匹配的标识会被拒绝。集成服务把文件操作的时间、关联 ID、操作、路径、可选目标和结果写入 `operation_audit`，不保存文件内容；应用校验关联 ID、操作和结果非空，并将关联 ID 限为 64 字节、操作 32 字节、路径和目标各 2048 字节、结果 16 字节。审计插入和删除超出最新 50,000 条范围的行在同一事务中完成，写入复用历史 SQLite worker。`tests/storage_migrations.rs` 覆盖旧行保留、重开、非法 JSON 回滚、并发写入器拒绝、未来版本和大库升级；`src/history.rs` 的测试子进程执行真实 Rust 迁移，在换表后未提交阶段被终止，验证原 schema/版本/数据恢复。暂停 hook 只存在于测试构建。

v1→v2 换表期间页面上限为 131,328 页（4 KiB 页约 513 MiB）；完成后必要时 checkpoint/VACUUM 压实，再检查页数并恢复 writer 的 65,536 页最终上限。v3 重开也会恢复提交后尚未压实的窗口。该上限只约束数据库页面，WAL 与 VACUUM 临时文件需要额外磁盘空间；v1→v2 迁移没有采样/查询的 750 ms VM 时间预算，大库升级可能增加启动耗时。大库回归用 8,500 条最大长度合法 JSON 行证明原页面上限会触发 SQLITE_FULL、真实迁移成功且压实后页数受限。证据目前仅来自 macOS arm64，Linux 与真实慢盘/写满行为仍需专项验证。

`src/history.rs` 的行为测试使用固定样本与临时 SQLite 数据库，检查缺失指标、按有效样本数加权、保留峰值、结果点数上限、四层保留期限、缩短保存期清理、服务重启后的读取与重复写入去重、队列/查询并发上限，以及软链接、权限和重复写入器拒绝。API 测试检查鉴权、查询边界及采集器未就绪时仍能读取历史；CLI 通过真实临时服务查询落盘数据。前端测试检查加权摘要及缺失窗口的曲线断点。浏览器工具复测刷新恢复、时间预设、自定义空范围、非法起止时间以及桌面/390px 手机显示。

H04 的 SQLite 测试固定本次 `now`，以 12 小时、2 天、14 天和 45 天的数据实际查询 10 秒、1 分钟、5 分钟、1 小时层；数据库保留 60 天。每层用独立原始样本期望检查不等有效样本数的加权均值、峰值、总数/指标有效数、unavailable 与有效零值、稀疏首尾完整窗口和重复写幂等；另验证 24 小时、7 天、30 天切换点前后各 10 秒的实际选层。跨 UTC 日用例验证完整桶窗有序唯一；`tests/history_rollup.rs` 验证公共服务的乱序/回拨、刷新稳定性及重启重放。当前算法通过这些场景，本卡没有修改生产聚合算法；证据限 macOS arm64。

SQLite 由独立线程拥有，64 条有界队列处理每 10 秒采样和最多 4 个查询；4 层桶在同一事务更新。查询最多扫描 11000 个源桶并返回最多 2000 点；SQLite VM 通过 progress handler 设置 750 ms 时间预算，锁等待 250 ms，调用方等待最多 3 秒。数据库页面上限 256 MiB，页缓存约 2 MiB；WAL 每 256 页自动 checkpoint，每分钟分批清理、有界回收页并执行 PASSIVE checkpoint，正常停止时请求截断 WAL。上述是配置边界，实际 RSS、WAL 峰值、磁盘写满/只读、慢磁盘与至少 24 小时并发写入/查询仍需 Linux 实测。

`tests/storage_queue.rs` 通过临时 SQLite writer 锁和失败触发器验证队列满、恢复、写错误及关闭批次；写错误或 worker 失败时查询明确返回 Unavailable，不能伪报成功空数据。`HistoryService::dropped_samples()` 与 `rejected_queries()` 提供应用服务层累计计数，查询拒绝数由调用方统一记录一次，尚未加入 HTTP 响应或前端展示。

关闭先以同一个原子的关闭位与活动提交计数禁止新准入，再等待已准入的非阻塞发送完成。worker 对已接受队列共用 1.5 秒排空预算，未完成写入增加丢样数，并使显式 `stop()` 返回错误；待执行查询返回 Unavailable。`stop()` 与 Drop 从发出停止请求前计时，最多等待 worker 3 秒；超时会脱离等待句柄，`stop()` 返回明确失败。操作系统不可中断的磁盘 I/O 无法强制取消，超时返回不证明后台线程已结束。停止路径和 worker 不依赖同步 stderr 日志完成，record 的首次丢样日志在释放提交许可后输出。测试构建中的实际子进程覆盖满 stderr 管道下 stop/Drop 返回、关闭前已准入的延迟写入落库、关闭/超时排空查询精确计数一次及 worker panic。上述行为证据目前限 macOS arm64。

## 发布与性能验收：待应用具备能力后自动化

分发工具的已实现范围、安装命令、打包入口和发布前置条件见 [分发与安装](distribution.md)。`make verify` 的 test-tools 会发现安装器和 npm 回归测试；打包脚本只准备本地产物，不替代应用构建、Linux 实测或正式发布。npm 测试缺少 Node/npm 时明确 SKIP，不算 npm 渠道通过。

`tests/test_npm_release.py` 验证发布冲突先于上传失败、平台包可获取后才发布入口包、重试幂等以及 npm 更新的 prefix、参数、JSON 和失败边界。发布后 registry 可见性检查按 10 秒间隔轮询最多 6 分钟，覆盖 npm 实测 1–3 分钟的传播延迟；超时仍按失败处理并可安全重试。`scripts/smoke_npm.py` 在原生 Linux 以真实 npm 和临时 registry 验证两个包版本间的升级、当前原生服务运行、重装和卸载保留外部数据；旧版本 fixture 仅修改包元数据，使用当前二进制，不代表历史版本应用验收。加 `--public-registry` 从真实 registry 安装；加 `--previous-version X.Y.Z` 可验证真实已发布版本升级。发布后两个架构的 registry 验收成功才公开 GitHub Release。npm 首次建包和 trusted publisher 配置见分发文档。

已提供 `scripts/smoke_monitor.py` 的临时服务/CLI/资源短测，以及 `scripts/browser_smoke.cjs` 的单文件页面验收；这两项需要显式运行，不包含在默认 verify 中，报告分别写入 `.artifacts/monitor/`、`.artifacts/browser/`。浏览器验收依赖 `web` 开发依赖中的 Playwright；在 `web/` 执行 `npm ci` 安装依赖，再执行 `npx playwright install chromium` 安装浏览器，或设置 `BOT_VM_BROWSER_CHANNEL=chrome` 使用本机 Chrome，然后运行 `npm run browser-smoke`。缺少 Playwright 或浏览器时不得把该项视为通过。构建产物已具备内嵌页面，静态资源目录变化通过 build.rs 触发 Rust 重编译。

`make e2e`（或 `npm --prefix web run e2e`）是独立的端到端套件：先构建前端和 host release（输出在 `target/e2e`，避免和 musl 检查抢同一个 `target/`），再安装 Chromium，然后由 Playwright 启动一套隔离服务。服务使用临时的 0700 配置/数据/日志/文件根、空闲回环端口和对应的 `--web-origin`，不使用 `/workspace/bot-vm-ops` 或端口 9876。用例在 `web/e2e/`，覆盖登录与 CSRF 退出、实时总览、历史曲线、进程线程与仅针对测试子进程的 TERM、文件管理、预览与 Range 206、夹具 Bot、审阅包公开页、主题和 375px 窄屏。失败保留 trace 和截图；结束后把简短 JSON/HTML 写到 `.artifacts/e2e/`。前置条件与单文件冒烟相同：Node 22、Rust、C 编译器、`ffmpeg`（生成预览用的短视频）。`BOT_VM_E2E_SKIP_BUILD=1` 可跳过构建。CI 在 `check.yml` 的 `e2e` 作业里跑，使用 `ubuntu-latest`，并上传 `.artifacts/e2e/`。该项不计入 `make verify-app`。

实时总览使用当前 WebSocket 连接的最近 60 秒数据，最多缓存 512 个系统快照；每张指标卡把当前值与趋势放在一起，覆盖 CPU、内存、Swap、进程数、网络收发及磁盘读写。`web/src/live.test.ts` 和 `metrics.test.ts` 覆盖按时间滚动、缓存上限、过期/重复样本、Swap 缺值与零值、进程样本独立节奏、独立网卡、磁盘采样时间以及零值与缺失值。浏览器验收确认六张趋势卡片渲染，等待 CPU 曲线累计真实样本，切换可用的网卡和磁盘选项，并检查 macOS 对磁盘 I/O 显示明确不支持；这不提供 Linux 磁盘采集证据。独立 WebSocket fixture 验证完整一分钟的 I/O 曲线、进程曲线只包含七个不同的 10 秒快照、零速率、单方向缺值、持续缺少速率计数的提示，以及断线超过一分钟后切回总览时旧样本不会重现；fixture 不代表真实磁盘采集。网络首次速率需要连续采样基线，持续不可用也会单独说明；历史时间范围与持久历史仍在历史监控页验证。

文件管理的行为用例位于 `tests/files.rs` 和 `tests/cli.rs`，使用临时根目录验证路径越界、软链接替换、硬链接、版本冲突、非覆盖移动、流式传输/中断清理、大小/并发/遍历上限、鉴权/CSRF 和 CLI 确认。浏览器工具在独立临时目录中启动带 `--file-root` 的服务，实际上传、CodeMirror 编辑、下载、移动、删除、新建及目录导航；文件树还验证按需加载多级目录、方向键展开、内联编辑、切换视图保留未保存内容、丢弃修改确认、保存快捷键、对非当前目录文件执行右键操作及收起目录。进程页验收通过隔离服务的名称、PID、状态和用户 ID 检查搜索，并点击 CPU、内存表头验证升降序、可访问排序状态及实际行顺序。`tests/api.rs` 用固定进程样本覆盖分页前筛选和排序、大小写、空查询、无匹配、旧 `name` 参数兼容、查询上限与不可用 CPU 始终排末。手机场景使用 Playwright Pixel 7 Android Chrome 设备配置，验证触控登录和导航、历史图表、进程搜索与排序、文件上传/编辑保存/下载/重命名/删除/新建/目录导航、退出登录、页面横向溢出及进程表格内部横向滚动，并保存截图；这是桌面 Chrome 的移动设备模拟，不等于实体 Android 或 iOS 浏览器实测。验收数据使用临时目录，不修改用户文件。Linux 运行、不同权限和慢客户端长测仍需实际环境，macOS 测试不能替代。

`scripts/build_linux.sh` 使用目标 musl C 编译器编译 bundled SQLite，生成 musl 静态产物并检查两个目标的代码；CI 对每个矩阵目标调用 `--target x86_64-unknown-linux-musl` 或 `--target aarch64-unknown-linux-musl`，分别在 `ubuntu-latest` 与 `ubuntu-24.04-arm` 上执行。无参数仍顺序构建两种架构。x86_64 使用 `musl-gcc` 或 `x86_64-linux-musl-gcc`；aarch64 使用 `aarch64-linux-musl-gcc`。编译器准备方式见 [分发与安装](distribution.md)。也可以显式设置 `CC_x86_64_unknown_linux_musl` / `CC_aarch64_unknown_linux_musl`，必要时设置目标 AR。缺少目标 C 编译器时脚本明确失败。跨编译日志和 ELF 检查只证明构建，不证明该架构上的 Linux 运行。以下场景中的 24 小时运行、Linux 双架构实测及历史存储、文件操作的目标环境专项验收仍待完成。

1. 在临时目录启动 release 二进制，默认监听 127.0.0.1。验证 CLI JSON、错误退出码和日志流，服务退出后无残留任务或文件句柄。
2. Web 接入后将二进制复制到脱离源码、web/dist 的目录，在没有 Node 的环境验证页面、静态资源、API 与鉴权；验证单文件交付。
3. 固定 CPU/RAM、内核、进程数量、测试目录、采样间隔与客户端数；记录版本、构建配置、运行时间和负载定义。测量 RSS/PSS、单核 CPU、FD、线程、延迟与 DB/WAL 增长，原始样本与汇总一起保留。
4. 分别测预热后空闲、实时监控、历史查询、大文件流式传输和慢客户端；对照 design.md 的资源目标。有偏差就记录来源并优化，避免调整测试负载掩盖回归。
5. 至少 24 小时持续运行观察趋势，分别在 Linux x86_64 / aarch64 实际验证。短时采样与一次构建都不能证明长期稳定性。

## Skills 的位置

本仓库直接提供命令作为 agent 和人的共同入口，不复制机器上所有 skills。仓库另安装了 pstack 的 54 个项目开发 skills，位于 `.agents/skills/`；来源、安装版本、许可证及更新说明见 [pstack skills](../skills/pstack.md)，安装器生成的 `skills-lock.json` 记录各 skill 的来源和内容哈希。`verify-bot-vm-ops` 为本地浏览器验收 skill。可供后续 Cursor 代理使用的项目技能在 `.cursor/skills/verify-bot-vm-ops/`（隔离启动并驱动 Web 控制台）和 `.cursor/skills/verify-login-lockout/`（对 `src/session.rs` 的登录锁定做有界检查）。`scripts/browser_smoke.cjs` 仍是独立浏览器冒烟，不代替这两项技能。面向 Bot VM Ops CLI 用户的可分发 Skill 位于 `skills/bot-vm-ops/`，通过 `npx skills add fenfenxu/bot-vm-ops --skill bot-vm-ops` 安装；用户入口和安装条件见 [README](../../README.md)。review-pack 技能不在本仓库，测试钉住的文本在 `tests/fixtures/review-pack-SKILL.md`。这两份用法技能的指令、漂移和隔离场景由 `make test-skills` 执行，覆盖矩阵见 [用法技能测试](testing/skills-test-plan.md)。CI 在 x86_64 GitHub 托管 runner 上于 `make verify-app` 之后再跑一次该专项入口。所有仓库 skills 均服从 `AGENTS.md`、`design.md` 和工程验收约定。

## 完成标准

完成度以本地代码和验证报告为准。应用交付运行 `make verify-app`；产物交付再运行 `make build`。
