# 旧版 Go 设计草案（归档）

2026-10-13 的用户补充已将技术路线改为 Rust。当前有效设计见 ../../design.md。本文件保留旧稿供对照，不作为后续实施依据。

我建议你开发一款 轻量级单机 Linux Web 管理面板，专门为 Grokbot 云主机设计。
它可以理解为一个精简版的「Glances + 文件管理器 + 进程管理器 + 历史监控」，但不需要部署 Glances、Grafana、InfluxDB 等多个服务。
我的首选技术方案是：Go + Vue 3 + SQLite。
目标是：
- 一台云主机，只运行一个后端服务。
- 浏览器可以实时查看 CPU、内存、磁盘、网络、进程。
- 保存历史监控数据，支持按时间范围查询。
- 提供文件浏览、上传、下载、编辑、删除等功能。
- 能发现哪些 Bot 长期占用大量内存。
- 尽可能减少软件自身的 CPU、内存和磁盘消耗。
一、总体技术架构
Web 前端 — Vue 3 + TypeScript
仪表盘 / 历史曲线 / 进程管理 / 文件管理

HTTP REST API + WebSocket
Go 后端（单进程服务）

系统指标采集


进程监控管理


文件管理服务


历史查询接口


Web 登录认证


定时采样任务




SQLite 本地数据库
历史指标 / 监控配置 / 用户 / 操作审计


Linux 系统
/proc / sysfs / 文件系统 / 进程权限


前端打包后直接嵌入 Go 程序中，服务器不需要长期运行 Node.js，也不需要 Nginx（若要 HTTPS 公网访问，可使用现有反向代理）。
最终部署可以简化为：
/opt/grok-monitor/
├── monitor              # Go 编译后的可执行程序
├── config.yaml          # 配置
└── data/
    └── monitor.db       # SQLite 历史数据


二、技术选型
层级	推荐技术	为什么
后端	Go	适合常驻的轻量服务，易于编译部署
HTTP API	Go 标准库 net/http 或 Gin	原生方案依赖少
系统采集	gopsutil + /proc	获取 CPU、内存、进程、磁盘、网络
数据库	SQLite	无需启动独立数据库服务
Go 数据库驱动	modernc.org/sqlite	纯 Go，无需 CGO  GitHub
前端	Vue 3 + TypeScript + Vite	开发效率高，组件生态成熟
UI	Naive UI	适合管理面板
图表	Apache ECharts	实时曲线、历史查询、缩放
实时通信	WebSocket	向前端推送最新监控数据
文件编辑	CodeMirror 6	JSON、YAML、脚本编辑
服务管理	systemd	开机自启、重启和日志管理
对于单台 Linux 主机，我不推荐第一版使用 Kubernetes、微服务、Redis、PostgreSQL、Prometheus 或 Grafana。它们会增加部署复杂度，不符合你当前低资源占用的目标。
三、Web 管理界面设计
可以设计为下面几个主页面。
Grok Monitor

 实时监控

总览进程历史文件
CPU
24%




内存
2.6 / 4 GB




磁盘
38 / 80 GB




Swap
0.4 / 2 GB






CPU %内存 %

025507510010:0010:0510:1010:1510:2010:2510:30









示意数据，不是实际主机监控值





