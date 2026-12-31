# 用户场景覆盖

本文把开源前评估里的 23 个陌生用户场景固化成仓库内清单。评分沿用评估口径：`1` 表示有自动化测试直接覆盖该用户动作，`0.5` 表示只覆盖一部分或只测内部函数，`0` 表示没有。SKIP 不算通过。

当前测试覆盖按场景合计 **18.0 / 23 ≈ 78%**，达到本轮目标（≥75%）。用户文档覆盖不在本文件的交付范围内。

冒烟入口：

```sh
python3 scripts/acceptance/stranger_smoke.py
```

脚本使用隔离 `HOME`、临时目录和随机回环端口，逐项打印 `PASS` / `FAIL` / `SKIP` / `XFAIL`，并把 JSON 摘要写到 `.artifacts/smoke/<UTC>-<id>/summary.json`。任一 `FAIL` 时退出码非零。`XFAIL` 预留给已知产品缺陷；当前 main 上原先的两处缺陷已修复，冒烟不再依赖 XFAIL。

GitHub 托管工作流见 [`.github/workflows/smoke.yml`](../../.github/workflows/smoke.yml)：`ubuntu-latest` 跑完整 Linux 安装路径；`macos-latest` 跑源码构建和本机可执行的场景，npm 与 `install.sh` 在非 Linux 上标记 SKIP。

本地 Release 安装器用 `BOT_VM_OPS_RELEASE_BASE` 指向回环 HTTP 根地址（例如 `http://127.0.0.1:<port>`）。该变量也可覆盖 `--base-url`。未设置时，安装器仍然只接受 HTTPS。离线文件路径继续使用已有的 `--asset-dir`。

## 覆盖表

| # | 用户场景 | 分 | 现有测试 | 本轮冒烟 | 说明 |
| --- | --- | --- | --- | --- | --- |
| 1 | 了解这是什么、需要什么前提 | 0 | 无 | 无 | 文档场景，不由本冒烟脚本证明 |
| 2 | npm 安装 | 1 | `tests/test_distribution.py`（离线打包）、`tests/test_npm_release.py` | `install.npm_pack`：按发布布局 `npm pack` 后装进临时 prefix | 公开 registry 安装见 `install.public_registry`（SKIP，需网络） |
| 3 | GitHub Release 的 `install.sh` | 1 | `tests/test_distribution.py`（离线 `--asset-dir`）、`tests/smoke/test_install_override.py` | `install.release_http`、`install.release_asset_dir` | 公开 `releases/latest` 需网络，本冒烟用本地产物 |
| 4 | 源码目录 `install-bin.sh` + `run.sh` | 1 | `tests/test_distribution.py::test_copy_survives_node_modules_restore_and_run_forwards_arguments` | `build.from_source` 覆盖 `cargo build` 产物可运行 | `install-bin.sh` 仍从 npm 拉已发布版本，公开安装 SKIP |
| 5 | 给 Agent 安装 Skill | 0.5 | `tests/skill_bot_vm_ops.rs`（核对文本与 CLI，不测安装） | `install.skills_cli` SKIP | 需要网络和公开仓库 |
| 6 | 首次 `doctor` | 1 | `tests/doctor.rs` | `doctor.fresh_home`：接受文档化的非零退出，并断言检查项和消息 | 无 systemd 时退出码 1 是预期诊断，不是安装失败 |
| 7 | 首次启动、找到 token、登录 | 1 | `tests/cli.rs`、`tests/runtime_paths.rs`、e2e `01-auth` | `first_run.npm` / `first_run.release` / `first_run.source`：health、token 0600、登录、无 CSRF 写拒绝 | |
| 8 | 后台运行 `server start/stop/restart/status/log` | 1 | `tests/server_commands.rs` | `daily.server_commands` | 仅 Linux；macOS 上 SKIP |
| 9 | 重启或平台回收后常驻 | 0 | 无 | `persist.reboot` SKIP | 仓库未发布 systemd user unit 或守护脚本 |
| 10 | 实时监控、历史、进程 | 1 | `tests/api.rs`、`history_*.rs`、e2e `02`–`04` | `daily.monitor_cli`：`system current`、`processes list` | |
| 11 | 文件控制台浏览、上传下载 | 1 | `tests/files.rs`、`files_permissions.rs`、e2e `05-files` | `daily.files`：list / upload / download | |
| 12 | 视频、音频预览和拖动播放 | 1 | e2e `06-preview`、`tests/files.rs` | `daily.review_pack` 对审阅包内小 mp4 发 Range，断言 206 | 控制台播放器仍由 e2e 覆盖 |
| 13 | PDF、Office 预览 | 0.5 | `tests/files.rs`（PDF Content-Type）；`scripts/browser_smoke.cjs` 需手动跑 | `preview.pdf_office` SKIP | 需要浏览器，不在本 CLI 冒烟里 |
| 14 | 审阅包登记、预览、打开链接、撤销 | 1 | `tests/review_api.rs`、e2e `08-review`、`tests/skill_review_pack.rs` | `daily.review_pack`：登记、申请预览、打开分享页 200、撤销后 404 | `daily.review_link_domain` 断言默认链接落在回环地址，而不是作者域名 |
| 15 | Cloudflare Tunnel 远程打开面板 | 0 | 仅有 `--web-origin` / Host 单测 | `remote.cloudflare` SKIP | 需要网络和 Cloudflare 凭据 |
| 16 | Tunnel 前加 Cloudflare Access | 0.5 | `tests/api.rs::top_level_document_navigation_accepts_access_and_cross_site_links` | `remote.cloudflare` SKIP | 无真实 Access 往返 |
| 17 | 追加授权目录 `roots add/list/remove` | 1 | `tests/roots.rs`、`cli_offline.rs` | `daily.roots_add_list`；`roots.list_without_token` 断言服务未启动时也能列出根目录 | |
| 18 | Bot 列表、日志、诊断 | 1 | `tests/bot_*.rs`、`cli_bots.rs`、e2e `07-bots` | `daily.monitor_cli` 含 `bots list` | |
| 19 | 升级 | 1 | `test_distribution.py::test_install_and_upgrade_preserve_data`、`test_npm_release.py` | `upgrade.npm_reinstall`、`upgrade.installer_reinstall`：当前版本覆盖安装后 token/数据仍在 | `upgrade.previous_tag` SKIP（需已发布旧版本） |
| 20 | 卸载并保留数据 | 1 | `test_distribution.py::test_real_offline_npm_pack_install_and_uninstall` | `uninstall.npm`、`uninstall.installer`：二进制消失，token 留下 | |
| 21 | 常见错误 | 1 | `cli_offline.rs`、`doctor.rs`、`audit_api.rs`、校验和失败用例 | `daily.second_instance`、`daily.common_errors`（服务未起、token 不对） | 第二实例目前报 history database already used |
| 22 | 故障恢复 | 0.5 | `storage_migrations.rs`、`storage_queue.rs`、`runtime_limits.rs`；`scripts/acceptance/lifecycle_probe.py` 需手动跑 | 无 | 未接入本冒烟 |
| 23 | 从源码构建 | 1 | CI 构建 | `build.from_source`：`cargo build --release` 后 `--version` 与首次启动 | |

