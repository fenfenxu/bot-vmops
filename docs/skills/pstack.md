# pstack skills

本仓库通过 `npx skills` 安装了 [backnotprop/pstack](https://github.com/backnotprop/pstack) 的完整 54 个 skills，供 Codex 在本仓库中按需使用。它们位于 `.agents/skills/`，以复制方式安装，技能内容未修改。

- 上游版本：[`6f131f1`](https://github.com/backnotprop/pstack/tree/6f131f137de64fdaf928278c0fd9ecec520ccbee)
- 安装命令：`npx --yes skills add backnotprop/pstack --skill '*' --agent codex --copy --yes`
- 安装清单与内容哈希：[`skills-lock.json`](../../skills-lock.json)
- 许可证：MIT，见 [LICENSE-pstack.txt](LICENSE-pstack.txt)

这些 skills 是通用工作方法，使用时必须遵守仓库根目录的 `AGENTS.md`、`design.md` 和工程验收约定。更新时应重新安装上游 skills，并审查内容差异、依赖关系和许可证后再提交。