示意界面，数值为模拟数据。
四、最重要的模块怎么开发
1. 实时系统监控
在 Go 中使用 gopsutil 采集：
指标	采集频率建议	历史存储
CPU / 内存 / Swap	每 2 秒	每 10 秒
磁盘容量	每 10 秒	每 60 秒
磁盘 IO / 网络	每 2 秒	每 10 秒
进程 CPU / RSS	每 3–5 秒	每 30 秒
系统温度	可选	可选
注意区分两种工作：
- 实时数据：在内存里缓存最新采样结果，通过 WebSocket 推给已连接的浏览器。
- 历史数据：按较低频率批量写入 SQLite，避免每次采样都产生磁盘写入。
前端关闭后，后端仍然按历史采集间隔工作。
2. 进程监控及 Bot 识别
这是我认为你这个项目最有价值的功能。
普通系统监控可能会告诉你：
node 占用 520 MB
但你真正想知道的是：
到底是哪个 Bot 占用了 520 MB？它的子进程又消耗了多少？
建议设计两级视图：
- 进程视图：PID、PPID、进程名称、命令行、用户、CPU、RSS、启动时间、状态。
- Bot 视图：将主进程及其子进程关联到某个 Bot，汇总 CPU 和内存使用情况。
Bot 识别可以通过配置的工作目录、启动命令、systemd 单元、Docker 容器或 Linux cgroup 来完成。
需要特别注意：父子进程 RSS 相加可能重复计算共享内存。正式版可以同时展示 RSS 总和与更适合容器/cgroup 的内存统计，不把它们混为一谈。
如果能获得每个 Bot 的 cgroup 信息，进程与 Bot 的资源归属通常会更可靠。
另外，要存储 PID 和启动时间组成的进程身份，因为 Linux 会复用 PID。
3. 文件管理器
第一版可以支持：
操作	实现方案
浏览目录	Go os.ReadDir
文件详情	os.Stat、os.Lstat
查看文本	后端读取 + 前端 CodeMirror
文件下载	HTTP 流式下载
文件上传	Multipart 流式上传
重命名	os.Rename
新建文件夹	os.Mkdir
删除	os.Remove / os.RemoveAll
压缩解压	Go 标准库及经过校验的归档处理
文件上传、下载应该使用流式处理，不要先把大文件全部读进内存。
建议首次开发就设置文件操作根目录，例如：
files:
  roots:
    - /home/grokbot
    - /opt/bots
  max_upload_mb: 1024


后端应对软链接、路径穿越、重命名后的路径以及压缩包条目进行严格校验，防止绕过授权目录。
第一版不建议允许操作整台主机任意文件。
4. 历史监控数据库
SQLite 完全可以胜任单机资源监控，无需安装独立数据库服务器。
建议从这三张核心数据表开始：
CREATE TABLE system_metrics (
    ts INTEGER NOT NULL,
    cpu_percent REAL,
    memory_used INTEGER,
    memory_total INTEGER,
    swap_used INTEGER,
    disk_read_bytes INTEGER,
    disk_write_bytes INTEGER,
    net_rx_bytes INTEGER,
    net_tx_bytes INTEGER
);

CREATE TABLE process_metrics (
    ts INTEGER NOT NULL,
    pid INTEGER NOT NULL,
    start_time INTEGER NOT NULL,
    process_name TEXT,
    bot_id TEXT,
    cpu_percent REAL,
    rss_bytes INTEGER
);

CREATE TABLE audit_logs (
    id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    username TEXT,
    action TEXT,
    target TEXT,
    result TEXT
);

CREATE INDEX idx_system_time
ON system_metrics(ts);

CREATE INDEX idx_process_time
ON process_metrics(ts, bot_id);


这里只是初始模型。正式版还需要磁盘分区、进程元数据、Bot 定义、网络速率和用户权限等表。
数据库建议配置：
- WAL 模式，改善读写并发。
- 批量事务写入，减少磁盘 IO。
- 按时间清理过期明细数据。
- 将旧数据按分钟、小时聚合。
- 限制单次历史查询的数据点数量，例如 1,000–2,000 个点。
历史保存策略
时间范围	精度
最近 24 小时	10 秒
最近 7 天	1 分钟
最近 30 天	5 分钟
最近 90 天	1 小时
进程数据可以采用不同策略：每 30 秒保存一次活跃进程的指标，并在存储前识别 Top N 高内存进程和已登记的 Bot。
例如，200 个进程每 30 秒存储一次，一天就会产生 576,000 条记录。因此，进程历史必须限制采样范围、合理降采样，并设置数据保留期限，否则数据库增长会很快。
五、项目目录设计
grok-monitor/
├── cmd/
│   └── monitor/
│       └── main.go
├── internal/
│   ├── collector/
│   │   ├── cpu.go
│   │   ├── memory.go
│   │   ├── disk.go
│   │   ├── network.go
│   │   └── process.go
│   ├── bot/
│   │   └── detector.go
│   ├── storage/
│   │   ├── sqlite.go
│   │   └── retention.go
│   ├── files/
│   │   ├── browser.go
│   │   ├── upload.go
│   │   └── download.go
│   ├── api/
│   │   ├── metrics.go
│   │   ├── processes.go
│   │   ├── history.go
│   │   └── files.go
│   ├── auth/
│   └── config/
├── web/
│   ├── src/
│   │   ├── views/
│   │   ├── components/
│   │   └── api/
│   └── package.json
├── configs/
│   └── config.example.yaml
├── migrations/
├── go.mod
└── README.md


