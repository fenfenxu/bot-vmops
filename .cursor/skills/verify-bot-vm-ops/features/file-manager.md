# 文件管理

操作者在授权根目录里浏览文件、新建文本文件、写入内容，并在离开页面后仍能打开同一份内容。文件必须出现在磁盘上，不能只看界面提示。

## Sub-features

- `files-open` 从侧栏进入文件根，能看见启动时放好的 `seed-welcome.txt`。
- `files-create` 新建 `verify-note.txt`。
- `files-save` 在编辑器里写入一句文字并保存。
- `files-reopen` 离开文件管理再回来，编辑器里仍是这句。

## How to get to it (user POV)

- 登录后点击侧栏「文件管理」。
- 在文件工具条选择「新建文件」，输入名字并确认。
- 点击文件名，在右侧编辑器修改，再选择「保存修改」。

## Driving it with verify-bot-vm-ops

Preconditions:

- `doctor` 已通过，且这次 launch 的 `--file-root` 就是 state 里的 `fileRoot`。
- 根目录里已有 `seed-welcome.txt`，还没有 `verify-note.txt`。
- 界面语言是 `zh-CN`。

交接命令：

```sh
node .cursor/skills/verify-bot-vm-ops/scripts/verify-bot-vm-ops.mjs drive
```

该命令按下面的顺序做完。浏览器会话只有这一个进程，所以不能把每一步拆成单独的命令。

- **进入文件根。** 登录后点击按钮 `文件管理`。等待按钮 `新建文件`。列表里能看见 `seed-welcome.txt`。
- **新建文件。** 点击 `新建文件`。在对话框 `新建文件` 里把 `#file-target` 设为 `verify-note.txt`，点击这个对话框中的 `确认`。状态文本 `操作已完成` 出现，按钮 `verify-note.txt` 出现。`$FILE_ROOT/verify-note.txt` 存在。截图 `02-file-created.png`。
- **写入并保存。** 点击 `verify-note.txt`。默认「列表」视图会打开对话框 `文本编辑器`。点 `.cm-content`，输入 `verify-note body 52b5`，点击 `保存修改`。状态 `文件已保存` 出现。磁盘文件包含这句。截图 `03-file-saved.png`。
- **换一条路径再打开。** 先点击 `关闭（Esc）`，等对话框 `文本编辑器` 消失。再点击 `实时总览`，然后 `文件管理`，再点击 `verify-note.txt`。`.cm-content` 的文本包含 `verify-note body 52b5`。`drive.json` 同时记下磁盘全文和重新打开的文本。

## Gotchas

- 没有 `--file-root` 时文件页没有可写根。不要改去只看总览然后宣称文件管理通过。
- 新建文件走的是上传空文本，不是直接在磁盘上 `touch`。必须由页面发出这个动作。
- 保存会带上打开文件时的 revision。验证过程中不要另用编辑器改同一个文件，否则页面得到 409，原文仍留在编辑器里。
- 软链接在列表里标记为不可进入。不要把符号链接当成已授权的目录。
- 服务的 token、历史库、`.git`、`target`、`node_modules` 是保留名。本轮文件根在临时目录，不把仓库目录当成 `--file-root`。
- 默认视图是「列表」。编辑器是盖住侧栏的对话框 `文本编辑器`，不先点 `关闭（Esc）` 就点不到「实时总览」。
- 「保存修改」在内容没变时是禁用的。先输入文字再点。
