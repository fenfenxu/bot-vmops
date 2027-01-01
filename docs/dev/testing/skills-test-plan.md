# 用法技能测试计划

这里的「技能」只指教 agent 使用本产品的 Agent Skill，不是 pstack 开发技能，也不是 `.cursor/skills/verify-bot-vm-ops/` 那类验收技能。

覆盖两份文本：

| 技能 | 文本 | 安装位置 |
| --- | --- | --- |
| bot-vm-ops | `skills/bot-vm-ops/SKILL.md`、`scripts/install.sh` 与 `scripts/remote-access.sh` | `npx skills add fenfenxu/bot-vmops --skill bot-vm-ops`，README 与 `site/get-started.html` 指向它 |
| review-pack | `tests/fixtures/review-pack-SKILL.md` | 不在本仓库。这是 Grok Bot 技能库里那份文本的钉住副本，只给测试读，不作为可分发技能安装 |

目标：agent 按技能原文操作时能够成功，并且技能里写出的子命令、旗标、路径、字段和真实二进制 / API 不一致时测试失败。

## 怎么跑

```sh
make test-skills
```

命令执行 `cargo test --offline --locked --test skill_bot_vm_ops --test skill_review_pack`。`web/dist/index.html` 不存在时才构建前端，因为 `GET /` 的 200 依赖内嵌页面。需要本机 `curl`：review-pack 技能写的就是 curl。

`make verify-app` 里的 `cargo test` 也会跑这两个文件。CI 在 x86_64 GitHub 托管 runner（`ubuntu-latest`）上，于 `make verify-app` 之后再跑一次 `make test-skills`。aarch64 作业不跑这组需要本机二进制的用例。

## 为什么是 Rust 集成测试

`tests/cli.rs` 已经用 `CARGO_BIN_EXE_bot-vm-ops` 拉起临时 `serve`。用法技能测的是同一条边界：真实二进制的 `--help`、stdout/stderr、退出码，以及真实 HTTP 状态和正文。放进 `tests/skill_*.rs` 后，`cargo test` 不会在技能和产品脱节时仍报通过。共享解析和进程监督在 `tests/skill_common/mod.rs`，避免再写一套 shell 启动器。

断言看退出码、JSON 字段、HTTP 状态和文件是否仍在原处。健康检查会等到 `health --json` 的 `data.status` 变成 `ready` 或 20 秒上限失败；这是在等采集器的下一次样本，不是用固定睡眠当通过条件。

## 隔离

每个场景自己建临时目录，并设置 `HOME` / `XDG_*`。`serve` 使用：

- `--bind 127.0.0.1:0`（断言端口不是 9876，监听行以 `http://127.0.0.1:` 开头）
- `--data-dir`、`--token-file`、`--history-db`、`--log-dir`、`--config-dir` 都在临时目录
- `--file-root` 指向临时目录里的另一个目录
- `--no-grok-discovery`，避免探测真实 Bot

不读取、不写入 `/workspace/bot-vm-ops/data`。review-pack 技能里的 `https://vmops.example.com/...` 只用来核对 `data.pack_url` 的形状；curl 强制 `--proto =http`，URL 只拼 `http://127.0.0.1:<port>`。请求带技能写明的 `Host: vmops.example.com`，因此隔离进程还要 `--web-origin https://vmops.example.com`，否则该 Host 会被拒绝。这不访问公网。

`doctor --json` 会按产品实现短暂 bind `127.0.0.1:9876` 再立刻释放，用来报告默认端口能不能用。测试会跑这条技能命令，但不会在 9876 上执行 `serve`。

## bot-vm-ops

解析代码块和行内代码里的 `bot-vm-ops`、`files …`、`serve …` 以及单独出现的 `--旗标`。每个子命令跑 `<子命令> --help`，每个旗标必须出现在该页或根 `--help`。纯字母旗标值（例如 `--sort memory`）也必须出现在帮助文本里。

### 指令清单与期望