前后端分离开发，但生产环境最终由 Go 后端一起提供 API 和静态页面。
六、API 设计
接口	用途
GET /api/system/current	当前系统指标
GET /api/system/history	查询历史曲线
GET /api/processes	当前进程列表
GET /api/processes/:pid	进程详情
POST /api/processes/:pid/signal	发送允许的进程信号
GET /api/bots	Bot 资源汇总
GET /api/files	浏览文件夹
GET /api/files/download	下载文件
POST /api/files/upload	上传文件
POST /api/files/operations	文件操作
GET /api/events	操作审计记录
WS /api/stream	实时监控推送
涉及进程操作时，除了 PID，还应提交进程启动时间并在服务端复核，防止 PID 被复用后误操作其他进程。
七、安全与资源开销
这个工具最敏感的不是监控，而是文件操作和进程控制。它实际上具备一部分远程管理权限。
我建议：
1. 默认只绑定 127.0.0.1，通过 Tailscale 或 SSH 隧道访问。
2. 使用登录认证、加密的会话 Cookie、CSRF 防护和操作审计。
3. Go 服务使用专用非 root 用户运行。
4. 文件访问由 Linux 权限和配置的目录白名单共同控制。
5. 禁止在默认进程列表中暴露完整命令行里的 Token、密码和其他密钥。
6. 结束进程、递归删除等危险操作必须二次确认。
7. 对数据库大小、采样频率、查询耗时、文件下载并发设置限制。
内存目标可以定为：
指标	第一版目标
空闲 RSS	30–60 MB
常规监控 RSS	尽量低于 100 MB
CPU 平均占用	尽量低于 1% 单核
服务数量	1 个 Go 后端
独立数据库进程	0
是否需要 Docker	不需要
这些是设计与压测目标，不是对实际占用的保证。进程数量、采样频率、前端连接数和数据库驱动都会影响资源开销。
八、建议的开发顺序

第一阶段：监控 MVP
实现 Go 单进程运行、CPU/内存/Swap/磁盘/网络采集、实时仪表盘和进程列表。
目标：先能发现到底是什么占用了 Grokbot 主机内存。




第二阶段：历史数据
引入 SQLite、历史采样、数据清理、时间范围筛选、曲线图及进程历史。
目标：能够追查昨天、上周的内存增长。




第三阶段：文件管理
完成目录浏览、上传下载、文本编辑、文件操作和安全权限校验。
目标：不通过 SSH 也能方便地管理 Bot 配置和日志。




第四阶段：Bot 专项管理
识别不同 Bot，关联子进程，统计资源趋势、内存峰值、重启次数，并加入资源告警。
目标：从普通 Linux 监控进化成专门的 Grokbot 资源管理面板。



后续还可以加入 Web 终端，使用 xterm.js 实现浏览器终端界面，但这一功能风险较高，应放在后续版本并采用单独授权和严格权限隔离。


GitHub



九、最终技术选型
建议采用：Go 单体后端 + Vue 3 + SQLite


后端
Go + net/http

前端
Vue 3 + TypeScript

历史存储
SQLite

系统采集
gopsutil

可视化
ECharts

部署
单个 Linux 服务



还有一个值得在正式编码前验证的前提：Grokbot 云主机是否允许你持久运行自己的服务、安装二进制程序、开放或转发端口，以及访问 Linux 的 /proc 和工作目录。 如果它是受限的托管容器，能看到的进程、文件以及可执行的管理操作可能受到隔离。
我的建议是先做一个真正可部署的 MVP，而不是一开始开发完整的服务器管理平台。第一版先把 实时监控 + 进程排行榜 + SQLite 历史记录 + 文件管理 四项做好，再为 Bot 管理增加专门功能。这样开发成本、资源占用和后期维护复杂度都比较可控。