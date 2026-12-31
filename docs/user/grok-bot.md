# 在 Grok Bot 中运行

这一节只适用于项目位于 `/workspace/bot-vm-ops` 的 Grok Bot 工作区。普通 Linux 主机请用 [安装](install.md)。

Grok Bot 的 `/workspace` 适合放需要保留的文件。平台恢复时可能清掉 `node_modules`，所以不要从 npm 软链接直接跑服务。

## 安装到工作区

```sh
cd /workspace/bot-vm-ops
./install-bin.sh
```

固定版本：

```sh
./install-bin.sh X.Y.Z
```

把版本号换成你要安装的已发布版本。脚本会把原生程序复制到 `/workspace/bot-vm-ops/bin/bot-vm-ops`。

也可以用 Release 安装器，把程序放到工作区：

```sh
# 先按安装说明下载 install.sh
sh /tmp/bot-vm-ops-install.sh --bin-dir /workspace/bot-vm-ops/bin
```

## 启动

```sh
mkdir -p /workspace/bot-vm-ops/data
/workspace/bot-vm-ops/bin/bot-vm-ops serve \
  --token-file /workspace/bot-vm-ops/data/token \
  --file-root /workspace
```

或使用仓库里的 `run.sh`（它会执行工作区里的二进制并转发 `serve` 参数）：

```sh
mkdir -p /workspace/bot-vm-ops/data
./run.sh --token-file /workspace/bot-vm-ops/data/token --file-root /workspace
```

在该环境的浏览器打开 `http://127.0.0.1:9876`，用 token 文件中的凭据登录。

使用 `--token-file` 且未指定 `--data-dir` 时，历史库默认放在 token 旁边的目录。

## 更新

```sh
cd /workspace/bot-vm-ops
./install-bin.sh
```

安装脚本只替换二进制，不会重启服务。按平台允许的方式停掉旧进程再启动。若恢复后 `npm/node_modules` 不见了，重新运行 `./install-bin.sh`。

后台能否在任务切换或平台回收后继续运行，取决于该环境，需要在实际机器上确认。