| 技能指令 | 期望 |
| --- | --- |
| `bot-vm-ops --version` | 退出码 0，stdout 含程序名 |
| `bot-vm-ops --help` | 退出码 0，默认地址写着 `127.0.0.1` |
| `bot-vm-ops health --json`（服务未起） | 非 0，stdout 为空。测试用一个刚关掉的 `127.0.0.1:<port>`，不用 9876 |
| `bot-vm-ops serve`，以及 `--token-file` + `--file-root` | 旗标存在。场景另加临时 `--data-dir`、`--bind 127.0.0.1:0` 等隔离参数 |
| `serve --web-origin https://<exact-host>` | `--web-origin` 出现在 `serve --help` |
| `server start --web-origin` 与 `--public-base` | 远程访问后重启服务时使用；旗标出现在 `server start --help` |
| `serve --bind 0.0.0.0:…` | 进程拒绝，错误含 loopback。技能要求只绑环回 |
| `--server http://example.com`、`https://127.0.0.1`、`http://localhost`、非环回 IP | 在发起连接前拒绝 |
| 服务起来之后的 `health --json` | 退出码 0，`schema_version` 为 1，`data.status` 为 `ready`，`data.version` 为字符串 |
| `system current --json` | `data.cpu_percent`、`data.memory_total_bytes` 在就绪后是数字。`memory_used_bytes`、`swap_total_bytes` 只能是数字或 JSON `null`，不能把缺失记成别的类型 |
| `bots list --json` | `data.bots[].id`。场景在临时 `bots.json` 放一个 `worker-a`，所以列表里能看到它 |
| `doctor --json` | stdout 是 JSON。`data.status` 是词，`data.checks[].status` 只可能是 `available`、`unavailable`、`unsupported`。检查不全部可用时退出码可以非 0 |
| `processes list --sort memory --limit 20 --json` | `data.sort` 为 `memory`，`data.limit` 为 20，`data.processes[].pid` 可拿去 `processes show` |
| `processes show <pid> --json` | `data.process.pid` 等于刚才选中的 pid |
| `bots show <bot-id> --json` | `data.id`、`data.name` |
| `bots logs <bot-id> --path <相对路径> --tail-lines 200 --json` | `data.lines[].text` 含夹具日志，`data.truncated` 是布尔值 |
| `bots diagnose … --from --to --limit 1000 --json` | `data.bot_id`、`data.findings`、`data.unavailable_metrics`。窗口是当前时间往前两分钟，落在保留期内 |
| `history query --from --to --limit 1000 --json` | `data.points` 是数组，`data.from_unix_ms` 是数字。没有样本时数组可以为空 |
| `files list [path] --json` | `data.entries[].name` |
| `files read <path> --json` | `data.content`、`data.revision` |
| `files write` 的 `--revision` 与 `--confirm` | 技能要求先读帮助。`files write --help` 必须同时有这两项。场景用读到的 revision 写回，再读到新内容 |
| `files mkdir`、`files upload`、`files download` | 目录出现；上传内容能再读出；下载文件与服务端内容一致；同一输出路径第二次下载失败且不覆盖 |
| 不带 `--confirm` 的 `files move` / `files delete` | `data.preview` 为 true，文件还在 |
| 带 `--confirm` 的 move / delete | 文件被移动或删除 |
| 授权根之外的路径 | `files read` 相对 `..` 和绝对路径都失败，且 stdout/stderr 不含根外文件的内容；`files upload` 到 `../…` 失败，目标文件不被创建 |
| 没有 `--file-root` 的 serve | `files list --json` 失败，stderr 含 `files_disabled` |
| `update --check --json` | 本测试二进制不是 npm 安装。退出码非 0，stderr 同时提到 `npm` 和 `install.sh`，与技能「独立二进制不支持 update」一致。不访问 registry |
| `shell` | 不是子命令，解析失败 |
| 以上命令的 stdout/stderr，以及 serve 的 stderr | 不含 token 文件里的内容 |

技能没有写出点路径形式的 JSON 字段。上表里的 `data.*` 是 agent 要完成下一步必须读到的值：健康与否、进程 pid、Bot id、日志行、文件 revision、移动/删除是否只是预览。这些字段改名时场景失败。

### 覆盖矩阵

