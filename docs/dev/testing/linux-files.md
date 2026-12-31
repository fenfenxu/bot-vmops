# Linux 文件边界验收矩阵

`scripts/acceptance/files_matrix.py` 在原生 Linux 上以当前普通用户运行文件管理行为测试，并把逐场景结果保存为 JSON 报告和日志。工具不使用 sudo、不启动常驻服务；Rust 测试使用隔离临时目录，Cargo 编译目录也会在运行结束后清理。它先检查 cargo/rustc 工具链；`RUSTUP_AUTO_INSTALL=0` 可避免自动安装，依赖使用 Cargo 离线模式。

```sh
python3 scripts/acceptance/files_matrix.py
python3 scripts/acceptance/files_matrix.py --timeout 600
python3 scripts/acceptance/files_matrix.py --report .artifacts/task-loop/V05/files-matrix.json
```

默认超时为每个场景 300 秒。报告默认写入 `.artifacts/task-loop/V03/`；日志保存在相邻的 `.logs/` 目录。`--report` 必须指向仓库 `.artifacts/` 下的路径，以免覆盖项目文件。Rust 行为场景还会检查目标测试名确实以 `ok` 结束，且 libtest 汇总为恰好 1 passed、0 failed、0 ignored、0 measured。其他测试的 `filtered out` 数量可以大于 0；Cargo 返回 0 但目标测试没有运行或测试名不匹配会判 `fail`。

| 场景 | 证据来源 |
| --- | --- |
| 普通用户与临时目录可写 | 当前有效 UID 和临时目录写入探针 |
| 只读目录 | 临时目录 `0555` 权限位拒绝写入的环境探针 |
| Rust 工具链 | `cargo --version` 与 `rustc --version`，未准备好时停止行为测试并标记未验证 |
| 跨目录移动 | `files_complete_workflow_and_audit_without_contents`，从子目录移动到授权根目录 |
| 软链接与硬链接边界 | `path_escapes_symlinks_both_move_ends_and_protected_names_are_denied` |
| 软链接替换竞态 | `swapping_parent_to_outside_symlink_never_reads_outside` |
| 中断上传清理 | `file_api_upload_download_rejects_large_and_cleans_failed_stream` |

环境探针只证明本次 Linux 用户和临时文件系统具备普通用户、只读目录场景所需的权限语义。当前 `tests/files.rs` 没有在只读授权根目录上调用 `FileService` 的行为用例，因此该探针不代表应用在只读根目录下的完整 API 行为验收。

macOS、有效 UID 为 0、缺少 cargo/rustc 或权限前置条件不成立时，报告会把未能执行的场景标为 `unverified` 并返回非零状态。子命令失败或超时标为 `fail`；超时后会终止其进程组。`unverified` 和 `SKIP` 都不算 Linux 验收通过。Linux 原生执行由后续 Linux 任务完成。
