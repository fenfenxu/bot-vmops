# 更新说明

产品站 changelog 页的中文正文。结构与根目录 `CHANGELOG.md` 对齐；Release 与英文源文仍以 `CHANGELOG.md` 为准。

## 0.3.8 - 2026-11-07

### 修复

- 审阅包在 Media Chrome 未升级时仍可播放，并让 iPhone Safari 的下载和全屏可用。内联库抛错，或 `media-controller` / `media-play-button` 没有升级时，查看器改用原生 `controls`（视频带 `playsinline`）和同一下载链接。标准 Fullscreen API 不可用时，全屏调用 `video.webkitEnterFullscreen()`；`requestFullscreen` 被拒绝时同样回退。下载链接请求 `?download=1`（`Content-Disposition: attachment`，`Content-Type: application/octet-stream`）。播放地址仍是 inline 和原来的媒体 MIME，Range 行为不变。桌面链接另带 `download` 属性；iOS Safari 不带，因为该属性会吞掉点击。
- 本机审阅包文件支持单段 Range，Style 3 查看器可以播放较大的 MP4。无 `Range` 的 GET/HEAD 仍为 200，并带 `Accept-Ranges: bytes`（HEAD 无正文）。合法单段 `Range` 返回 206、`Content-Range` 和对应切片。多段或无法满足的 Range 返回 416，`Content-Range` 为 `bytes */长度`。播放响应仍保持原来的 CSP、inline Content-Disposition 和媒体 MIME。硬链接和 512 MiB 上限不变。

### 变更

- 视频预览在进度条上方居中放 Video.js 的 ±15 秒按钮，电脑和手机都一样。按住画面以 2 倍速播放，松开恢复原来的速度。拖动进度条时，皮肤自带的缩略图显示该时间点的画面；本地 MP4 没有精灵图，所以用第二路静音视频按 Range 取这一帧。窄屏音频仍显示皮肤自带的 ±10 秒按钮，并放在进度条上方。
- 审阅包和控制台的音视频改为 Video.js 10.3.0 默认皮肤（`video-skin` / `audio-skin`），不再使用自制控制条和 Media Chrome。播放、进度、音量、全屏和倍速用库自带控件。方向键快进快退 10 秒，Shift+方向键为 15 秒。中文文案来自 Video.js 的 `zh-CN` 语言包。MP3 封面仍在音频播放器上方。挂载失败时仍退回原生 `controls`。播放器脚本内嵌在查看页；包内文件 CSP 仍是 `script-src 'none'`。
- 停用产品入口 `bot-vm-ops mcp`：子命令仍可解析，但在打开 stdio 传输前退出，并提示改用 JSON CLI 或 Agent Skill。MCP 实现代码暂留，待后续删除或恢复。
- 从对外产品站（`site/`）与 README 用法说明中移除 MCP，营销文案不再把它写成已支持能力。

### 功能

- 快速开始 For Agent 路径提供一键复制 Prompt（装 CLI → 装 Skill → 按 Skill Setup 启用）；`skills/bot-vm-ops/SKILL.md` 新增 Setup 节承载启服务与探活。
- 产品站更新页提供中英正文：英文来自 `CHANGELOG.md`，中文来自 `CHANGELOG.zh-CN.md`；`make site` 校验版本窗口一致，`site/i18n.js` 随语言切换显示。快速开始/产品页残留文案（文档句、架构示意、Star CTA）全部纳入词条。
- 控制台 i18n 扩展到审计、Bot、审阅包、文件管理对话框/编辑器/根目录、文件树、预览与图表。
- 产品站（`site/i18n.js`，共用 `bot-vm-ops.locale`）与内嵌 Vue 控制台（`vue-i18n`，登录页与侧栏可切换）支持 zh-CN / en。浏览器冒烟测试强制 zh-CN，保证中文角色断言稳定。
- 新增对外产品介绍站 `site/`（首页、产品、快速开始、更新说明），由 `make site` / `scripts/build_site.py` 根据 `Cargo.toml` 与 `CHANGELOG.md` 构建，与内嵌控制台 `web/` 分离。GitHub Pages 工作流可部署 `site/dist`。
- 文件管理支持 MP3、M4A、AAC、WAV、OGG/OGA/Opus 和 FLAC 音频预览。音频与视频使用 Video.js 10 默认皮肤（播放、进度、音量、倍速、全屏），并在库自带的 10 秒快进快退上保留 Shift+方向键 15 秒；媒体读取继续使用签名校验与字节范围流式传输。

## 0.3.7 - 2026-11-01

### 安全

- 保护服务自身凭据与运行时文件，使其对所有授权根不可达。启动 `--file-root` 与 `roots.json` 中的根共用拒绝列表，覆盖 token、历史库、data/log/config 目录及安装目录，避免第二根读到 `data/token`、`data/tunnel-token` 或 `run.sh`。等于或位于这些运行时路径内的根在启动与热加载时会被忽略。
- HTML 运行时预览强制 `sandbox allow-scripts` 与 `Cross-Origin-Opener-Policy: same-origin`，SVG 预览保持惰性，直接打开预览 URL 不再以面板源运行。
- 每次浏览器登录尝试（成功、无效 token、限流）写入操作审计并记录客户端地址；15 分钟内失败 5 次则锁定该客户端 15 分钟（`429` + `Retry-After`）。限流信任单个 `CF-Connecting-IP`，否则回退到共享 `local` 桶，最多跟踪 4096 个客户端。

### 功能