合计：`1+1+1+1+0.5+1+1+1+0+1+1+1+0.5+1+0+0.5+1+1+1+1+1+0.5+1 = 18.0`，`18.0 / 23 ≈ 78.3%`。

评估基线是 `15.0 / 23 ≈ 65%`。本轮把场景 2、3、17、19、20、23 从部分覆盖补成直接覆盖用户动作。

## 已知 XFAIL

当前没有仍在复现的产品缺陷需要记为 XFAIL。`roots list` 在无 token 时失败、以及审阅包默认指向 `vmops.droplink.cloud`，已由 main 上的后续修复覆盖；冒烟现在把这两项当作必须通过的回归。

## 长期 backlog

| # | 事项 | 对应场景 |
| --- | --- | --- |
| L1 | e2e 补 PDF、Office 预览、审阅包窄屏、远程 Origin | 13、14、15 |
| L2 | 安装矩阵：ARM64 实机、无 Node、无 systemd | 2、3、6 |
| L3 | 提供 systemd user unit 或守护脚本，并测试重启恢复 | 9 |
| L4 | 跨版本升级（已发布旧版 → 新版，历史库迁移，token 保留） | 19、22 |
| L5 | 第二实例报错写明已有实例在运行；启动日志改为面向用户 | 21 |
| L6 | CLI 帮助和错误信息与文档语言一致 | 21 |
| L7 | 把 lifecycle、性能、文件矩阵验收脚本接入定期 CI | 22 |
| L8 | 通用版 review-pack Skill 随仓库发布并测试安装 | 5、14 |
| L9 | 卸载时可选删除数据并给出提示 | 20 |
| L10 | 发版时重跑本清单并更新覆盖率 | 全部 |
| L11 | 公开仓库后，用真实 npm / GitHub Release 再跑一遍安装冒烟 | 2、3、5 |
| L12 | 在有凭据的专用环境验收 Cloudflare Tunnel 与 Access | 15、16 |

每次发版应重新运行 `python3 scripts/acceptance/stranger_smoke.py`，并按上表更新分数。公开 registry、Skill 安装和 Cloudflare 场景在具备网络与公开产物之前保持 SKIP。