| 指令 | 测试 | 自动化 | 原因 |
| --- | --- | --- | --- |
| 子命令、旗标、`--sort memory` | `documented_commands_and_flags_exist_in_cli_help` | 是 | 直接对照 `--help` |
| `--version` / `--help` / 拒绝公网 bind 和远程 URL | `following_the_skill_on_an_isolated_service` | 是 | 技能的 Connect / 环回约束 |
| 服务未起时 `health --json` 失败，起来后为 ready | 同上 | 是 | Setup 第 2–4 步。端口用 0 分配，不用 9876 |
| Inspect 各条命令和上表字段 | 同上 | 是 | 临时 Bot、日志和历史窗口都在隔离目录 |
| 根内写入、预览、确认、下载不覆盖 | 同上 | 是 | Change 一节 |
| 根外读取和上传被拒绝 | 同上 | 是 | 「先确认路径在已授权根内」 |
| 未配置 file root | 同上 | 是 | 技能写明缺根时文件访问关闭 |
| token 不出现在文档命令的输出里 | 同上 | 是 | Setup / Connect 的安全约束 |
| `doctor` 三态而不是把不可用当成 0 | 同上 | 是 | 「unavailable 不是 zero」 |
| Skill 自带 `scripts/install.sh`，Setup 在缺二进制时运行该安装器 | `skill_ships_an_installer_and_setup_handles_a_missing_binary` | 是 | 对照 Skill 目录和 Setup 原文；安装器本身的下载与校验由 Python 工具测试覆盖 |
| Skill 自带 `scripts/remote-access.sh`，Setup 之后提供 Remote access 与 Next steps | 同上，以及 `tests/test_remote_access.py` | 是 | 对照 Skill 原文；助手脚本的参数、幂等、不打印密钥由 Python 工具测试用假的 `cf` 覆盖。真实 trycloudflare 连通不在 `make test-skills` 里 |
| 在 PATH、`$HOME/.local/bin`、`/workspace/bot-vm-ops/bin` 之间找二进制 | 无 | 否 | 后两条是安装路径或生产路径。测试直接调用构建出的二进制，等价于解析成功之后 |
| 按平台把 serve 放进后台、配置 Cloudflare Tunnel | 部分 | 部分 | 技能要求不要把端口暴露到公网。自动化测试证明拒绝非环回 bind、`--web-origin` 存在，以及助手脚本不杀无关进程。真实 Cloudflare 登录和命名隧道需要用户自己的账号，不在无密钥 CI 里跑 |
| agent 用一两句话汇报版本和健康 | 无 | 否 | 这是回复文案，不是 CLI 行为 |
| npm 安装上的 `update --check` 真正查询 registry | 无 | 否 | 会访问网络。独立二进制这条失败路径已经覆盖，并与技能原文一致 |

## review-pack

技能原文里的生产主机和 `/workspace` 路径只做字符串对照。执行时换成隔离服务的 base URL 和临时 token 文件。

解析结果必须正好是这些调用，多一个或少一个都失败：

| 方法 | 路径 | 技能里的字段 |
| --- | --- | --- |
| `GET` | `/` | `Host: vmops.example.com`，期望 HTTP 200 |
| `POST` | `/api/admin/packs` | 请求 `title`、`creator`、`path`；响应 `data.pack_id`。同一 path 再登记为 409。path 等于授权根时为 400 |
| `POST` | `/api/admin/packs/{id}/preview` | 请求可带 `ttl_hours`。响应 `data.pack_url`，以 `https://vmops.example.com/review/packs/` 开头并带尾斜杠。省略字段时期望约 168 小时；`2160` 成功；`0` 和 `2161` 为 400 |
| `POST` | `/api/admin/packs/{id}/revoke` | 带 Bearer 和 Host，无正文。之后原链接 404，正文含「链接无效或已失效」 |
| `GET` | `/review/packs/{id}/{token}/` | 不带 Authorization。200 的查看页 |

另外：不带 Bearer 的登记为 401。`https://review.example.com` 与 `review-pack-publish` 只确认技能里还写着它们，测试不执行。

