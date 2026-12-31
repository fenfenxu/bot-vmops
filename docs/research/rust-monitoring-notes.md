# Rust 单二进制监控参考

调研日期：2026-10-13。目标为 Rust + Axum/Tokio/clap/rusqlite + Vue 3，SQLite 和前端资源随主程序部署，不依赖 Go runtime。以下仅引用官方仓库和 crate 文档；实现建议是面向本项目的判断。

| 项目 | 许可 | 推荐源码入口 | 历史存储与复用边界 |
| --- | --- | --- | --- |
| [bottom](https://github.com/ClementTsang/bottom) | [MIT](https://github.com/ClementTsang/bottom/blob/main/LICENSE) | [src/collection.rs](https://github.com/ClementTsang/bottom/blob/main/src/collection.rs)：采集调度、缓存和降频；[collection/processes](https://github.com/ClementTsang/bottom/tree/main/src/collection/processes)：Linux 进程采集；[collection/linux/cgroups.rs](https://github.com/ClementTsang/bottom/blob/main/src/collection/linux/cgroups.rs)：cgroup v1/v2 CPU、内存及限额；[app/data/process.rs](https://github.com/ClementTsang/bottom/blob/main/src/app/data/process.rs)：进程树数据组织。 | [app/data/store.rs](https://github.com/ClementTsang/bottom/blob/main/src/app/data/store.rs) 与 [time_series.rs](https://github.com/ClementTsang/bottom/blob/main/src/app/data/time_series.rs) 使用内存时间序列和 prune，**不是 SQLite 历史数据库**。采集器依赖 UsedWidgets、DataFilters 等 TUI 状态；cgroup 代码主要读取当前挂载视图根位置，不能直接替代完整 Bot cgroup 树归属。 |
| [below](https://github.com/facebookincubator/below) | [Apache-2.0](https://github.com/facebookincubator/below/blob/main/LICENSE) | [below/procfs](https://github.com/facebookincubator/below/tree/main/below/procfs)：进程与 /proc；[below/cgroupfs](https://github.com/facebookincubator/below/tree/main/below/cgroupfs)：cgroup 文件解析；[model/src/collector.rs](https://github.com/facebookincubator/below/blob/main/below/model/src/collector.rs)、[process.rs](https://github.com/facebookincubator/below/blob/main/below/model/src/process.rs)、[cgroup.rs](https://github.com/facebookincubator/below/blob/main/below/model/src/cgroup.rs)：采样、差值及资源模型。 | [store/src/lib.rs](https://github.com/facebookincubator/below/blob/main/below/store/src/lib.rs) 是分片追加 data/index 文件、CBOR、可选 Zstd/字典压缩、CRC，**不是 SQLite**。适合参考记录与回放思路；[README](https://github.com/facebookincubator/below#readme) 明确不支持 cgroup v1。整套终端 UI、模型、记录格式与本项目 Web/SQL 查询接口不同，宜选取模块或重新实现接口。 |

两者许可允许按条件复制和修改，并非禁止复用。工程上避免整套移植，以免连带引入 TUI、采集配置和存储格式。实际摘取时固定 commit、检查逐文件第三方来源，保留 MIT 版权/许可或 Apache-2.0 许可与适用 NOTICE，并注明 Apache 文件修改。

## 集成建议

- **SQLite：**启用 `rusqlite` 的 `bundled`。官方 [README](https://github.com/rusqlite/rusqlite#notes-on-building-rusqlite-and-libsqlite3-sys) 说明其通过 `cc` 编译并链接内置 SQLite C 源码；部署无需单独安装 SQLite 库，构建/交叉编译仍需目标 C 工具链。这不等于整个程序自动静态链接，Linux libc 等依赖仍需通过产物检查确认。
- **阻塞数据库：**`rusqlite::Connection` 是 [Send、非 Sync](https://docs.rs/rusqlite/latest/rusqlite/struct.Connection.html)，SQL 操作同步执行。建议一条专用数据库线程拥有写连接，用有界命令队列与 Tokio 通信并批量提交；历史查询可用少量独立读连接配合受限 `spawn_blocking`。Tokio 官方 [spawn_blocking](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html) 支持隔离阻塞工作，但已启动任务不能由 abort 停止；持续工作适合专用线程。因此须限制查询点数、队列和耗时，别在 Axum async handler 中直接执行 SQL，也别持连接锁跨 await。
- **WebSocket：**启用 Axum `ws` feature，用 [WebSocketUpgrade::on_upgrade](https://docs.rs/axum/latest/axum/extract/ws/index.html) 建立连接；官方示例也给出拆分收发。建议一个采样任务缓存最新快照，连接订阅同一份数据；升级前验证会话与 Origin，设置消息大小和慢连接策略，避免每个浏览器触发单独采集。
- **前端嵌入：**Vue 3 构建为 `web/dist` 后再构建 Rust。优先 [rust-embed](https://docs.rs/crate/rust-embed/latest)：release 将文件嵌入，默认 debug 从磁盘读，验收单二进制时使用 release 或 `debug-embed`；使用环境变量路径需 `interpolate-folder-path`。另一方案 [include_dir](https://docs.rs/include_dir/latest/include_dir/) 总是编译时嵌入目录，建议 `include_dir!("$CARGO_MANIFEST_DIR/web/dist")`，避免工作目录歧义。仅嵌入 dist，HTTP 层明确 MIME、缓存和 SPA fallback；`/api` 的 404 不应回退成前端 HTML。

建议先按自己的 Snapshot/ProcessIdentity/BotIdentity 模型封装采集，参考 bottom 做进程榜单，参考 below 做 cgroup v2 与前后采样差值，历史数据继续自行落 SQLite；这与单二进制目标一致。