- 本机审阅包 Style 3 查看器用 Media Chrome 4.2.1 播放音视频。官方 esbuild IIFE 内联进查看页，将 `<audio>` / `<video>` 换成 Media Chrome 控制条（播放、时间、进度、音量，视频含全屏）。关闭原生 `controls`，不再并排显示浏览器控件。包内文件响应仍为 `script-src 'none'`，库不进入包内 HTML。下载、Markdown 预览与双击防护保留；方向键仍可切换文件。
- 新增本机审阅包页面。包是运行 bot-vm-ops 的机器上的目录，登记在 `review.sqlite`，由本进程在 `/review/packs/{id}/{token}/` 提供。公开查看页对齐 Style 3（无顶栏；桌面左侧栏+预览；手机文件列表默认收起；上一个/下一个、路径面包屑，以及图/音/视/Markdown/HTML/PDF/文本）。查看页允许内联脚本与样式；包文件响应保持 `script-src 'none'`。无尾斜杠的 URL 会重定向到带斜杠形式。控制台可登记目录、签发或续期预览链接、打开与撤销。打开查看页计访问次数。文件不上传到 R2。设置 `BOT_REVIEW_ROOT` 和/或授权文件根，并把 `BOT_REVIEW_PUBLIC_BASE` 设为预览链接要使用的源站。

### 修复

- 本机审阅包可提供硬链接普通文件，单文件预览上限由 64 MiB 提到 512 MiB。超限返回 HTTP 413 并在页面给出中文原因；其他打开失败的 `Invalid` 返回 HTTP 400 与具体信息。二者以前都是笼统的「链接无效或已失效」404。符号链接、目录与路径检查不变。文件管理上传下载仍为 64 MiB。
- Style 3 查看器渲染 Markdown：`.md` / `.markdown` 用 marked 18.1.1 解析，经 DOMPurify 3.4.17 消毒后插入，标题/列表/链接/代码显示为 HTML。去掉不安全标签、内联处理器与非包内 URL；失败时显示转义源文。包文件仍为 `text/plain` 且 `script-src 'none'`。PDF 预览不变。
- 禁止 Style 3 查看器在双击/双触时放大。图片预览不再在单击时切换缩放布局：双击的第一下会放大，回流可能让指针离开图片导致第二下无法缩回。页面现用 `touch-action: manipulation`，并在音视频与表单控件外取消双击默认行为。捏合缩放与浏览器/系统缩放仍可用；侧栏、抽屉与移动导航不变。
- 修复 SIGHUP 重载根目录时丢掉启动 `--file-root`、且新加根未带保护列表的问题；启动根在重载后仍可见并锁定。

## 0.3.6 - 2026-10-20

### 修复

- 修复 Grok 按 agent 发现丢掉所有 `DISPLAY` 匹配：真实 `~/.sand-window-assignments.json` 把窗口存成裸整数（`{"<uuid>": 3}`），解析器只接受对象形态，导致发现的 grok-agent Bot 都报 `no_supported_match_condition` 且无进程/RSS/CPU。现同时接受裸整数与对象形态。
- 修复 Linux 上 `roots add` 路径校验悄悄接受非规范路径：`Path` 相等是语义的，`join("./x")` 会丢掉点，故 `/a/./b` 能通过规范比较（macOS 仅因 `/tmp` 是符号链接才拒绝）。校验器现用输入字符串与规范形式精确比较，并用 `symlink_metadata` 拒绝末级符号链接。这是挡住 v0.3.5 与首次 v0.3.6 发布的 Linux verify-app 失败原因。

## 0.3.5 - 2026-10-19

### 功能

- 新增 CLI 管理的目录授权：授权根持久化在 `roots.json`（原子写入、0600），仅能通过本机 `bot-vm-ops roots add|remove|list` 变更；HTTP 只读暴露 `GET /api/roots`，Web 文件管理增加授权根页签，生成可复制的申请提示而非直接改授权。
- SIGHUP 重载授权根而无需重启 `serve`；强制每根只读模式；仅用于 Grok 发现的根不可通过文件 API 浏览。
- 在 `grok-bot-vm-*` 主机上内置锁定的只读 Grok agent 发现授权，可用 `--no-grok-discovery` 关闭。

## 0.3.4 - 2026-10-19

### 功能

- 可选开启 Grok 按 agent 发现：用 `DISPLAY` 匹配进程集，有界采集 `/proc` 环境，并按 agent 统计 CPU/RSS。

## 0.3.3 - 2026-10-18

### 功能

- 新增 Bot JSON CLI：注册表、资源历史与有界日志读取。
- 新增 Web Bot 总览：已注册 Bot 的有界状态与资源摘要。
- 新增 Web Bot 详情：有界资源历史、日志与诊断证据。
- 新增本机 MCP stdio 入口：`bot-vm-ops mcp` 以行分隔 JSON-RPC 走 stdio，复用 CLI 凭据解析，并对运行中的本机 `serve` 限制帧、在途请求与超时。

### 修复

- 修复 Web 更新检查查询从未发布的裸包名 `bot-vm-ops`；现查询 scoped `@chufa/bot-vm-ops`。
- Web 审计视图用固定长度摘要脱敏路径，不再暴露完整路径。
- 资源历史保留 Bot RSS 核算与源采样时间。

### 变更

- 收紧 lint：前端 ESLint `--max-warnings 0` 与 Rust `-D warnings` 对齐；lint/typecheck/test 失败不再掩盖验证报告里独立的 Rust check 证据。
- 把发布阻塞前移：发布工作流将 npm registry 可见性轮询延到 6 分钟，CI 每次 push 增加快速 Linux musl `cargo check`，`make pre-release VERSION=X.Y.Z` 在打标签前检查版本/锁文件一致、工作区干净、上游同步与 `make verify-app`。
- 新增 `make clean`：清理本地构建产物、缓存与验证证据，保留归档的 CI 证据。
- 记录 2026-10-18 模块/安全/整洁代码评审，并排队跟进任务 CR01–CR07。
