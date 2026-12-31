# Bot VM Ops 控制台验证地图

驱动前先读本索引，再打开对应功能文件。主表面是内嵌 Web 控制台。CLI 使用同一个服务上的 Bearer token，不是本地图的一条浏览器功能。公开审阅页是审阅包功能的一部分，凭据是 URL 里的 token，不是控制台会话。

## Baseline preconditions

- 用 `.cursor/skills/verify-bot-vm-ops/scripts/verify-bot-vm-ops.mjs launch` 启动，不要复用别人的 `127.0.0.1:9876`。
- 数据目录和文件根都在临时目录，权限 `0700`，不是符号链接。
- 文件根里已有 `seed-welcome.txt`，内容 `seeded-for-verify`。
- `doctor` 必须报告 Cargo.toml 里的版本、`ready`、这次的 origin 和数据目录。
- 浏览器语言固定为 `zh-CN`（`localStorage['bot-vm-ops.locale']`）。
- 只驱动这次 launch 的 pid。

## Driving conventions

- 除功能文件另写前置条件外，从这次 launch 的干净实例开始。
- 用按钮、对话框、输入框的可访问名字和 `#token`、`#file-target`、`.cm-content`。不用坐标和 Tab 顺序。
- 命令按字面执行。包装脚本是 `node .cursor/skills/verify-bot-vm-ops/scripts/verify-bot-vm-ops.mjs`。
- 文件管理的交接命令是 `drive`，它在一个浏览器进程里做完登录和新建文件。其余功能文件给出各自的浏览器步骤；没有单独的逐步子命令，因为无头浏览器会话不能跨进程保留。
- cleanup 可以删临时目录，不能删 `.artifacts/verify-bot-vm-ops/`。

## Proof and skip reporting

- 同时留下动作后的界面和副作用（磁盘文件、HTTP 状态、cookie 是否对脚本不可见）。
- 每份证据带上功能 id 和入口。
- 前置条件不满足就失败，并把原因写进该功能的 Gotchas。不要改成一条更容易过的路径来充数。
- 没有走的入口写成未验证，不要说另一条路径已经覆盖了它。

## Features

- [登录与会话](./login-session.md) 覆盖凭据登录、HttpOnly 会话和退出。
- [实时总览](./live-monitor.md) 覆盖登录后的资源总览。
- [文件管理](./file-manager.md) 覆盖浏览、新建、编辑保存和再次打开。交接证明驱动的是这一条。
- [进程监控](./process-monitor.md) 覆盖进程搜索。不发送信号。
- [审阅包](./review-pack.md) 覆盖登记目录和打开公开预览页。
