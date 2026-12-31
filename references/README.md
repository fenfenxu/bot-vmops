# 开源源码参考

本目录保存为文件管理及主机监控调研下载的 9 个独立浅克隆仓库。当前优先参考 Rust 的 sysinfo、dufs、bottom、below；此前 5 个项目用于跨语言行为对照，不引入 Go 运行依赖。

选型、可复用模块、源码入口和官方来源见 [选型说明](../docs/research/open-source-projects.md)。精确快照见 [manifest.json](manifest.json)。

这些仓库目前用于阅读，尚未接入业务代码。保留上游 LICENSE，后续摘取代码时记录来源及 commit；不要把本目录当作依赖安装目录。

重新获取同一快照的方法：先使用 manifest 中的 URL 克隆对应目录，再 fetch 对应 commit 并 checkout。已在本地的仓库可直接按记录的 commit checkout；更新参考代码时同步更新 manifest。