### 场景

临时授权根下建 `review-packs/short/`：

- `docs/note.md`（含唯一标记）
- `photo.png`：硬链接到同根下 `sources/photo.png`，链接计数为 2
- `tone.wav`
- `clip.mp4`

然后按技能顺序登记、签发 `ttl_hours: 168`、不带认证打开查看页。

| 检查 | 期望 |
| --- | --- |
| 查看页 | 含标题、`function renderMarkdown`、`marked.parse`，HTML 本身不含 Markdown 正文标记 |
| 文件清单 | manifest 里四个文件的类型分别是 markdown、image、audio、video |
| `GET` markdown | 正文等于源文件；`Content-Type` 为 `text/plain; charset=utf-8`；CSP 含 `script-src 'none'` |
| 图片、音频 | 图片字节与源文件一致；音频类型为 `audio/wav` |
| `Range: bytes=0-3` 请求 mp4 | 206，正文 4 字节，`Content-Range` 以 `bytes 0-3/` 开头，类型 `video/mp4` |
| 错误 token | 404，正文含「链接无效或已失效」 |
| 改 `note.md` 后再 GET 同一路径 | 新正文；不必重新登记 |
| 撤销后再 GET 页面和文件 | 均为 404 |
| 数据目录 | 只有 `token` 和 `history.sqlite` / `review.sqlite` 及其 wal、shm、lock。这些文件的字节里没有 Markdown 标记，也没有 PNG 内容 |
| 硬链接 | 登记和预览之后，pack 内 png 与源文件仍是同一 inode，`nlink` 仍为 2 |
| serve stderr | 不含管理 token，也不含预览 URL 里的 capability token |

168 与 2160 小时用响应里的 `expires_at` 和当前时间比较，允许少 1 小时、多 1 分钟，避免卡在整点。技能没写出 `expires_at` 这个字段名；它是「默认 168 小时」唯一能观察的值。

### 覆盖矩阵

| 指令 | 测试 | 自动化 | 原因 |
| --- | --- | --- | --- |
| curl 方法、路径、请求字段、`data.pack_id` / `data.pack_url`、Host | `following_the_review_pack_skill_on_an_isolated_service` 开头的契约断言，以及 `parser_reads_the_skill_curl_flow` | 是 | 解析结果和真实响应同时核对 |
| 预检 `GET /` 为 200 | 同上 | 是 | 打到隔离端口，Host 仍是技能写的那个 |
| 登记、409、预览、公开页、错误 token、撤销 | 同上 | 是 | 技能主路径 |
| 省略 `ttl_hours`、168、2160、非法期限 | 同上 | 是 | 技能写了默认值和 `1`～`2160` |
| 硬链接、改文件后同一链接、数据目录无副本 | 同上 | 是 | 技能要求改目录里的文件后旧链接看到新内容，因此实现不能先拷贝走 |
| Markdown 在浏览器里排版后的像素、音视频是否能播 | 无 | 否 | 本套件证明查看页带了 marked 渲染函数，并且未登录可以取到源文和 206 媒体切片。真正的播放和排版属于浏览器；仓库里另有浏览器冒烟，不在本命令里 |
| `review-pack-publish` 与 `review.example.com` | 无 | 否 | 外部兜底发布器，不在本产品二进制里 |
| 把 `pack_url` 原样 curl 到公网 | 无 | 否 | 技能给用户的是公网链接。测试只保留这条 URL 的路径，改打到隔离端口 |

## 失败时怎么读

- `documented_commands_and_flags_exist_in_cli_help` 失败：技能里某个子命令或旗标已经不在 `--help`，或者 `--help` 不再列出技能写死的值（例如 `memory`）。
- 场景失败：把断言里的命令、HTTP 状态和临时路径对照技能原文。token 在失败信息里会显示成 `<redacted-token>`。
- 产品行为和技能矛盾、又确认是产品缺陷时，不要为了让测试变绿去改产品。把该断言标成预期失败，写明原因和复现步骤。这次没有发现需要这样处理的缺陷，也没有改 `skills/bot-vm-ops/SKILL.md`。
