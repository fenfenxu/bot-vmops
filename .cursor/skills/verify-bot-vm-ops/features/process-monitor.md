# 进程监控

操作者按名称、PID 或状态过滤当前机器上的进程，并在行里看到 PID。本技能不对这些进程发信号。

## Sub-features

- `process-open` 打开进程表。
- `process-search` 用搜索框缩小到一个已知 PID。
- `process-row` 匹配行带有该 PID。

## How to get to it (user POV)

- 登录后点击侧栏「进程监控」。
- 在「搜索进程」框输入文字并搜索。

## Driving it with verify-bot-vm-ops

Preconditions:

- `doctor` 为 `ready`。进程表使用采集器缓存；`warming_up` 时表是空的或仍在加载。
- 已登录。
- 从 `doctor` 已知这次 serve 的 pid，用它做搜索词。不要挑选一个无关的系统进程去做结束操作。

- **打开进程页。** 点击按钮 `进程监控`。搜索框的可访问名字是 `搜索进程`。
- **搜索本次服务。** 在 `搜索进程` 输入 doctor 记录的 pid，提交按钮 `搜索`。出现一行，其 `data-process-pid` 等于这个 pid。
- **确认没有发信号。** 不点击行内的停止或信号控制。搜索之后该 pid 的 `/proc/<pid>/cmdline` 仍然包含这次的 `--data-dir`。

本交接证明没有执行这一页。不要把文件管理的 `drive` 写成进程页已验证。

## Gotchas

- 进程身份是 PID 加上启动时间。只凭 PID 不能认定还是同一个进程。本页验证只搜索，不发信号。
- 搜索框最多 128 个字符。把 pid 的十进制原文放进去即可。
- 表分页每页有上限。若 pid 不在第一页，搜索必须把 `matched` 结果缩小到能看见的行，而不能只断言 HTTP 200。
