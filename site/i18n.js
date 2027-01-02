/* Bot VM Ops product site i18n — zh-CN / en, shared key with the console. */
(function () {
  var STORAGE_KEY = "bot-vm-ops.locale";
  var messages = {
    "zh-CN": {
      "meta.title.home": "Bot VM Ops — 给 Bot 主机的轻量 Linux 运维面板",
      "meta.desc.home": "Bot VM Ops：面向 Bot 托管环境的轻量 Linux 监控与管理工具。单二进制，本机 SQLite，Web + CLI。",
      "meta.title.product": "产品说明 — Bot VM Ops",
      "meta.desc.product": "Bot VM Ops 产品能力、架构与安全边界说明。",
      "meta.title.start": "快速开始 — Bot VM Ops",
      "meta.desc.start": "为 Agent 或人工安装 Bot VM Ops：CLI / Skill、Web 面板，以及用 Cloudflare Tunnel 做域名访问。",
      "meta.title.changelog": "更新说明 — Bot VM Ops",
      "meta.desc.changelog": "Bot VM Ops 版本更新说明，内容来自仓库 CHANGELOG.md。",
      "nav.main": "主导航",
      "nav.product": "产品",
      "nav.start": "快速开始",
      "nav.changelog": "更新",
      "nav.home": "首页",
      "nav.design": "设计文档",
      "nav.viewGithub": "查看 GitHub",
      "lang.switch": "语言",
      "lang.zh": "中文",
      "lang.en": "EN",
      "home.headline": "给 Bot 主机的轻量 Linux 运维面板",
      "home.lede": "实时监控、历史趋势、授权文件管理、Bot 诊断；JSON CLI 与 Skill 给 Agent 用。一个 Rust 二进制，跑在 Linux x86_64 / ARM64。",
      "home.mockLabel": "产品界面示意",
      "home.mock.live": "实时监控",
      "home.mock.history": "历史",
      "home.mock.processes": "进程",
      "home.mock.files": "文件",
      "home.mock.audit": "审计",
      "home.mock.connected": "本机 · 127.0.0.1:9876 · 已连接",
      "home.mock.memory": "内存",
      "home.mock.netIn": "网络入",
      "home.mock.procs": "进程",
      "home.mock.cpuTrend": "CPU 趋势",
      "home.mock.last5": "最近 5 分钟",
      "home.mock.memTrend": "内存趋势",
      "home.capsTitle": "能做什么",
      "home.capsLede": "围绕 Bot 主机运维的最小完整集合：看得见资源，管得了文件，查得清 Bot，还能让 Agent 自己调用。",
      "home.cap.live.title": "实时监控",
      "home.cap.live.body": "CPU、内存、网络、磁盘与进程；WebSocket 推送，浏览器关掉后采样仍继续。",
      "home.cap.history.title": "历史趋势",
      "home.cap.history.body": "本机 SQLite 分层聚合，峰值可查；不是把数据丢到别人的云上。",
      "home.cap.files.title": "文件管理",
      "home.cap.files.body": "授权根目录内浏览、传输、编辑；图片、视频、PDF、Markdown、Office 预览留在本机。",
      "home.cap.bots.title": "Bot 运维",
      "home.cap.bots.body": "注册表、资源、有界日志与诊断证据；面向 Grok Bot 等托管环境。",
      "home.cap.agent.title": "Agent CLI / Skill",
      "home.cap.agent.body": "稳定 JSON 写 stdout；仓库 Skill 复用本机鉴权，方便 Agent 调用。",
      "home.cap.binary.title": "单二进制",
      "home.cap.binary.body": "Rust 内嵌 Vue；Linux x86_64 / aarch64，免 sudo 可装到用户目录。",
      "home.installTitle": "默认给 Agent 装好就用",
      "home.installLede": "复制一句 Prompt 给 Agent。Skill 自己安装二进制并启用；仍绑定 127.0.0.1。人要远程看面板时走 Cloudflare Tunnel。",
      "home.installCta": "复制 Agent Prompt",
      "home.installComment": "# 打开快速开始 → For Agent → 一键复制 Prompt",
      "home.audienceTitle": "为谁设计",
      "home.audienceLede": "不是通用云厂商控制台，是给「主机上跑着 Bot」的人。",
      "home.audience.1": "在云主机里跑 Grok Bot / Agent，需要本机面板的人",
      "home.audience.2": "要看资源、翻授权目录、查 Bot 日志的人",
      "home.audience.3": "希望用 JSON CLI / Skill 让 Agent 自管环境的人",
      "home.newsTitle": "最新动态",
      "home.newsLede": "版本以仓库与 Release 为准。",
      "home.news.badge": "当前 v__VERSION__",
      "home.news.1": "保护凭据与运行时路径，加固 HTML 预览与登录审计",
      "home.news.2": "本机 Review Packs 与媒体 / Markdown 预览",
      "home.news.3": "CLI 管理授权根目录；Grok per-agent 发现修复",
      "home.news.more": "查看全部更新 →",
      "home.ctaTitle": "在你的 Bot 主机上跑起来",
      "home.ctaLede": "开源 Apache-2.0。装完打开本机面板，或把 CLI 交给 Agent。",
      "product.title": "产品说明",
      "product.lede": "面向 Bot 托管环境的轻量 Linux 监控与管理工具：单进程、本机 SQLite、Web + CLI。比完整面板产品窄，比脚本多一整块可用的运维面。",
      "product.matrixTitle": "能力对照",
      "product.matrixLede": "同一套应用服务，Web 与 CLI 共享鉴权与审计。",
      "product.col.capability": "能力",
      "product.yes": "是",
      "product.row.metrics": "系统实时 / 历史",
      "product.row.processes": "进程与信号",
      "product.row.files": "授权目录文件",
      "product.row.bots": "Bot 日志 / 诊断",
      "product.row.audit": "操作审计",
      "product.archTitle": "架构",
      "product.archLede": "一个可执行文件提供 serve 与管理子命令；阻塞采集与 SQLite 进专用线程，队列有界。",
      "product.archDiagram": "Vue / CLI\n    ↓\n  Axum API  +  会话鉴权\n    ↓\n应用服务 → collector · files · bot · storage(SQLite)",
      "product.boundsTitle": "边界",
      "product.boundsLede": "默认本机绑定、可撤销会话、授权根目录、无任意 shell。不做容器编排，也不做云厂商级多租户控制台。",
      "product.bound.local.title": "本机优先",
      "product.bound.local.body": "默认 127.0.0.1；经隧道或反向代理暴露。Cookie 会话 + CSRF。",
      "product.bound.roots.title": "授权根目录",
      "product.bound.roots.body": "文件操作限制在已授权路径；软链接与竞态有约束。凭据与运行时目录受保护。",
      "product.bound.non.title": "明确非目标",
      "product.bound.non.body": "不替代完整面板全家桶；长文档链回 GitHub（README / design.md）。",
      "start.title": "快速开始",
      "start.lede": "默认面向 Agent：复制一句 Prompt，Skill 自己安装二进制并启用。人工看面板可用 Cloudflare Tunnel。推荐版本 v__RECOMMENDED_VERSION__。",
      "start.step1.title": "安装到用户目录",
      "start.step1.body": "Linux x86_64 / ARM64。无需 sudo、Rust 或 Docker。",
      "start.step2.title": "启动服务",
      "start.step2.body": "默认监听 127.0.0.1:9876，在配置目录生成 token 文件。",
      "start.step3.title": "打开面板并登录",
      "start.step3.body": "浏览器访问 http://127.0.0.1:9876 ，用 token 文件中的凭据登录。",
      "start.step3.comment": "# 默认 token 路径示例（XDG）",
      "start.step4.title": "可选：给 Agent 装 CLI / Skill",
      "start.step4.body": "JSON CLI 与仓库 Skill；Agent 通过 CLI 查询本机状态。",
      "start.docsHtml": "更细的说明见 <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/docs/user/daily-use.md\" target=\"_blank\" rel=\"noreferrer\">docs/user/daily-use.md</a> 与 <a href=\"https://github.com/fenfenxu/bot-vmops\" target=\"_blank\" rel=\"noreferrer\">GitHub</a>。",
      "changelog.title": "更新说明",
      "changelog.lede": "正文由构建脚本从仓库 CHANGELOG 生成（中英各一份），避免与 Release 漂移。",
      "changelog.badge": "推荐安装 v__RECOMMENDED_VERSION__",
      "changelog.footerHtml": "完整历史见 <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/CHANGELOG.md\" target=\"_blank\" rel=\"noreferrer\">CHANGELOG.md</a> 与 <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/CHANGELOG.zh-CN.md\" target=\"_blank\" rel=\"noreferrer\">CHANGELOG.zh-CN.md</a>，以及 <a href=\"https://github.com/fenfenxu/bot-vmops/releases\" target=\"_blank\" rel=\"noreferrer\">GitHub Releases</a>。",
      "home.starGithub": "在 GitHub 上 Star",
      "home.installComment2": "# 装 Skill → Skill 自己安装二进制并按 Setup 启用",
      "start.tab.agent": "给 Agent",
      "start.tab.human": "自己安装",
      "start.pathLabel": "安装路径",
      "start.hint.agent": "Agent 路径：复制下方 Prompt → 安装 Skill → Skill 自己装二进制并按 Setup 启用。Web 面板可选。",
      "start.hint.human": "Human 路径：安装 → 启动 → Cloudflare Tunnel 域名访问 → 浏览器登录。再给 Agent 装 Skill。",
      "start.prompt.title": "一键复制给 Agent 的 Prompt",
      "start.prompt.lede": "只做一件事：把 Prompt 交给 Agent。它安装 Skill，Skill 再安装二进制、启动并探活。不要打印登录 token。",
      "start.prompt.copy": "复制 Prompt",
      "start.prompt.copied": "已复制",
      "start.prompt.copiedStatus": "已复制到剪贴板，可直接粘贴给 Agent",
      "start.prompt.copyFail": "复制失败",
      "start.prompt.copyFailStatus": "复制失败，请手动全选 Prompt 文本",
      "meta.title.demo": "交互演示 — Bot VM Ops",
      "meta.desc.demo": "Bot VM Ops 控制台交互演示。全部为本地假数据，不会连接真实主机。",
      "nav.demo": "演示",
      "home.openDemo": "打开交互演示",
      "home.openDemoFull": "全屏打开演示",
      "home.demoCaption": "下面是可点击的控制台演示，全部为本地假数据，不会连接真实主机。",
      "home.demoFrameTitle": "Bot VM Ops 演示控制台",
      "demo.bannerTitle": "演示数据",
      "demo.bannerBody": "这是本地假数据控制台，不会连接真实 bot-vm-ops 服务，也不包含真实 token 或主机信息。",
      "demo.backSite": "返回产品站",
      "product.row.review": "审阅包",
      "start.breakdown": "命令拆解（可选对照）",
      "start.skill.title": "安装 Skill",
      "start.skill.body": "需要 Node.js/npm。Skill 目录会带上 scripts/install.sh。",
      "start.setup.title": "按 Skill Setup 安装并启用",
      "start.setup.body": "缺二进制时运行 Skill 自带安装器，再启动、探活、汇报。见 <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/skills/bot-vm-ops/SKILL.md\" target=\"_blank\" rel=\"noreferrer\">SKILL.md → Setup</a>。默认服务仍是 127.0.0.1:9876。",
      "start.optionalRemote.title": "可选：给人开 Web（Cloudflare Tunnel）",
      "start.optionalRemote.body": "公网域名指到 http://127.0.0.1:9876，并用 --web-origin。详见下方远程访问一节；Setup 不会替你裸暴露端口。",
      "start.human.install.title": "安装到用户目录",
      "start.human.install.body": "Linux x86_64 / ARM64。无需 sudo、Rust 或 Docker。",
      "start.human.start.title": "启动服务",
      "start.human.start.body": "默认 127.0.0.1:9876。同机浏览器可先打开本机地址自测；跨机访问请走 Tunnel，不要直接把端口暴露到公网。",
      "start.human.login.title": "打开面板并登录",
      "start.human.login.body": "浏览器打开本机地址或你的 HTTPS 域名，粘贴 token 登录。侧栏可进实时监控、历史、进程、文件、审阅包、Bot、审计。",
      "start.human.login.comment": "# 默认 token 路径示例（XDG）；只读取，不要打印到日志",
      "usage.title": "装好之后怎么用",
      "usage.lede": "先打开演示看界面，再在自己的机器上按下面做。也可以直接对 Agent 说这些事。",
      "usage.monitor.title": "监控与进程",
      "usage.monitor.1": "浏览器登录后看实时总览：CPU、内存、磁盘、网络。",
      "usage.monitor.2": "历史页可回看 1 小时到数天的曲线。",
      "usage.monitor.3": "进程页可搜索，并按 CPU 或内存排序。",
      "usage.monitor.4": "对 Agent 说：「现在 CPU、内存和磁盘怎么样？」",
      "usage.files.title": "文件",
      "usage.files.1": "启动时加 --file-root，或之后用 roots add 授权目录。",
      "usage.files.2": "网页里可浏览、预览、编辑授权目录内的文件。",
      "usage.files.3": "对 Agent 说：「列出家目录里的文件。」「预览 notes/todo.md。」",
      "usage.review.title": "审阅包",
      "usage.review.1": "把本机一个目录登记为审阅包，文件不会上传到对象存储。",
      "usage.review.2": "生成带有效期的链接发给别人；对方打开即可预览，不需要控制台 token。",
      "usage.review.3": "对 Agent 说：「把这个目录做成一个 24 小时有效的分享链接。」",
      "usage.bots.title": "Bot",
      "usage.bots.1": "在配置目录放置 bots.json 后重启服务，控制台会出现 Bot 页。",
      "usage.bots.2": "可看状态、资源、有界日志和诊断。",
      "usage.bots.3": "对 Agent 说：「列出这台机器上登记的 Bot。」「看看 worker-a 最近的日志。」",
      "usage.remote.title": "远程访问",
      "usage.remote.1": "服务默认只听 127.0.0.1。不要把端口直接暴露到公网。",
      "usage.remote.2": "可先用临时 trycloudflare.com 链接；长期地址再登录 Cloudflare 绑定域名。",
      "usage.remote.3": "对 Agent 说：「我想用手机打开面板。」不要把 Cloudflare 密码或登录 token 发给任何人。",
      "usage.demo.title": "先看演示",
      "usage.demo.body": "安装前可以打开交互演示。演示使用本地假数据，不会连接真实服务。",
      "start.tunnel.title": "用 Cloudflare Tunnel 做域名访问",
      "start.tunnel.lede": "解决「服务已起来，但只能本机看」的问题。服务继续听 127.0.0.1；公网只走 Cloudflare 边缘到 Tunnel。",
      "start.tunnel.1.title": "1. 账号与域名",
      "start.tunnel.1.body": "没有账号时可先用临时 trycloudflare.com 链接。长期地址需要把域名放到 Cloudflare 账号上。",
      "start.tunnel.2.title": "2. 创建 Tunnel",
      "start.tunnel.2.body": "Agent 可按 Skill 的 Remote access 操作。token 写到本机文件，权限 600，不要贴进聊天。",
      "start.tunnel.3.title": "3. 主机名映射",
      "start.tunnel.3.body": "Public Hostname 指到 http://127.0.0.1:9876。Cloudflare 不会给命名隧道一个可直接打开的默认域名。",
      "start.tunnel.4.title": "4. 对齐 Origin",
      "start.tunnel.4.body": "serve --web-origin 必须与浏览器地址栏完全一致，否则会话会失败。",
      "start.tunnel.comment": "# 示意：token 文件勿泄露；路径按你的机器调整",
      "start.next.title": "接下来",
      "start.next.lede": "人看 Web，Agent 走 Skill / CLI。源码与文档在 GitHub。",
      "start.next.web.title": "查看 Web 面板",
      "start.next.web.body": "登录后从侧栏进入实时监控、历史、进程、文件、审阅包、Bot、审计。不可读指标会标 unavailable。",
      "start.next.skill.title": "使用 Skills",
      "start.next.skill.body": "说明见 <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/skills/bot-vm-ops/SKILL.md\" target=\"_blank\" rel=\"noreferrer\">SKILL.md</a>。首次启用先走 Setup；之后先 health --json。",
      "start.next.cli.title": "CLI",
      "start.next.cli.body": "JSON 写 stdout、日志写 stderr。日常优先走 CLI / Skill。",
    },
    en: {
      "meta.title.home": "Bot VM Ops — Lightweight Linux ops panel for bot hosts",
      "meta.desc.home": "Bot VM Ops: lightweight Linux monitoring and management for bot-hosting environments. Single binary, local SQLite, Web + CLI.",
      "meta.title.product": "Product — Bot VM Ops",
      "meta.desc.product": "Capabilities, architecture, and security boundaries of Bot VM Ops.",
      "meta.title.start": "Get started — Bot VM Ops",
      "meta.desc.start": "Install Bot VM Ops for agents or humans: CLI / Skill, web panel, and Cloudflare Tunnel for domain access.",
      "meta.title.changelog": "Changelog — Bot VM Ops",
      "meta.desc.changelog": "Bot VM Ops release notes generated from CHANGELOG.md.",
      "nav.main": "Primary",
      "nav.product": "Product",
      "nav.start": "Get started",
      "nav.changelog": "Changelog",
      "nav.home": "Home",
      "nav.design": "Design doc",
      "nav.viewGithub": "View GitHub",
      "lang.switch": "Language",
      "lang.zh": "中文",
      "lang.en": "EN",
      "home.headline": "A lightweight Linux ops panel for bot hosts",
      "home.lede": "Live metrics, history, authorized file management, and bot diagnosis—plus JSON CLI and Skill for agents. One Rust binary for Linux x86_64 / ARM64.",
      "home.mockLabel": "Product UI sketch",
      "home.mock.live": "Live",
      "home.mock.history": "History",
      "home.mock.processes": "Processes",
      "home.mock.files": "Files",
      "home.mock.audit": "Audit",
      "home.mock.connected": "Local · 127.0.0.1:9876 · connected",
      "home.mock.memory": "Memory",
      "home.mock.netIn": "Net in",
      "home.mock.procs": "Processes",
      "home.mock.cpuTrend": "CPU trend",
      "home.mock.last5": "Last 5 min",
      "home.mock.memTrend": "Memory trend",
      "home.capsTitle": "What it does",
      "home.capsLede": "The smallest complete ops surface for a bot host: see resources, manage files, inspect bots, and let agents call the same APIs.",
      "home.cap.live.title": "Live monitoring",
      "home.cap.live.body": "CPU, memory, network, disks, and processes over WebSocket. Sampling continues after the browser closes.",
      "home.cap.history.title": "History",
      "home.cap.history.body": "Local SQLite with tiered aggregation and peaks—data stays on the host, not someone else's cloud.",
      "home.cap.files.title": "File management",
      "home.cap.files.body": "Browse, transfer, and edit inside authorized roots. Image, video, PDF, Markdown, and Office previews stay local.",
      "home.cap.bots.title": "Bot ops",
      "home.cap.bots.body": "Registry, resources, bounded logs, and diagnosis evidence—aimed at Grok Bot and similar hosts.",
      "home.cap.agent.title": "Agent CLI / Skill",
      "home.cap.agent.body": "Stable JSON on stdout; the repo Skill reuses local auth for agents.",
      "home.cap.binary.title": "Single binary",
      "home.cap.binary.body": "Rust embeds the Vue console. Linux x86_64 / aarch64; install to a user directory without sudo.",
      "home.installTitle": "Built for agents first",
      "home.installLede": "Copy one Prompt to your agent. The Skill installs the binary and enables the service, still bound to 127.0.0.1. Use Cloudflare Tunnel when a human needs remote console access.",
      "home.installCta": "Copy Agent Prompt",
      "home.installComment": "# Open Get started → For Agent → one-click Prompt",
      "home.audienceTitle": "Who it's for",
      "home.audienceLede": "Not a cloud-vendor console—built for people running bots on a host.",
      "home.audience.1": "Running Grok Bot / agents on a cloud VM and need a local panel",
      "home.audience.2": "Need to inspect resources, authorized folders, and bot logs",
      "home.audience.3": "Want JSON CLI / Skill so agents can manage their own environment",
      "home.newsTitle": "Latest",
      "home.newsLede": "Versions follow the repo and GitHub Releases.",
      "home.news.badge": "Current v__VERSION__",
      "home.news.1": "Protect credentials and runtime paths; harden HTML preview and login audit",
      "home.news.2": "Local Review Packs with media / Markdown preview",
      "home.news.3": "CLI-managed authorized roots; Grok per-agent discovery fixes",
      "home.news.more": "Full changelog →",
      "home.ctaTitle": "Run it on your bot host",
      "home.ctaLede": "Open source under Apache-2.0. Open the local panel after install, or hand the CLI to your agent.",
      "product.title": "Product",
      "product.lede": "Lightweight Linux monitoring and management for bot-hosting environments: one process, local SQLite, Web + CLI. Narrower than a full control plane, more complete than ad-hoc scripts.",
      "product.matrixTitle": "Capability matrix",
      "product.matrixLede": "One application service; Web and CLI share auth and audit.",
      "product.col.capability": "Capability",
      "product.yes": "Yes",
      "product.row.metrics": "Live / history metrics",
      "product.row.processes": "Processes & signals",
      "product.row.files": "Authorized files",
      "product.row.bots": "Bot logs / diagnosis",
      "product.row.audit": "Operation audit",
      "product.archTitle": "Architecture",
      "product.archLede": "One executable provides serve and management commands. Blocking collectors and SQLite run on dedicated threads with bounded queues.",
      "product.archDiagram": "Vue / CLI\n    ↓\n  Axum API  +  session auth\n    ↓\napp service → collector · files · bot · storage(SQLite)",
      "product.boundsTitle": "Boundaries",
      "product.boundsLede": "Local bind by default, revocable sessions, authorized roots, no arbitrary shell. Not container orchestration or a multi-tenant cloud console.",
      "product.bound.local.title": "Local first",
      "product.bound.local.body": "Defaults to 127.0.0.1; expose via tunnel or reverse proxy. Cookie session + CSRF.",
      "product.bound.roots.title": "Authorized roots",
      "product.bound.roots.body": "File ops stay inside granted paths with symlink and race constraints. Credentials and runtime dirs are protected.",
      "product.bound.non.title": "Non-goals",
      "product.bound.non.body": "Does not replace a full panel suite; long-form docs live on GitHub (README / design.md).",
      "start.title": "Get started",
      "start.lede": "Agent-first: copy one Prompt. The Skill installs the binary and enables the service. Humans can reach the panel via Cloudflare Tunnel. Recommended v__RECOMMENDED_VERSION__.",
      "start.step1.title": "Install to a user directory",
      "start.step1.body": "Linux x86_64 / ARM64. No sudo, Rust, or Docker required.",
      "start.step2.title": "Start the service",
      "start.step2.body": "Listens on 127.0.0.1:9876 by default and writes a token file under the config directory.",
      "start.step3.title": "Open the panel and sign in",
      "start.step3.body": "Visit http://127.0.0.1:9876 and sign in with the credentials from the token file.",
      "start.step3.comment": "# Example default token path (XDG)",
      "start.step4.title": "Optional: CLI / Skill for agents",
      "start.step4.body": "JSON CLI and the repo Skill; agents query host state through the CLI.",
      "start.docsHtml": "More notes: <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/docs/user/daily-use.md\" target=\"_blank\" rel=\"noreferrer\">docs/user/daily-use.md</a> and <a href=\"https://github.com/fenfenxu/bot-vmops\" target=\"_blank\" rel=\"noreferrer\">GitHub</a>.",
      "changelog.title": "Changelog",
      "changelog.lede": "Generated from the repo changelogs (English and zh-CN) so the site stays aligned with Releases.",
      "changelog.badge": "Recommended install v__RECOMMENDED_VERSION__",
      "changelog.footerHtml": "Full history: <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/CHANGELOG.md\" target=\"_blank\" rel=\"noreferrer\">CHANGELOG.md</a> and <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/CHANGELOG.zh-CN.md\" target=\"_blank\" rel=\"noreferrer\">CHANGELOG.zh-CN.md</a>, plus <a href=\"https://github.com/fenfenxu/bot-vmops/releases\" target=\"_blank\" rel=\"noreferrer\">GitHub Releases</a>.",
      "home.starGithub": "Star on GitHub",
      "home.installComment2": "# Install Skill → Skill installs the binary and runs Setup",
      "start.tab.agent": "For Agent",
      "start.tab.human": "Install yourself",
      "start.pathLabel": "Install path",
      "start.hint.agent": "Agent path: copy the Prompt → install the Skill → the Skill installs the binary and runs Setup. Web panel optional.",
      "start.hint.human": "Human path: install → start → Cloudflare Tunnel domain → browser sign-in. Then install the Skill for agents.",
      "start.prompt.title": "One-click Prompt for your Agent",
      "start.prompt.lede": "One move: give the Prompt to your agent. It installs the Skill; the Skill installs the binary, starts, and checks health. Never print the login token.",
      "start.prompt.copy": "Copy Prompt",
      "start.prompt.copied": "Copied",
      "start.prompt.copiedStatus": "Copied — paste it into your Agent chat",
      "start.prompt.copyFail": "Copy failed",
      "start.prompt.copyFailStatus": "Copy failed — select the Prompt text manually",
      "meta.title.demo": "Interactive demo — Bot VM Ops",
      "meta.desc.demo": "Clickable Bot VM Ops console demo. All data is local and fake; it does not connect to a real host.",
      "nav.demo": "Demo",
      "home.openDemo": "Open interactive demo",
      "home.openDemoFull": "Open demo full screen",
      "home.demoCaption": "The console below is clickable. All data is local and fake, and it does not connect to a real host.",
      "home.demoFrameTitle": "Bot VM Ops demo console",
      "demo.bannerTitle": "Demo data",
      "demo.bannerBody": "This console uses local fake data. It does not call a real bot-vm-ops service, and it contains no real tokens or hostnames.",
      "demo.backSite": "Back to product site",
      "product.row.review": "Review packs",
      "start.breakdown": "Command breakdown (optional)",
      "start.skill.title": "Install the Skill",
      "start.skill.body": "Needs Node.js/npm. The Skill directory includes scripts/install.sh.",
      "start.setup.title": "Follow Skill Setup to install and enable",
      "start.setup.body": "If the binary is missing, run the Skill installer, then start, check health, and report. See <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/skills/bot-vm-ops/SKILL.md\" target=\"_blank\" rel=\"noreferrer\">SKILL.md → Setup</a>. The default service stays on 127.0.0.1:9876.",
      "start.optionalRemote.title": "Optional: open the web panel for a person",
      "start.optionalRemote.body": "Point a public hostname at http://127.0.0.1:9876 and set --web-origin. See remote access below. Setup does not expose the port by itself.",
      "start.human.install.title": "Install to a user directory",
      "start.human.install.body": "Linux x86_64 / ARM64. No sudo, Rust, or Docker required.",
      "start.human.start.title": "Start the service",
      "start.human.start.body": "Defaults to 127.0.0.1:9876. Check locally in a browser first. For another device, use a tunnel; do not expose the port to the public internet.",
      "start.human.login.title": "Open the panel and sign in",
      "start.human.login.body": "Open the local URL or your HTTPS hostname and paste the token. The sidebar has live monitoring, history, processes, files, review packs, bots, and audit.",
      "start.human.login.comment": "# Example default token path (XDG); read it, do not print it to logs",
      "usage.title": "How to use it after install",
      "usage.lede": "Open the demo first, then do the same on your machine. You can also ask your agent in ordinary sentences.",
      "usage.monitor.title": "Monitoring and processes",
      "usage.monitor.1": "After browser login, the live overview shows CPU, memory, disk, and network.",
      "usage.monitor.2": "History looks back from one hour to several days.",
      "usage.monitor.3": "Processes can be searched and sorted by CPU or memory.",
      "usage.monitor.4": "Ask the agent: \"How are CPU, memory, and disk looking right now?\"",
      "usage.files.title": "Files",
      "usage.files.1": "Start with --file-root, or authorize a folder later with roots add.",
      "usage.files.2": "The web panel can browse, preview, and edit files inside authorized roots.",
      "usage.files.3": "Ask the agent: \"List the files in my home directory.\" \"Preview notes/todo.md.\"",
      "usage.review.title": "Review packs",
      "usage.review.1": "Register a local folder as a review pack. Files are not uploaded to object storage.",
      "usage.review.2": "Mint a time-limited link. The other person can preview without the console token.",
      "usage.review.3": "Ask the agent: \"Make a 24-hour share link for this folder.\"",
      "usage.bots.title": "Bots",
      "usage.bots.1": "Put bots.json in the config directory and restart; the console then shows the Bots page.",
      "usage.bots.2": "Inspect state, resources, bounded logs, and diagnosis.",
      "usage.bots.3": "Ask the agent: \"List the bots registered on this machine.\" \"Show recent logs for worker-a.\"",
      "usage.remote.title": "Remote access",
      "usage.remote.1": "The service listens on 127.0.0.1 by default. Do not expose the port directly.",
      "usage.remote.2": "Start with a temporary trycloudflare.com URL; bind a domain after Cloudflare sign-in for a stable address.",
      "usage.remote.3": "Ask the agent: \"I want to open the panel from my phone.\" Never share a Cloudflare password or the login token.",
      "usage.demo.title": "Try the demo first",
      "usage.demo.body": "You can open the interactive demo before installing. It uses local fake data and does not call a real service.",
      "start.tunnel.title": "Domain access with Cloudflare Tunnel",
      "start.tunnel.lede": "The service can be running and still be local-only. It keeps listening on 127.0.0.1; the public path is Cloudflare edge to the tunnel.",
      "start.tunnel.1.title": "1. Account and domain",
      "start.tunnel.1.body": "Without an account, start with a temporary trycloudflare.com URL. A stable address needs a domain on the Cloudflare account.",
      "start.tunnel.2.title": "2. Create the tunnel",
      "start.tunnel.2.body": "The agent can follow the Skill Remote access section. Store the token in a local file with mode 600; do not paste it into chat.",
      "start.tunnel.3.title": "3. Hostname mapping",
      "start.tunnel.3.body": "Point the public hostname at http://127.0.0.1:9876. Cloudflare does not give a named tunnel a default browsable hostname.",
      "start.tunnel.4.title": "4. Match the Origin",
      "start.tunnel.4.body": "serve --web-origin must match the browser address exactly, or the session will fail.",
      "start.tunnel.comment": "# Example only: keep the token file private; adjust the path for your machine",
      "start.next.title": "Next",
      "start.next.lede": "People use the web panel. Agents use the Skill / CLI. Source and docs are on GitHub.",
      "start.next.web.title": "Open the web panel",
      "start.next.web.body": "After login, the sidebar has live monitoring, history, processes, files, review packs, bots, and audit. Unreadable metrics show as unavailable.",
      "start.next.skill.title": "Use the Skill",
      "start.next.skill.body": "See <a href=\"https://github.com/fenfenxu/bot-vmops/blob/main/skills/bot-vm-ops/SKILL.md\" target=\"_blank\" rel=\"noreferrer\">SKILL.md</a>. Run Setup first; afterwards start with health --json.",
      "start.next.cli.title": "CLI",
      "start.next.cli.body": "JSON goes to stdout and logs to stderr. Prefer the CLI / Skill for daily work.",
    }
  };

  function detect() {
    try {
      var stored = localStorage.getItem(STORAGE_KEY);
      if (stored === "zh-CN" || stored === "en") return stored;
    } catch (_) {}
    var nav = (navigator.language || "en").toLowerCase();
    return nav.indexOf("zh") === 0 ? "zh-CN" : "en";
  }

  function t(locale, key) {
    var bag = messages[locale] || messages.en;
    return bag[key] != null ? bag[key] : (messages["zh-CN"][key] || key);
  }

  function apply(locale) {
    document.documentElement.lang = locale === "zh-CN" ? "zh-CN" : "en";
    document.querySelectorAll("[data-i18n]").forEach(function (el) {
      var key = el.getAttribute("data-i18n");
      if (!key) return;
      var value = t(locale, key);
      if (el.hasAttribute("data-i18n-html")) el.innerHTML = value;
      else el.textContent = value;
    });
    document.querySelectorAll("[data-i18n-attr]").forEach(function (el) {
      el.getAttribute("data-i18n-attr").split(";").forEach(function (pair) {
        var parts = pair.split(":");
        if (parts.length < 2) return;
        var attr = parts[0].trim();
        var key = parts.slice(1).join(":").trim();
        el.setAttribute(attr, t(locale, key));
      });
    });
    document.querySelectorAll("[data-i18n-meta]").forEach(function (el) {
      var key = el.getAttribute("data-i18n-meta");
      if (el.tagName === "TITLE") el.textContent = t(locale, key);
      else if (el.getAttribute("name") === "description") el.setAttribute("content", t(locale, key));
    });
    document.querySelectorAll("[data-locale-show]").forEach(function (el) {
      var show = el.getAttribute("data-locale-show") === locale;
      el.hidden = !show;
      el.setAttribute("aria-hidden", show ? "false" : "true");
    });
    document.querySelectorAll("[data-lang]").forEach(function (btn) {
      var on = btn.getAttribute("data-lang") === locale;
      btn.classList.toggle("is-active", on);
      btn.setAttribute("aria-pressed", on ? "true" : "false");
    });
    try {
      localStorage.setItem(STORAGE_KEY, locale);
    } catch (_) {}
    document.dispatchEvent(new CustomEvent("bot-vm-ops:locale", { detail: { locale: locale } }));
  }

  function setLocale(locale) {
    apply(locale === "zh-CN" ? "zh-CN" : "en");
  }

  function mountSwitcher() {
    document.querySelectorAll("[data-lang-switch]").forEach(function (root) {
      if (root.getAttribute("data-ready")) return;
      root.setAttribute("data-ready", "1");
      root.setAttribute("role", "group");
      root.setAttribute("aria-label", t(detect(), "lang.switch"));
      root.innerHTML =
        '<button type="button" class="lang-btn" data-lang="zh-CN" aria-pressed="false">中文</button>' +
        '<button type="button" class="lang-btn" data-lang="en" aria-pressed="false">EN</button>';
      root.querySelectorAll("[data-lang]").forEach(function (btn) {
        btn.addEventListener("click", function () {
          setLocale(btn.getAttribute("data-lang"));
          root.setAttribute("aria-label", t(detect(), "lang.switch"));
        });
      });
    });
  }

  window.BotVmOpsI18n = {
    STORAGE_KEY: STORAGE_KEY,
    detect: detect,
    setLocale: setLocale,
    t: function (key) {
      return t(detect(), key);
    },
    apply: function () {
      apply(detect());
    },
    hints: function () { return {}; }
  };

  document.addEventListener("DOMContentLoaded", function () {
    mountSwitcher();
    apply(detect());
  });
  window.addEventListener("storage", function (ev) {
    if (ev.key === STORAGE_KEY) apply(detect());
  });
})();
