# 慢客户端与崩溃恢复验收

`scripts/acceptance/lifecycle_probe.py` 只启动一份临时 Bot VM Ops 服务，并把 HOME、XDG、TMP、配置、token、上传根目录与 SQLite 数据库都放在一个 `TemporaryDirectory` 中。服务只绑定数值 loopback 地址；HTTP 请求禁用代理和重定向。工具不连接 Bot、用户目录、外网服务或已运行的服务。

先运行工具自身的假服务和协议回归，再对临时应用服务做短场景：

```sh
python3 -m unittest discover -s tests -p test_lifecycle_probe.py -v
python3 scripts/acceptance/lifecycle_probe.py \
  --binary target/debug/bot-vm-ops \
  --report .artifacts/task-loop/V02/lifecycle-probe.json
```

`--binary` 必须是当前应用的可执行文件；脚本不会触发 Rust 构建。缺少可执行文件时记录 `unverified` 并返回 2。任何场景失败、服务未能清理或数据库恢复不完整都会保留失败报告并返回非零。报告的同名 `.service.log` 与重启日志保留有界 stderr 样本；报告路径必须位于仓库 `.artifacts/` 内。

验收场景和观测量：

| 场景 | 负载与通过条件 |
| --- | --- |
| WebSocket 慢客户端 | 临时服务将单快照间隔设为 250 ms、客户端上限设为 2。应用每连接写缓冲上限为 256 KiB，发送等待上限为 2 秒。一个客户端握手后不读取消息，另一个客户端维持读取；第三个连接必须收到 `503 stream_limit`。释放一个连接后必须能重用名额。暂停最长 20 秒，恢复读取最多 256 帧 / 1 MiB / 3 秒；慢连接断开，或观察到旧样本被跳过且最新样本在 2 秒内到达，才算通过。期间轮询临时服务并记录服务 FD 样本。 |
| 中断上传 | 声明 1 MiB 上传，仅发送 64 KiB 后关闭连接。必须先观察到 `.bot-vm-upload-*` 部分文件，再确认临时文件和最终目标都不存在。 |
| 崩溃与数据库恢复 | 确认临时 SQLite API 已写入历史点后强制终止服务；检查崩溃后的 `PRAGMA integrity_check`，记录 SQLite schema、数据库/WAL/SHM 大小和行数，核对最细分辨率历史行内容指纹，并确认上传临时目录为空。重用同一临时端口、token 和数据库启动服务，再查询历史 API、确认崩溃前的样本仍可读并重复完整性检查。已打开的 WebSocket 必须观察到 EOF/关闭。中断上传清理与服务崩溃是两个依次执行的场景；此工具不在上传写入过程中强杀服务。高分辨率聚合层检查完整性和总行数，不逐行比对内容。 |
| 清理 | 正常关闭重启服务、关闭所有探针套接字并删除临时根目录；报告列出启动/停止子进程、各阶段连接、FD、上传临时文件与根目录清理结果。 |

显式边界：最多 2 个活动 WebSocket；服务子进程同时最多 1 个、先后最多启动 2 次；最多 1 个 FD 采样辅助子进程；250 ms 快照频率；慢客户端暂停 1–20 秒；启动等待最多 30 秒；活跃阶段设 165 秒 wall-clock watchdog，并规划 15 秒清理预留（合计目标 180 秒）。Python 信号只能在解释器恢复执行时处理，长 C 调用或文件系统调用可能延迟 watchdog；预检哈希和最终报告写入不计入，清理预留也不是硬截止。一次上传最多发送 64 KiB；HTTP 响应最多 1 MiB；WebSocket 排空最多 256 帧 / 1 MiB；SQLite 检查拒绝超过 256 MiB 的数据库。服务正常退出等待 5 秒，强制结束再等待 5 秒；清理未成功会使运行失败。Linux 专项和长时间运行仍需后续原生 Linux 场景验证；本工具在 macOS 的通过结果只证明对应本机短场景。
