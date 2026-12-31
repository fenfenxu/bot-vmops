# Bot VM Ops agent guide

## 先读什么

- 功能、架构和技术选型变更前读 `design.md`；它是当前实施依据，Go 草案仅为归档。
- 修改构建、测试、验收工具，或交付功能前读 `docs/dev/engineering.md`。
- 查阅或摘取上游实现时读 `references/README.md` 和 `references/manifest.json`；具体入口见 `docs/research/open-source-projects.md`。

## 工作边界

应用采用 Rust + Vue 3 + SQLite，目标是 Linux x86_64 / aarch64 的单二进制。根目录 `Cargo.toml` 和 `web/package.json` 是应用入口；初始化时提交固定工具链与锁文件，并接入现有验证脚本。当前完成度以本地代码和验证报告为准，设计目标不等于已实现能力。

`references/*/` 是独立上游仓库，仅用于阅读；修改、构建和测试默认只针对本项目。摘取代码记录源文件、commit、许可证和修改内容；1Panel 默认只作行为参考。

开始工作时查看本地文件和根目录 Git 状态；未初始化 Git 时如实说明，不能把上游仓库的 Git 状态当成本项目状态。保留用户已有修改及其他任务正在创建的文件。

## 实现约束

- collector 复用采样状态；进程身份用 PID + 启动时间，操作前复核。
- 阻塞采集和 SQLite 操作隔离到专用线程；队列、缓存、并发及查询结果有明确上限。
- Web、CLI 和后续 MCP 复用应用服务、鉴权及审计；CLI JSON 写 stdout，日志写 stderr。
- 文件操作约束授权根目录、软链接与竞态，上传下载使用有界流；测试使用临时目录和模拟进程，避免操作真实 Bot 和用户文件。
- 不可读取的指标标为 unavailable；Linux 行为由 Linux 测试证明，macOS 检查只证明对应本机范围。
- 发布顺序是前端构建、Rust release 构建、脱离源码目录验证内嵌资源。资源目标以实测证据判断。

## 修改与完成

1. 定义这次修改可观察的成功条件，再实现最小完整改动。
2. 修复 bug 时增加能复现旧问题的回归用例；为进程、文件权限、存储和队列边界使用行为测试。文案与低风险可逆改动用直接检查。
3. 按交付级别选择一套公共验证：工具和基础工程运行 `make verify`；应用交付运行 `make verify-app`（它包含完整检查并强制要求应用存在，替代 `make verify`）；产物交付再运行 `make build`。任务内先运行相关专项检查；失败后修复并重跑受影响项。
4. Linux 专项和发布验收按 `docs/dev/engineering.md` 的场景执行。缺少环境、代码或凭据时记录未验证项；SKIP 不等于通过。
5. 交付说明包含行为变化、实际执行命令、报告路径及剩余限制。只有完成对应检查才声明通过；修改工程入口后同步文档。

## Skills

Skills 提供工作方法，仓库脚本提供可复现证据。按任务使用当前环境提供的调试、代码审查或文档 skill；必要 skill 不可用时说明并沿仓库命令继续。长期约束写在此文件，分支场景写在工程文档，执行逻辑写在脚本；保持单一来源，避免复制完整 skill 或新增空壳 skill。

验证 Web 控制台时读 `.cursor/skills/verify-bot-vm-ops/SKILL.md`。改 `src/session.rs` 的登录锁定（`LoginLimiter` 与 `login`）时读 `.cursor/skills/verify-login-lockout/SKILL.md`。地图或被检查代码漂移后，分别用 `/maintain-verification-skill` 和 `/maintain-formal-verification-skill` 复核。不要把技能正文复制到本文件。
