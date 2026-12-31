# 远程访问

Bot VM Ops 默认只监听 `127.0.0.1`。不要把 `--bind` 改成 `0.0.0.0`，当前版本会拒绝非回环地址。从其他设备打开面板时，让隧道或反向代理连到本机端口，并告诉服务浏览器实际使用的 Origin。

## `--web-origin`

浏览器地址如果不是 `http://127.0.0.1:9876`，启动时加上准确 Origin（含协议和主机，不要带路径）：

```sh
bot-vm-ops serve \
  --file-root "$HOME" \
  --web-origin https://ops.example.com
```

HTTPS Origin 会设置 Secure Cookie。`--web-origin` 只声明服务接受的浏览器来源，本身不提供 TLS，也不配置代理。

CLI 仍然只连接本机回环地址。

## SSH 转发

在你的电脑上：

```sh
ssh -L 9876:127.0.0.1:9876 user@linux-host
```

然后打开 `http://127.0.0.1:9876`。若本地端口不是 9876，把 `--web-origin` 设成浏览器地址栏里的 Origin。

## Cloudflare Tunnel

以下步骤在 Cloudflare 控制台完成，本仓库不包含 `cloudflared` 配置文件。请用你自己的域名，例如 `ops.example.com`。

1. 在运行 Bot VM Ops 的机器上安装并登录 `cloudflared`。
2. 创建指向 `http://127.0.0.1:9876` 的 Tunnel 和 DNS 记录。
3. 用匹配的 Origin 启动服务：

```sh
bot-vm-ops server start \
  --file-root "$HOME" \
  --web-origin https://ops.example.com
```

4. 如需审阅链接也使用这个公网源站，加上 `--public-base`，或设置 `BOT_REVIEW_PUBLIC_BASE`。若只设置了 `--web-origin`，分享链接也会回退到该 Origin。

```sh
bot-vm-ops server start \
  --file-root "$HOME" \
  --web-origin https://ops.example.com \
  --public-base https://ops.example.com
```

登录限流默认只在 TCP 对端是回环地址时信任 `CF-Connecting-IP`。若反向代理不是从本机回环连进来，用 `--trusted-proxy` 或 `BOT_TRUSTED_PROXY` 写上代理地址。

Tunnel 进程需要自己保持运行，例如再用一个 systemd 用户服务。本仓库不附带隧道守护脚本。

## Cloudflare Access（可选）

可以在 Tunnel 主机名前加 Access 登录。控制台的顶层页面导航允许 Access 回跳；接口请求仍检查 Origin 和会话。

若打开站点根路径时看到 Access 的 302 跳到登录页，这是 Access 在要你先登录，不是 Bot VM Ops 坏了。登录 Access 之后才会进入控制台登录页。

Access 不能替代 Bot VM Ops 自己的 token。进入控制台后仍要输入 token。

## 审阅链接

发给别人的链接使用配置的公开源站。请设成对方能访问的地址。细节见 [审阅包](review-packs.md)。
