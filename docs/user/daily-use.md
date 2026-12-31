# 日常使用

先保证服务在跑：`bot-vm-ops health --json`。浏览器登录后使用控制台；下面的 CLI 命令与网页走同一套本机服务。

## 控制台页面

登录 `http://127.0.0.1:9876` 后，侧栏通常包括：

- **总览**：CPU、内存、Swap、进程数、网卡速率、磁盘读写。不可读的指标显示为不可用，不会显示成 0。
- **进程**：搜索、按 CPU 或内存排序。Linux 上可展开线程。
- **历史**：1 小时到 30 天等范围，数据在服务重启后仍可查询。
- **文件**：见下一节。
- **Bot**：已登记 Bot 的状态、日志和诊断。
- **审阅包**：见 [审阅包](review-packs.md)。
- **审计**：登录和文件操作记录，不含文件内容和 token。

控制台和登录页可切换中文 / English。

## 文件管理

启动时加上 `--file-root`，或之后用 `roots add` 追加目录。网页里可以浏览、搜索、新建、上传下载、编辑 UTF-8 文本、移动和删除。

限制（以当前程序为准）：

- 单文件上传 / 下载上限 64 MiB
- 文本编辑上限 1 MiB
- 删除只支持文件和空目录，需要确认
- 拒绝软链接和越出授权根的路径

预览：常见图片、MP4/MOV/WebM、音频、PDF、Markdown、HTML，以及 XLS/XLSX/CSV、DOCX/PPTX。Office 文件在浏览器里解析，不上传到第三方。旧版 DOC/PPT 请下载后自行转换。

CLI 示例：

```sh
bot-vm-ops files list --json
bot-vm-ops files read config.json --json
bot-vm-ops files upload ./local.txt remote.txt --json
bot-vm-ops files download remote.txt ./download.txt --json
bot-vm-ops files mkdir logs --json
bot-vm-ops files move remote.txt logs/remote.txt --confirm --json
bot-vm-ops files delete logs/remote.txt --confirm --json
```

`move` / `delete` 不带 `--confirm` 时只显示计划，不执行。

## 授权更多目录

```sh
bot-vm-ops roots list
bot-vm-ops roots add /absolute/path/to/dir --mode rw --purpose files --label work
bot-vm-ops roots remove <root-id>
```

- `--mode`：`ro` 只读（默认）或 `rw` 读写
- `--purpose`：`files` 用于文件管理（默认），`grok-agents` 只用于发现、不能当文件根浏览
- 路径必须是已存在的绝对目录，不能是软链接，也不能是 `/`、`/proc` 等系统目录
- 启动时的 `--file-root` 会出现在网页和控制台的根列表里，但不能用 `roots remove` 删掉。`roots list` 只列出 `roots.json` 里由 CLI 追加的根；只有 `--file-root`、尚未 `roots add` 时，CLI 会显示没有已配置的根
- `roots` 只改本地配置，不需要先启动服务，也不读取 token

若服务正在运行，`roots add` / `remove` 会通知它重新加载。同一用户下已有实例占用历史库时，授权仍会写入，但可能看到 `warning: cannot open history for roots audit`。

## Bot 页面

在配置目录放置 `bots.json` 后**重启**服务。格式见 [配置参考](configuration.md)。

```sh
bot-vm-ops bots list --json
bot-vm-ops bots show <bot-id> --json
bot-vm-ops bots logs <bot-id> --path app.log --tail-lines 200 --json
bot-vm-ops bots diagnose <bot-id> --from <unix-ms> --to <unix-ms> --limit 1000 --json
```

日志路径相对于该 Bot 的 `log_root`。没有配置 Bot 时，列表为空是正常的。

## 历史与 doctor

```sh
bot-vm-ops history query --from 1792022400000 --to 1792026000000 --limit 1000 --json
bot-vm-ops doctor --json
```

时间戳是 Unix 毫秒。`doctor` 不启动服务、不读取 token 内容。

## 监控 CLI

```sh
bot-vm-ops system current --json
bot-vm-ops processes list --sort memory --limit 20 --json
bot-vm-ops processes show 123 --json
```

CLI 只连接本机回环 HTTP 地址。
