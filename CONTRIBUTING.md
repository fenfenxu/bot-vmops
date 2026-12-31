# 贡献

欢迎通过 Issue 或 Pull Request 提出需求、缺陷和文档问题。Issue 和 PR 会被当作功能愿望：维护者决定是否采纳，具体实现由维护者安排的自动化流程完成。

请不要在 Issue、PR 或日志里粘贴 token、隧道凭据或真实个人路径。

## 报告缺陷

请尽量附上：

1. `bot-vm-ops --version`
2. 操作系统和架构（`uname -a`）
3. 安装渠道（npm、Release 安装器或源码）
4. `bot-vm-ops doctor --json` 的完整输出
5. 复现步骤和实际 / 期望结果
6. 相关服务日志（`bot-vm-ops server log`），确认其中没有 token

安全问题请按 [SECURITY.md](SECURITY.md) 报告，不要发到公开 Issue。

## 文档

用户文档在 `docs/user/`。开发与验收说明在 `docs/dev/`。
