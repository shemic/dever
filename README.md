# Dever v0.0.2

Dever 是一门面向业务应用的语言。业务代码用普通函数表达计算，用 `rule` 描述判断、`flow` 组织操作、`loop` 遍历数据。应用通过数据模型、HTTP 入口、Job 和 Port/Adapter 接入存储及外部能力。编译器将代码生成具体类型的 Rust，并构建为原生程序。

- **开始开发：**[快速上手](GETTING_STARTED.md)从新建项目开始，依次运行命令、开放 HTTP 入口和添加测试。
- **查用法：**[语言参考](LANGUAGE.md)、[标准库](lib/README.md)、[源码说明与流程图](DOCUMENTATION.md)。
- **查看示例：**[文字游戏、CMS 与 Agent](examples/next/README.md)，分别展示规则、数据业务和外部模型调用。
- **使用 AI 或编辑器：**[应用开发 Skill](skills/dever/SKILL.md)、[VS Code 插件](editor/vscode/README.md)。
- **阅读 Dever 源码：**[源码架构](ARCHITECTURE.md)以一次构建为例，说明编译器、标准库和运行库各自负责什么。
- **构建和发行：**[编译器构建](rust/README.md)、[单文件发行](build/README.md)、[SDK](sdk/README.md)。

核心验收标准、实测结果和部署边界见[完成定义](REMAINING.md)。
