# 作为服务运行

`bot-vm-ops server start` 会在后台拉起一个 `serve` 进程，但**不会**在开机或重新登录后自动启动。需要常驻时，用下面的 systemd、launchd 或守护脚本。

`server start` / `stop` / `restart` 目前只在 Linux 上可用。`status` 和 `log` 只读本地状态文件。

## server 子命令

```sh
bot-vm-ops server start --file-root "$HOME"
bot-vm-ops server status
bot-vm-ops server log --lines 100
bot-vm-ops server restart
bot-vm-ops server stop
```

- `start` 接受与 `serve` 相同的参数，并保存下来供 `restart` 使用。
- 已经在跑时再次 `start` 是幂等的。
- `restart` 需要之前成功 `start` 过，否则会提示先运行 `server start`。
- `log --follow` 持续输出。`log` 也接受别名 `logs`。
- 状态和日志默认在 `$HOME/.local/state/bot-vm-ops/`（可用 XDG 或 `--log-dir` 改变）。

前台调试仍用 `bot-vm-ops serve ...`。不要同时对同一数据目录再起第二个实例。

## systemd 用户服务

示例文件：[docs/examples/bot-vm-ops.service](../examples/bot-vm-ops.service)

```sh
mkdir -p "$HOME/.config/systemd/user"
cp docs/examples/bot-vm-ops.service "$HOME/.config/systemd/user/bot-vm-ops.service"
# 按实际二进制路径修改 ExecStart
systemctl --user daemon-reload
systemctl --user enable --now bot-vm-ops.service
systemctl --user status bot-vm-ops.service
```

若希望注销后仍运行：

```sh
loginctl enable-linger "$USER"
```

没有 systemd 的环境不要用这一节，改用 `server start` 或下面的守护脚本。

## launchd（macOS）

官方安装包目前是 Linux 二进制。若你在 macOS 上从源码构建并运行，可用示例：[docs/examples/cloud.bot-vm-ops.plist](../examples/cloud.bot-vm-ops.plist)

```sh
mkdir -p "$HOME/Library/LaunchAgents"
cp docs/examples/cloud.bot-vm-ops.plist "$HOME/Library/LaunchAgents/cloud.bot-vm-ops.plist"
# 编辑 plist 里的程序路径后再加载
launchctl load "$HOME/Library/LaunchAgents/cloud.bot-vm-ops.plist"
```

macOS 上 `server start/stop/restart` 会拒绝执行，请用 launchd 或前台 `serve`。

## 简单守护脚本

仓库提供示例脚本 [docs/examples/keep-alive.sh](../examples/keep-alive.sh)：进程退出后等待几秒再拉起。它不能保证平台回收或重建后仍在。

```sh
chmod +x docs/examples/keep-alive.sh
BOT_VM_OPS_BIN="$HOME/.local/bin/bot-vm-ops" \
  docs/examples/keep-alive.sh --file-root "$HOME"
```

用 `nohup` 放到后台时，把日志写到自己的文件，并记下 PID，便于之后停止。

## 更新之后

升级二进制后需要重启服务，新版本才会生效。systemd 用户：

```sh
systemctl --user restart bot-vm-ops.service
```

`server` 渠道：

```sh
bot-vm-ops server restart
```
