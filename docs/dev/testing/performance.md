# 固定负载性能采样

`scripts/acceptance/perf_probe.py` 只连接 loopback 上已启动的临时 Bot VM Ops 服务。它不启动或修改服务，也不生成 CPU/内存压力；运行前应准备固定负载并把主机配置、进程数、请求/文件活动等用不超过 1,024 UTF-8 字节的单行说明写进 `--workload`。采样期间只发送带本地 token 的 `GET /api/system/current`，拒绝所有 HTTP 重定向以防凭据被转发，并读取目标服务进程与可选 SQLite 文件的元数据。

每次运行在 `--output-dir` 下创建独立目录，保存 `samples.csv` 原始样本和 `report.json` 汇总。CSV 记录平台、PID、进程启动时间、CPU 累计值与单核百分比、RSS/PSS、FD、线程、API 延迟、数据库/WAL 大小及不可用原因。Linux 使用 `/proc/<pid>/stat` 的 PID 启动 ticks 防止采样到复用 PID；RSS/PSS、FD 或线程因权限/内核差异不可读时留空并注明原因。macOS 可用于本机短试跑，但 PSS/FD/线程会标为不可用；报告不会把它标成 Linux 验收。

## 60 秒试跑

先在临时目录启动服务。不要传 `--file-root`，并保持服务只绑定 loopback：

```sh
RUN_DIR="$(mktemp -d)"
target/release/bot-vm-ops --token-file "$RUN_DIR/token" serve \
  --bind 127.0.0.1:9876 --history-db "$RUN_DIR/history.sqlite" \
  >"$RUN_DIR/service.log" 2>&1 &
SERVICE_PID=$!
```

确认服务日志出现 `listening on http://127.0.0.1:9876` 后，在同一主机运行：

```sh
python3 scripts/acceptance/perf_probe.py \
  --url http://127.0.0.1:9876 --token-file "$RUN_DIR/token" \
  --pid "$SERVICE_PID" --database "$RUN_DIR/history.sqlite" \
  --workload '60s trial; 2 vCPU/2 GiB; no browser; 1 API GET/s; no file transfer' \
  --duration 60 --interval 1 --output-dir .artifacts/performance/60s
```

试跑用来确认服务、凭据、采样和报告链路，不证明长期稳定性或 Linux 架构兼容。服务退出时运行 `kill -TERM "$SERVICE_PID"`。

## Linux 24 小时异步采样

在 Linux x86_64 和 aarch64 上分别运行；保持内核、CPU/RAM 限额、服务构建、采样配置及外部负载一致。记录内核版本、架构、CPU 配额、内存限制、并发客户端、进程/文件数量和负载发生器版本。服务、负载发生器和采样器均应使用临时测试数据，避免真实 Bot 与用户文件。

```sh
mkdir -p .artifacts/performance/24h
nohup python3 scripts/acceptance/perf_probe.py \
  --url http://127.0.0.1:9876 --token-file "$RUN_DIR/token" \
  --pid "$SERVICE_PID" --database "$RUN_DIR/history.sqlite" \
  --workload '24h fixed workload; 2 vCPU/2 GiB; 1 API GET/s; 4 fixed clients; no file transfer' \
  --duration 86400 --interval 1 \
  --output-dir .artifacts/performance/24h/runs \
  --max-output-bytes 67108864 \
  >.artifacts/performance/24h/runner.log 2>&1 </dev/null &
echo $! > .artifacts/performance/24h/runner.pid
```

采样在后台运行。用 `runner.pid` 检查作业，完成后查看 `runner.log` 给出的报告路径；发送 SIGTERM 会保留 `outcome: interrupted` 的非通过报告。不要只凭后台进程退出或 `samples.csv` 存在就判定验收成功。

参数上限是 86,400 秒、0.1–3,600 秒采样间隔和合计 256 MiB 输出；默认输出上限 64 MiB，可设置范围为 16 KiB–256 MiB。HTTP 请求超时为 5 秒；若窗口结束时已有请求在执行，该请求返回后会停止采样，不再启动下一次采样。系统延迟唤醒并越过截止时间时，下一轮会在进程快照前结束；报告同时列出快照实际跨度和按最后一个采样间隔计算的计划覆盖窗口，覆盖不足时标为 `fail`。达到输出上限、PID 消失/复用、API 失败或人为中断也会生成 `outcome: fail`/`interrupted` 报告并返回非零。报告中的采样 `complete` 仅表示本次采样完整；CPU 单核平均 <1%、空闲 RSS <30 MiB、监控 RSS <50 MiB 是 `design.md` 的待测资源目标，不是工具的验收门槛。P95 延迟使用 nearest-rank 统计。

fixture、macOS 运行和 60 秒试跑均不能替代 Linux x86_64/aarch64 实际运行。24 小时趋势、PSS/FD/线程权限边界、数据库/WAL 峰值以及固定负载复现记录应与报告一起审核。
