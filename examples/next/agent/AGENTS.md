开始任务前先读取 `/dm/AGENTS.md`，再读取目标路径适用的子级规则。

本项目使用 `core/skills/dever/SKILL.md` 的目录和边界合同，语法以 LANGUAGE 为准。Agent 状态和工具计算留在 Dever，JavaScript 只适配模型协议。Test 的 Port fake 只用于隔离模型边界，不把 fake 结果写成真实模型调用或受保护 HTTP 验收通过。
