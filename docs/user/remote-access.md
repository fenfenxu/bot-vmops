# 远程访问

Bot VM Ops 默认只监听 `127.0.0.1`。不要把 `--bind` 改成 `0.0.0.0`，当前版本会拒绝非回环地址。从其他设备打开面板时，让隧道或反向代理连到本机端口，并告诉服务浏览器实际使用的 Origin。

用 Agent 安装时，Setup 成功后会询问要不要做 Cloudflare 远程访问。也可以直接说「我想用手机打开面板」。Skill 自带 `scripts/remote-access.sh`，只管理它自己启动的隧道。

## `--web-origin`

浏览器地址如果不是 `http://127.0.0.1:9876`，启动时加上准确 Origin（含协议和主机，不要带路径）：

```sh
bot-vm-ops serve \
  --file-root "$HOME" \
  --web-origin https://ops.example.com
```

HTTPS Origin 会设置 Secure Cookie。`--web-origin` 只声明服务接受的浏览器来源，本身不提供 TLS，也不配置代理。Host 必须和这个 Origin 一致，否则页面会返回 403。

CLI 仍然只连接本机回环地址。

## SSH 转发

在你的电脑上：

```sh
ssh -L 9876:127.0.0.1:9876 user@linux-host
```

然后打开 `http://127.0.0.1:9876`。若本地端口不是 9876，把 `--web-origin` 设成浏览器地址栏里的 Origin。

## 路径 A：临时链接（不用 Cloudflare 账号）

适合先从手机看一眼。Cloudflare Quick Tunnel 会给出 `https://<随机名>.trycloudflare.com`。

1. 安装 Cloudflare CLI（没有账号也可以跑 Quick Tunnel）：

```sh
npm install -g --prefix "$HOME/.local" cf
```

若本机没有 Node，可以改用 `cloudflared`。Skill 的 `remote-access.sh quick` 会在缺少命令时安装 `cf`，再回退到下载 `cloudflared`。

2. 启动临时隧道：

```sh
sh "<skill-dir>/scripts/remote-access.sh" quick --origin http://127.0.0.1:9876
```

也可以直接：

```sh
cf tunnels quick-start http://127.0.0.1:9876
```

3. 用打印出来的主机名重启**仅** Bot VM Ops 服务：

```sh
bot-vm-ops server stop
bot-vm-ops server start \
  --file-root "$HOME" \
  --web-origin https://<hostname> \
  --public-base https://<hostname>
```

4. 在手机浏览器打开该 `https://` 地址，应看到登录页。用 token 登录。不要把 token 发到聊天里。

限制：

- 这是临时地址，隧道进程停止后失效，主机名每次都会变。
- 没有可用性保证；并发请求有上限。
- 拿到链接的人都能打开登录页。控制台仍要 token。
- Quick Tunnel 不支持 Server-Sent Events。本控制台的实时曲线走 WebSocket，Cloudflare Tunnel 支持 WebSocket。若总览数字不跳动，刷新页面；仍不行就改用路径 B。
- 助手默认用 HTTP/2 连接 Cloudflare 边缘。部分云主机拦截 QUIC/UDP，不指定时隧道可能一直重试 QUIC，公网地址会返回 530。

查看或停止这条由助手启动的隧道：

```sh
sh "<skill-dir>/scripts/remote-access.sh" status
sh "<skill-dir>/scripts/remote-access.sh" stop
```

不要按进程名结束所有 `cloudflared`，以免停掉机器上其他隧道。

## 路径 B：Cloudflare 账号和固定主机名

要长期使用，需要：

1. 一个 Cloudflare 账号。
2. 一个已经接入该账号的域名（你自己的域名即可，不要求必须是某一种顶级域）。
3. 用 `cf` 登录后创建命名隧道，并把主机名指到本机 `127.0.0.1:9876`。

Cloudflare **没有**给命名隧道提供可直接在浏览器打开的默认域名。创建隧道时会出现 `<隧道ID>.cfargotunnel.com`，那是 DNS CNAME 的目标，不是给你访问的网址。`*.workers.dev` 是 Workers 的主机名，也不能当作 Tunnel 的默认访问地址。没有域名时，用路径 A，或先把域名加入 Cloudflare。

### 登录（在你自己的浏览器完成）

```sh
npm install -g --prefix "$HOME/.local" cf
cf auth login --no-browser
cf auth whoami
```

远程机器上加上 `--no-browser`。`cf` 会打印链接和一次性验证码。在你自己的电脑或手机浏览器打开链接；没有账号可以在该页注册。Agent 和脚本都不应向你要密码，也不应读取你的密码。

可选：安装 Cloudflare 官方 CLI Skill，便于 Agent 查找命令：

```sh
npx --yes skills add cloudflare/skills --skill cf-cli --yes
```

### 绑定主机名并启动

假设域名 `example.com` 已在该账号上，你想用 `ops.example.com`：

```sh
sh "<skill-dir>/scripts/remote-access.sh" named \
  --hostname ops.example.com \
  --origin http://127.0.0.1:9876
```

助手会在已登录的前提下创建或复用名为 `bot-vm-ops` 的隧道、写入指向本机端口的配置、添加 DNS，并在后台运行隧道。它不会打印隧道 token。

然后重启 Bot VM Ops：

```sh
bot-vm-ops server stop
bot-vm-ops server start \
  --file-root "$HOME" \
  --web-origin https://ops.example.com \
  --public-base https://ops.example.com
```

从外面打开 `https://ops.example.com`，应看到登录页。

手动步骤（不用助手时）与 Cloudflare 文档一致：`cf tunnels create`、`cf tunnels config update` 写入 ingress、`cf dns records create` 添加指向 `<隧道ID>.cfargotunnel.com` 的 CNAME、`cf tunnels run`。不要把 `cf tunnels token get` 的输出贴进聊天或日志。

登录限流默认只在 TCP 对端是回环地址时信任 `CF-Connecting-IP`。Tunnel 从本机连到 `127.0.0.1`，符合这个默认。若反向代理不是从本机回环连进来，用 `--trusted-proxy` 或 `BOT_TRUSTED_PROXY` 写上代理地址。

## Cloudflare Access（可选）

可以在 Tunnel 主机名前加 Access 登录。控制台的顶层页面导航允许 Access 回跳；接口请求仍检查 Origin 和会话。

若打开站点根路径时看到 Access 的 302 跳到登录页，这是 Access 在要你先登录，不是 Bot VM Ops 坏了。登录 Access 之后才会进入控制台登录页。

Access 不能替代 Bot VM Ops 自己的 token。进入控制台后仍要输入 token。临时 `trycloudflare.com` 链接也可以加 `--allowed-mail` 做邮箱验证，那是另一层，同样不能替代控制台 token。

## 打开之后可以做什么

1. 登录控制台，看总览上的实时监控。
2. 打开文件页，浏览已授权目录。
3. 做一个审阅包，把分享链接发给别人。对方必须能访问你设置的公开源站。
4. 打开 Bot 页，或让 Agent 执行 `bot-vm-ops bots list --json`。

审阅链接的源站见下一节。

## 审阅链接

发给别人的链接使用配置的公开源站。请设成对方能访问的地址。若只设置了 `--web-origin`，分享链接也会回退到该 Origin。细节见 [审阅包](review-packs.md)。

```sh
bot-vm-ops server start \
  --file-root "$HOME" \
  --web-origin https://ops.example.com \
  --public-base https://ops.example.com
```
