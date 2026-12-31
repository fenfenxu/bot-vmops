# 升级、降级与卸载

先停止服务，再替换程序，然后重新启动。升级和卸载默认**保留** token、配置和历史数据。

```sh
bot-vm-ops server stop
```

若用的是 systemd 或守护脚本，用对应方式停止。

## npm

检查是否有新版本：

```sh
bot-vm-ops update --check
```

升级到 latest：

```sh
bot-vm-ops update
```

安装指定版本（可用于降级）：

```sh
bot-vm-ops update --version X.Y.Z
```

把 `X.Y.Z` 换成 registry 里实际存在的版本。不指定版本时，`update` 不会降级。

`update` 只对 npm 安装的启动器有效。独立二进制会提示改用新版本的 `install.sh`。

也可以：

```sh
npm install -g --include=optional --ignore-scripts @chufa/bot-vm-ops@latest
```

若当初用了 `--prefix "$HOME/.local"`，更新时带上同一个 prefix。

## GitHub Release 安装器

重新下载 latest 的 `install.sh` 并执行，会原子替换已安装的二进制：

```sh
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o /tmp/bot-vm-ops-install.sh
sh /tmp/bot-vm-ops-install.sh
```

校验失败时安装器会保留原来的程序。

降级：下载目标版本 Release 里的安装器，或使用 `--version`。

## 源码构建

重新执行 `python3 scripts/verify.py build`，用新的 `./target/release/bot-vm-ops` 替换你正在运行的路径。

## Grok Bot 工作区

```sh
cd /workspace/bot-vm-ops
./install-bin.sh
```

然后重启服务。

## 升级后

```sh
bot-vm-ops --version
bot-vm-ops server start --file-root "$HOME"
bot-vm-ops health --json
```

历史库若需要迁移，会在启动时进行。大库可能让启动变慢。升级前可在停服后备份数据目录。

## 卸载程序

npm：

```sh
npm uninstall -g @chufa/bot-vm-ops
```

若用了 prefix：

```sh
npm uninstall -g --prefix "$HOME/.local" @chufa/bot-vm-ops
```

Release 安装器：删除安装目录中的 `bot-vm-ops` 文件，默认是 `$HOME/.local/bin/bot-vm-ops`。

卸载**不会**停止仍在运行的服务，也**不会**删除数据。先停服务。

## 数据在哪里

未改 XDG 变量、也未传目录参数时：

| 内容 | 默认位置 |
| --- | --- |
| token、`bots.json`、`roots.json` | `$HOME/.config/bot-vm-ops/` |
| 历史库 `history.sqlite`、审阅库 `review.sqlite` | `$HOME/.local/share/bot-vm-ops/` |
| `server` 状态与日志 | `$HOME/.local/state/bot-vm-ops/` |

使用 `--token-file` 的旧布局时，token 和历史库可能在你指定的目录。

彻底删除数据（确认不再需要历史和 token 之后）：

```sh
rm -rf "$HOME/.config/bot-vm-ops" \
       "$HOME/.local/share/bot-vm-ops" \
       "$HOME/.local/state/bot-vm-ops"
```

若设置了 `XDG_CONFIG_HOME`、`XDG_DATA_HOME`、`XDG_STATE_HOME`，或使用了 `--config-dir` / `--data-dir` / `--log-dir` / `--token-file`，按实际路径删除。
