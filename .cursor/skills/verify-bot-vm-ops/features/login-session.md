# 登录与会话

操作者用启动时生成的管理凭据进入控制台。浏览器只保存 HttpOnly、SameSite=Strict 的会话 cookie，凭据不进 localStorage。退出要求 Origin 和 CSRF token。

## Sub-features

- `login-submit` 用 token 文件里的 64 位十六进制凭据进入总览。
- `login-reject` 错误凭据停在登录卡并显示错误。
- `session-cookie` 页面脚本读不到会话 cookie，存储里也没有 token。
- `logout` 用当前 CSRF 退出后回到登录卡。

## How to get to it (user POV)

- 浏览器打开这次 serve 的 `http://127.0.0.1:$PORT/`。
- 在「访问凭据」输入框填写 token 文件内容，选择「进入监控面板」。
- 进入后在侧栏底部选择「退出登录」。

## Driving it with verify-bot-vm-ops

Preconditions:

- `doctor` 已通过，origin 就是 `--web-origin`。
- token 文件权限 `0600`。
- 这一轮还没有把该来源打进 15 分钟锁定。锁定规则见 `verify-login-lockout`，不要在这里连打错误密码凑满 5 次。

- **打开登录卡。** 访问 origin。页面有 `#token`（`type=password`）和按钮 `进入监控面板`。按钮在会话检查结束前会禁用，文字可能是「检查当前会话…」，要等「进入监控面板」可点。
- **提交凭据。** 只把 token 文件内容填进 `#token`，点击 `进入监控面板`。导航 `主导航` 出现，侧栏有 `Bot VM Ops`。
- **确认会话没有把凭据交给页面脚本。** `document.cookie` 不包含 `bot_vm_ops_session`；localStorage 和 sessionStorage 的值不包含 token。`drive` 把这个结果写进 `drive.json` 的 `storage`。
- **错误凭据。** 另开一个没有会话的浏览器上下文，在 `#token` 填入 64 个 `0`（若这恰好是真 token，则改用 64 个 `f`），点击 `进入监控面板`。登录卡仍在，`role=alert` 出现。不要把这次失败重复到 5 次。
- **退出。** 在已登录页面点击 `退出登录`。请求由页面自己带上 CSRF 头。回到登录卡，`#token` 再次出现。本交接证明没有单独点击退出；`drive` 只检查了登录后的 cookie 和存储。

## Gotchas

- Origin 必须与 `--web-origin` 完全一致，且只能有一个 Origin 头。不一致时登录是 403 `invalid_origin`，不是密码错误。
- 不带 `CF-Connecting-IP` 时，失败次数都算在 `local` 这一个桶里。验证用的错误密码会和别人的失败加在一起。
- 连续 5 次失败会锁定 15 分钟。锁定后正确密码也会 429。不要为了看错误文案把锁定打满。
- 服务重启后内存里的会话失效。cookie 还在，但总览会回到登录卡。
