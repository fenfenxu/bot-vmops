# 查看器内嵌的浏览器依赖

Style 3 审阅页（`src/review_viewer.html`）在浏览器里渲染 Markdown。音频和视频用控制台同一份 `web/src/mediaPreviewRuntime.js`，挂上 Video.js 10.3.0 的默认 `video-skin` / `audio-skin`。查看页 CSP 是 `script-src 'unsafe-inline'` 且 `default-src 'none'`，不能再去拉 CDN，所以把浏览器构建内嵌进查看页。

控制台通过 `web/package.json` 的 `@videojs/html@10.3.0` 引入同一组模块。审阅页不能跑打包器，因此用 `web/videojs-vendor-build.mjs` 把这些模块打成一份 IIFE。`loadLocale()` 会动态导入全部语言包；审阅页内联脚本拉不到这些分片，构建时把它换成空操作。`zh-CN` 在入口里同步注册，英文用库内默认文案。皮肤本身不改。视频的 ±15 秒是皮肤外追加的 `media-seek-button`，放在进度条上方。进度预览沿用皮肤里的 `media-slider-thumbnail`。官方故事板要一份 WebVTT 精灵图；本地渐进 MP4 没有这张图，播放器在拖动时用第二个 `<video>` 按 Range 跳到该时间并截一帧交给这个组件。窄屏上 `audio-skin` 会把自带的 ±10 秒按钮设成 `display: none`，查看器在阴影样式里改回可见，并放到进度条上方。

重新生成：

```bash
cd web && node videojs-vendor-build.mjs
```

包内文件响应不变：`script-src 'none'`。Video.js 不进入包内 HTML，只在查看器外壳里执行。共享播放器路径上的 `<audio>` / `<video>` 不带原生 `controls`。挂载失败时查看器改用带 `controls` 的原生音视频。

| 文件 | 包 | 许可证 | 来源 |
| --- | --- | --- | --- |
| `marked-18.1.1/marked.umd.js` | marked 18.1.1 | MIT | npm `marked-18.1.1.tgz` 内 `package/lib/marked.umd.js`，未改 |
| `dompurify-3.4.17/purify.min.js` | DOMPurify 3.4.17 | Apache-2.0 或 MPL-2.0 | npm `dompurify-3.4.17.tgz` 内 `package/dist/purify.min.js`，未改 |
| `videojs-html-10.3.0/videojs-html.js` | @videojs/html 10.3.0（依赖同版本 @videojs/core 等） | Apache-2.0 | `web/videojs-vendor-build.mjs` 用 esbuild 把 `videojs-vendor-entry.js` 打成 IIFE。入口是 `i18n`、`zh-CN` 注册、默认 `video-skin` 与 `audio-skin`。语言懒加载被替换成空操作，皮肤代码未改 |

npm 包完整性。marked、DOMPurify 与 `@videojs/html` 和 `web/package-lock.json` 一致：

- marked 18.1.1：`sha512-zEGgrtUG8crk+TrMacJSVABU4DYDDkS8uqgU3ohrn/2fW9C2AEfUrO3m6IhpIpQpl7YcVpiXXC9cSMWDANT3dg==`
- DOMPurify 3.4.17：`sha512-B/pSlYVHQ58kqISD/yDjuJ1yfzI34m1gF4lAod2bwSRhiN4K5Cl3H8Af7hqB2PmTL911tdEudnnXn5FnhRoz0w==`
- @videojs/html 10.3.0：`sha512-wfhbEaCJMSOU5bwNN2iYuXIb9Nq7QEpKVcBEq50S/OCv24lTk6DxVbfCAnZroJGFxopBs7Fykl5jMP8ZcdVlZA==`

抽出或生成的脚本文件 SHA-256：

- `marked.umd.js`：`b82b9334406d8bdd16b6236c08de1cb65b2a859873ca9503d9cc0b292ca3c12a`
- `purify.min.js`：`cd37898f9782adf54820c413191b5691803f0f137c799d6edcfd38523b4c2c31`
- `videojs-html.js`：`0e7556791650a238a1ce2f306f4de317fae3d6be4e4bc2f60c4573c1d6f88206`

DOMPurify 是双许可证。本仓库按 Apache-2.0 使用它，并同时保留上游 `LICENSE` 与 `LICENSE-MPL`。嵌入查看页时只去掉 `sourceMappingURL` 注释，并在出现 `</script` 时改成 `<\/script`，避免提前结束查看页的 script 标签；库文件本身不改。
