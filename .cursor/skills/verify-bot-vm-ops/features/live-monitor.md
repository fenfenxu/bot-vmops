# 实时总览

登录后的默认页展示这台机器当前的 CPU、内存、Swap、进程、网络和磁盘。数值来自服务自己的采样，不是页面里写死的数字。

## Sub-features

- `overview-open` 登录后看到总览，而不是停在登录卡。
- `overview-live` 连接状态不再是「正在连接」的初始空态，采样已就绪。
- `overview-leave` 可以离开总览再回来，页面仍是同一个会话。

## How to get to it (user POV)

- 登录后默认就是「实时总览」。
- 在其他页时，点击侧栏「实时总览」。

## Driving it with verify-bot-vm-ops

Preconditions:

- `doctor` 报告 `data.status` 为 `ready`。`warming_up` 时总览还没有可用的 CPU 样本。
- 已按 [登录与会话](./login-session.md) 进入控制台。

- **看见总览。** 登录完成后不要再点别的导航。侧栏按钮 `实时总览` 处于当前页。主区域能看见资源卡片，而不是登录标题「连接你的主机」。`drive` 把这一屏写成 `01-overview.png`。
- **确认采样已就绪。** `doctor` 的 HTTP 200 `ready` 就是这一条的服务端证据。页面上的连接点不再表示尚未拿到第一份可用快照。
- **离开再回来。** 点击 `文件管理`，再点击 `实时总览`。仍不出现登录卡。`drive` 在保存文件之后做了这一步，用来证明会话还在，没有单独把总览当成本轮的完整证明。

## Gotchas

- 健康检查在 CPU 百分比出来之前是 `warming_up`，HTTP 503。这时登录可以成功，但总览还不能当作采样证明。
- 读不到的指标显示为不可用，不要把空白当成 0。
- 实时 WebSocket 默认最多 32 条。打满时新连接得到 503 `stream_limit`。本技能的一轮只用一个页面。
