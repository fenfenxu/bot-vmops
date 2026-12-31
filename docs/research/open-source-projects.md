# 文件管理与机器监控：开源实现选型

调研日期：2026-10-13。按更新后的 `design.md` 采用 Rust + Vue 3 + SQLite，关注单二进制、低资源占用、Web/JSON CLI、Bot 环境管理。此前 Go 选型已被替代。

## 推荐与本地源码

共 9 个项目已通过 `git clone --depth 1` 下载到 `references/`，包括新增 4 个 Rust 项目和此前 5 个参考。保留各自 Git 仓库和许可证。克隆的是当时默认分支快照，具体 commit 见 `references/manifest.json`；不是发布依赖版本，未运行或部署这些项目。

### Rust：当前优先参考

| 项目 | 用途 | 复用方式 | 上游许可证 | 本地目录 |
| --- | --- | --- | --- | --- |
| [sysinfo](https://github.com/GuillaumeGomez/sysinfo) | 系统与进程采集，按需刷新 | 正式采用 crate 依赖；本地源码用于核对行为 | MIT | `references/sysinfo/` |
| [dufs](https://github.com/sigoden/dufs) | Rust 文件服务，上传下载、编辑、移动、权限及资源嵌入 | 优先参考文件处理逻辑和回归测试，适配自己的 Axum API | MIT OR Apache-2.0 | `references/dufs/` |
| [bottom](https://github.com/ClementTsang/bottom) | Rust 终端监控、进程树及资源曲线 | 参考采样调度、进程榜单和有界内存历史 | MIT | `references/bottom/` |
| [below](https://github.com/facebookincubator/below) | Linux 资源历史回放、进程与 cgroup v2 | 参考 cgroup 解析、资源归属和采样差值 | Apache-2.0 | `references/below/` |

Rust 快照源码证据：[sysinfo](https://github.com/GuillaumeGomez/sysinfo/blob/515e40d86be11dd9ffb4aa073888eb0a03f4dc0b/src/common/system.rs)、[dufs](https://github.com/sigoden/dufs/blob/158d782aeea490e7cf6dfc99c4ffa777bbec69a5/src/server.rs)、[bottom](https://github.com/ClementTsang/bottom/blob/7d65d62c8310f592727e6a142007f761504c2c8b/src/collection.rs)、[below](https://github.com/facebookincubator/below/blob/bbddf87047e6e548527ab6331af9ad2f610482d8/below/model/src/collector.rs)。

### 跨语言：行为与算法参考

| 项目 | 功能与技术栈 | 在本项目中的用途 | 上游许可证 | 本地目录 |
| --- | --- | --- | --- | --- |
| [FileBrowser Quantum](https://github.com/gtsteffaniak/filebrowser) | Web 文件管理；Go + Vue 3 | 文件页面交互、授权目录及相关测试的补充对照 | Apache-2.0 | `references/filebrowser-quantum/` |
| [Beszel](https://github.com/henrygd/beszel) | 轻量主机监控、历史数据、容器指标、告警；Go + PocketBase，React 前端 | 采集状态管理、计数器差分、历史聚合和保留策略 | MIT | `references/beszel/` |
| [gopsutil](https://github.com/shirou/gopsutil) | Go 系统及进程指标库 | 仅保留采集语义对照，本项目不引入该 Go 依赖 | BSD-3-Clause | `references/gopsutil/` |
| [Prometheus node_exporter](https://github.com/prometheus/node_exporter) | Go 主机指标 exporter | Linux `/proc`、`/sys` 采集、指标单位和设备过滤的补充参考 | Apache-2.0 | `references/node_exporter/` |
| [1Panel](https://github.com/1Panel-dev/1Panel) | 综合 Linux 管理面板；Go + Vue 3 + ECharts | 文件操作流程、主机监控与进程页面的综合参考 | GPL-3.0 | `references/1panel/` |

许可证以上游根目录 LICENSE 为依据。文件或附带组件可能有独立许可，摘取代码时还需核对该文件及依赖。

本次快照的主要证据：[Quantum Go 模块](https://github.com/gtsteffaniak/filebrowser/blob/4bf1ba312ad0b78fa1c72639988cb3661a6494c2/backend/go.mod)、[Vue 前端](https://github.com/gtsteffaniak/filebrowser/blob/4bf1ba312ad0b78fa1c72639988cb3661a6494c2/frontend/package.json)、[Beszel 聚合实现](https://github.com/henrygd/beszel/blob/bb23f99b3eeaced9608e11e280e7c986dba650be/internal/records/records.go)、[gopsutil 进程 API](https://github.com/shirou/gopsutil/blob/6b39ce3f19fadc985b4036b762c451acbedd4f5c/process/process.go)、[node_exporter 磁盘采集](https://github.com/prometheus/node_exporter/blob/638ec72c3ae829810b0617b6ba21626752a50237/collector/diskstats_linux.go)、[1Panel 文件服务](https://github.com/1Panel-dev/1Panel/blob/1ecd4f7f0c24eb1381f682844fc6c7678e84b0e9/agent/app/service/file.go)。

## 建议怎么用

1. **采集直接依赖 sysinfo。** 保持一个 System 实例，按需刷新字段和 PID；CPU 测量保留前次状态。crate 功能和 API 以正式锁定版本为准，sysinfo 最新源码有工具链版本要求。
2. **文件管理优先参考 dufs。** 它使用 Tokio + Hyper，包含流式上传下载和静态资源嵌入，文件权限逻辑与测试可参考；当前是可执行程序，不能直接假定有可导入的文件管理库或 Axum Router。适配本项目统一权限、审计及 API。
3. **进程榜单查 bottom，Bot/cgroup 归属查 below。** bottom 的历史曲线是内存时间序列；below 使用自有 data/index、CBOR/Zstd 存储且支持 cgroup v2。两者都不能直接替代本项目的 SQLite 历史模块。详见 [Rust 技术笔记](rust-monitoring-notes.md)。
4. **历史记录采用 rusqlite，自行设计 SQLite 表。** 参考 Beszel 的聚合与保留策略，按 Rust 模型实现；不要引入 PocketBase/Go 服务。数据库操作放在专用工作线程，通过有界队列处理。
5. **交互和指标对照保留 Quantum、1Panel、node_exporter。** Vue 页面可参考；若复制或改编 1Panel 的代码，需按 GPL 条款处理。gopsutil 仅供旧实现对照，不作为运行依赖。

这些取舍是基于本项目设计和已查阅源码的工程判断，不是实测性能结论。

## 从哪些源码开始读

路径均相对于对应克隆目录。

### sysinfo

- `src/common/system.rs`：按字段/PID 刷新、进程身份及 CPU 采样接口。
- `src/unix/linux/system.rs`、`process.rs`、`cgroup.rs`：Linux 系统、进程与容器资源语义。
- `README.md`：复用 System 状态、按需刷新和文件描述符缓存建议。
- `Cargo.toml`：默认 features、最低 Rust 版本；当前快照默认功能较广，正式实现按需裁剪。

已核对 [官方性能建议](https://github.com/GuillaumeGomez/sysinfo#good-practice--performance-tips)：刷新需要的子集并复用同一 System 实例。其 API 变化需结合锁定版本，不能把在线 latest 示例直接混入不同版本。

### dufs

- `src/server.rs`：PUT 上传、下载 ReaderStream、MOVE/COPY、根目录校验及 include_str/include_bytes 静态资源。
- `src/auth.rs`、`src/args.rs`：授权规则与 CLI 参数。
- `tests/http.rs`、`tests/range.rs`、`tests/auth.rs`、`tests/symlink.rs`、`tests/webdav.rs`：文件传输、权限和路径边界测试。

一次 canonicalize 校验不等于所有竞态已解决，MVP 仍要针对自身文件操作入口验证根目录约束。

### bottom

- `src/collection.rs`、`src/collection/processes/`：采集调度与进程统计。
- `src/app/data/process.rs`：进程树及显示数据。
- `src/app/data/store.rs`、`src/app/data/time_series.rs`：内存历史与清理。
- `src/collection/linux/cgroups.rs`：Linux cgroup 指标与限制。

### below

- `below/procfs/`、`below/cgroupfs/`：Linux procfs、cgroup v2 文件解析。
- `below/model/src/collector.rs`、`process.rs`、`cgroup.rs`：采样差值及进程/cgroup 资源模型。
- `below/store/src/lib.rs`：自定义历史存储，可参考回放设计，正式历史仍用 rusqlite。

以下保留跨语言源码入口，用于行为对照。

### FileBrowser Quantum

- `backend/internal/web/resource.go`：文件资源请求、上传和操作处理。
- `backend/internal/web/download.go`：下载流程。
- `backend/internal/adapters/fs/files/files.go`：文件系统操作。
- `backend/internal/adapters/fs/fileutils/file.go`：流式复制及异常处理。
- `backend/pkg/indexing/iteminfo/utils.go`、`backend/pkg/indexing/symlink_containment_test.go`：实际路径、软链接约束与回归用例。
- `backend/internal/web/resource_permissions_test.go`、`resource_upload_test.go`、`archive_test.go`：权限、上传和归档的测试参考。
- `frontend/src/views/files/ListingView.vue`、`Editor.vue`、`frontend/src/components/prompts/Upload.vue`：列表、编辑和上传交互。

其中有多处 `io.Copy` 与 `filepath.EvalSymlinks`。它们是实现参考，不能据此认定授权根目录已对所有竞态和所有操作安全；本项目仍要验证自身路径约束及写操作。

### Beszel

- `agent/system.go`、`agent/memory_linux.go`：系统和内存统计。
- `agent/network.go`、`agent/disk.go`、`agent/deltatracker/deltatracker.go`：网络、磁盘与计数器差分。
- `internal/records/records.go`：历史记录分层聚合。
- `internal/records/records_rollup_test.go`、`records_deletion_test.go`：聚合与过期数据清理的回归测试。
- `internal/hub/systems/system_realtime.go`：实时系统数据。

### gopsutil

- `cpu/cpu.go`：`Percent` / `PercentWithContext`。
- `mem/mem_linux.go`、`disk/disk_linux.go`、`net/net_linux.go`：Linux 指标。
- `process/process.go`、`process/process_linux.go`：`CreateTime`、`MemoryInfo`、`Percent` 等。

旧 Go 方案的语义对照：`Percent(0)` 依赖同一 Process 对象的前次采样状态，`CreateTime()` 返回 UTC Unix 毫秒。Rust 实现也需要稳定进程身份与采样状态，但具体 sysinfo API 和单位必须另行核对，不能照搬 gopsutil 调用。

### node_exporter

- `collector/cpu_linux.go`、`meminfo_linux.go`、`diskstats_linux.go`、`filesystem_linux.go`、`netdev_linux.go`：Linux 采集实现。
- `collector/device_filter.go`：设备过滤。
- `collector/*_test.go` 与 `collector/fixtures/`：解析、边界条件及指标验证。

应注意 build tags 与 OS 后缀：在 macOS 上阅读或编译成功不能证明 Linux 专用采集逻辑已经验证。

### 1Panel

- `agent/app/service/file.go`、`file_transfer.go`、`agent/utils/files/`：文件操作及传输。
- `agent/app/service/monitor.go`：监控服务。
- `frontend/src/views/host/file-management/`：文件管理页面。
- `frontend/src/views/host/monitor/`：监控页面与设置。

## 未优先克隆的候选

- [原版 File Browser](https://github.com/filebrowser/filebrowser)：Apache-2.0；官方 README 已声明归档并停止后续修复，且列出 runner 和会话处理遗留问题。选择 Quantum 分支作为主要实现参考。
- [Glances](https://github.com/nicolargo/glances)：适合参考进程排行与监控信息组织；Python 技术栈与本项目不匹配。当前许可证细节以上游发布页为准。
- [Netdata](https://github.com/netdata/netdata)：适合研究更全面的采集和可视化；功能与架构超出当前 MVP，现代 UI 另有许可。细节以上游发布页为准。

## 复用与快照管理

- MIT / BSD / Apache 项目的代码摘取需保留对应版权与许可声明；Apache 项目如含 NOTICE，还需按其条款保留适用内容。记录源仓库、commit、文件及改动。
- 克隆目录用于阅读。正式 Rust 依赖用 Cargo 与锁文件管理；应用项目是否提供公开 library API 要单独检查。摘取逻辑时适配本项目接口及测试。
- 已下载的是浅克隆，可以在需要查历史时执行 `git -C references/<项目> fetch --unshallow`。
- `references/manifest.json` 保存本次 URL、分支、commit 和许可证。读取固定快照时不要先 pull；需要更新时主动更新并重新核对。
- 已检查 9 个克隆的 Git 状态、原许可证及列出的源码入口；未运行其构建或测试，尚未测量资源占用。
