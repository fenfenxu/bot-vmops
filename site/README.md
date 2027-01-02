# 产品站（Marketing Site）

纯静态站：首页、产品说明、交互演示、快速开始、更新说明。与内嵌控制台 `web/` 分离，不嵌入 Rust 二进制。

`demo.html` 是本地假数据控制台，可在安装前点击总览、历史、进程、文件、审阅包和 Bot。`cli.html` 可点选真实 CLI 命令并查看 JSON。`agent.html` 可按步骤看 Agent 对话。它们不请求真实 `bot-vm-ops` 服务，也不包含真实 token。审阅包没有 CLI 子命令，演示按 Skill 文档展示 `files mkdir` 与本机管理接口。

## 语言

支持 `zh-CN` / `en`。`site/i18n.js` 按 `localStorage` 键 `bot-vm-ops.locale`（与控制台共用）切换文案；未设置时跟浏览器语言。顶栏有中英切换。更新页正文分别来自根目录 `CHANGELOG.md`（en）与 `CHANGELOG.zh-CN.md`（zh-CN），构建时校验版本窗口一致。

## 构建

```sh
make site
```

输出在 `site/dist/`。版本号取自根目录 `Cargo.toml`；`changelog.html` 由 `CHANGELOG.md` + `CHANGELOG.zh-CN.md` 生成双语正文；`i18n.js` 中的 `__VERSION__` / `__RECOMMENDED_VERSION__` 一并替换。

本地预览：

```sh
make site
python3 -m http.server 8765 --directory site/dist --bind 127.0.0.1
```

浏览器打开 `http://127.0.0.1:8765/`。演示页：`http://127.0.0.1:8765/demo.html`。

## 部署（Cloudflare Workers）

生产地址示例：

- https://ops.example.com/
- https://your-worker.your-subdomain.workers.dev/

`site/wrangler.jsonc` 配置静态资源 Worker `bot-vm-ops-site`。自定义域名在部署时按示例注释填写，不要把面板隧道主机名改成产品站。

本地发布：

```sh
export CLOUDFLARE_API_TOKEN=...          # Workers Scripts Edit + 账号 DNS 如需改域名
export CLOUDFLARE_ACCOUNT_ID=<CLOUDFLARE_ACCOUNT_ID>
make site-deploy
```

CI：`.github/workflows/cloudflare-site.yml` 在 push 到 `main`（相关路径变更）或手动触发时构建并 `wrangler deploy`。仓库需配置 Secrets：`CLOUDFLARE_API_TOKEN`、`CLOUDFLARE_ACCOUNT_ID`。
