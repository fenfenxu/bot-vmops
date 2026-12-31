# 审阅包

审阅包是**这台机器上的一个目录**。文件不会上传到对象存储。你登记目录后，生成带有效期的链接发给别人；对方打开链接即可预览，不需要控制台 token。撤销后链接立即失效。

## 准备目录

目录必须是已经规范化的绝对路径，位于以下之一的**内部**（不能等于根目录本身）：

- 环境变量 `BOT_REVIEW_ROOT`
- `serve --file-root` 指向的目录
- `roots` 里用途为文件管理的目录

例如文件根是 `$HOME`，可以把材料放在 `$HOME/review-packs/demo`。

## 在网页里操作

1. 登录控制台，打开「审阅包」。
2. 填写标题、创建者和绝对路径，登记。
3. 点「申请预览」，选择有效期（默认 7 天，最短 1 小时，最长 90 天）。
4. 复制链接发给对方。
5. 需要收回时点撤销。

查看页可预览图片、音频、视频、Markdown、HTML、PDF 和文本。单文件预览上限 **512 MiB**，超过会提示无法预览。文件管理里的上传下载上限仍是 64 MiB。

## 链接里的源站

复制出去的链接使用你配置的公开源站。只写源站，不要带路径。优先级是：

1. `serve --public-base https://ops.example.com`
2. 环境变量 `BOT_REVIEW_PUBLIC_BASE`
3. `serve --web-origin`

都未设置时，链接使用申请预览时浏览器或客户端请求里的 Host；没有可用 Host 时只给出相对路径 `/review/packs/...`。

```sh
export BOT_REVIEW_PUBLIC_BASE=https://ops.example.com
bot-vm-ops serve --web-origin https://ops.example.com --file-root "$HOME"
```

也可以：

```sh
bot-vm-ops serve \
  --file-root "$HOME" \
  --web-origin https://ops.example.com \
  --public-base https://ops.example.com
```

链接形态为 `{源站}/review/packs/{pack_id}/{token}/`。令牌只出现在链接里。请把源站设成对方能打开的地址。

本机自己打开时，也可以把链接里的主机换成 `http://127.0.0.1:9876`。

## 和远程访问的关系

只在本机看审阅包时，不必配隧道。要把链接发给别人，对方必须能访问你设置的源站。做法见 [远程访问](remote-access.md)。
