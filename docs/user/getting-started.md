# 快速开始

推荐把 [README](../../README.md) 里的 Prompt 复制给 Agent，由 Skill 完成安装、启动和探活。Setup 成功后，若要从手机或其他电脑打开面板，让 Agent 按 Skill 的 Remote access 做 Cloudflare 访问，或按 [远程访问](remote-access.md) 自己操作。下面假设你手动操作，且 `bot-vm-ops` 已在 `PATH` 中。若用了 `$HOME/.local/bin`，把命令写成 `"$HOME/.local/bin/bot-vm-ops"`。

## 1. 检查环境

```sh
bot-vm-ops doctor --json
```

报告写在 stdout。全部检查为 `available` 时退出 0，否则退出 1。没有 systemd、或默认端口 `127.0.0.1:9876` 已被占用时，退出码也会是 1。没有 systemd 仍可用前台 `serve` 或 `server start`。详见 [常见问题](faq.md)。

## 2. 启动服务

后台（Linux）：

```sh
bot-vm-ops server start --file-root "$HOME"
bot-vm-ops server status
```

前台：

```sh
bot-vm-ops serve --file-root "$HOME"
```

`--file-root` 打开文件管理，必须是已存在的绝对目录。省略时只启用监控。

默认监听 `127.0.0.1:9876`。换端口：

```sh
bot-vm-ops server start --bind 127.0.0.1:9988 --file-root "$HOME"
```

服务只接受回环地址。

## 3. 找到 token 并登录

首次启动会生成 token，默认路径：

```text
$HOME/.config/bot-vm-ops/token
```

文件权限为 0600。程序不会在输出里打印 token 内容。用编辑器打开该文件，把内容贴进登录页。不要把 token 发到聊天记录。

浏览器打开：

```text
http://127.0.0.1:9876
```

会话 Cookie 约 8 小时后过期。同一来源 15 分钟内登录失败 5 次会锁定 15 分钟。

## 4. 确认服务可用

另开一个终端：

```sh
bot-vm-ops health --json
bot-vm-ops system current --json
bot-vm-ops files list --json
```

`health` 不需要 token。其余查询需要 token 文件。

若启动时用了非默认端口或 `--token-file`，CLI 要带上同样的选项：

```sh
bot-vm-ops --server http://127.0.0.1:9988 --token-file "$HOME/.config/bot-vm-ops/token" health --json
```

## 常用 serve 参数

| 参数 | 作用 |
| --- | --- |
| `--bind 127.0.0.1:9876` | 监听地址，必须是回环 |
| `--file-root /absolute/path` | 文件管理根目录 |
| `--web-origin https://ops.example.com` | 浏览器实际访问的 Origin |
| `--public-base https://ops.example.com` | 审阅包分享链接的源站 |
| `--config-dir` / `--data-dir` / `--log-dir` | 覆盖默认目录，目录须已存在 |
| `--token-file` | 旧布局的凭据路径 |

完整列表见 [配置参考](configuration.md)。后台与开机自启见 [作为服务运行](service.md)。
