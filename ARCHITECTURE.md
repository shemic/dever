# Dever 源码架构

Dever 把应用编译成原生程序。编译器负责读懂和检查 .dv 文件，再把业务函数写成 Rust，由 rustc 生成可执行文件。应用启动后执行的是这个文件，不需要解释 .dv 源码。

## 一条 build 命令经过哪里

以快速上手中的问候项目为例，执行 `dever build . --output ./greeting`：

| 步骤 | 源码入口 | 以问候函数为例 |
| --- | --- | --- |
| 1. 找文件 | [命令入口](rust/src/cli/main.rs) → [项目加载](rust/src/compiler/project/mod.rs) | 根据目录识别 hello 组件、greeting 领域，以及业务函数和 CMD 入口所在的文件。加载器也会加入项目依赖和用到的标准库。 |
| 2. 读语法 | [词法分析](rust/src/syntax/lex) → [语法分析](rust/src/syntax/parse) → [语法树](rust/src/syntax/ast) | 解析函数的名字、输入、输出和函数体，保留它们在原文件里的位置。此时能读懂表达式的结构，还没有判断它的类型是否正确。 |
| 3. 检查含义 | [格式检查](rust/src/compiler/format) → [程序检查](rust/src/compiler/check/program/mod.rs) | 确认 CMD 绑定的函数存在，参数和返回值的类型正确。检查结果存入 [Program](rust/src/compiler/model/program.rs)。例如，问候函数声明返回 Text，却给输出赋了 Int，编译器会在这里报错，不会进入原生编译。 |
| 4. 生成 Rust | [构建入口](rust/src/compiler/build/mod.rs) → [所有权分析](rust/src/compiler/check/ownership) → [代码生成](rust/src/compiler/emit/mod.rs) | 构建入口核对项目的 API 快照（如有），准备前端资源。编译器再判断参数能借用还是要移交所有权，生成问候函数和调用它的命令入口。 |
| 5. 生成可执行文件 | [单文件发行的内置编译](rust/src/compiler/build/local.rs)、[源码开发的 Cargo 构建](rust/src/compiler/build/cargo.rs) | 发行命令使用随文件提供的编译器、链接器和预编译运行库。源码开发使用 Cargo。构建成功后写入可执行文件；目标文件已存在时会报错。 |

`dever check` 完成项目检查，不构建二进制。`dever run` 与 `build` 共用原生编译步骤：run 启动生成的程序，build 将它写入指定路径。有本地组件前端时，run 读取开发资源，build 准备要随程序交付的资源。`dever inspect` 使用[源码索引](rust/src/compiler/inspect/mod.rs)生成符号和调用关系，不启动应用。

## 标准库、运行库和编译器有什么区别

- [lib/](lib/README.md) 是应用能调用的 Dever 标准库。要查函数名、参数和返回类型，从这里读对应的 .dv 声明。
- [rust/src/runtime/](rust/src/runtime/lib.rs) 是 Rust 运行库。数据库连接、HTTP 服务、任务调度等能力在应用运行时由这里实现。构建器按程序使用的能力选择运行库功能。
- [rust/src/compiler/model/](rust/src/compiler/model) 是编译器内部的类型和程序结构，用于检查和生成代码。这个目录不是应用项目里的 data/，也不负责执行数据库查询。
- [build/](build/README.md) 用于组装 Dever 发行文件；上表的 [compiler/build/](rust/src/compiler/build/mod.rs) 用于构建用户应用。

## 修改源码时从哪里开始

| 要解决的问题 | 先看哪里 | 对应测试 |
| --- | --- | --- |
| 一段代码解析不了，或格式化结果不对 | syntax/parse、compiler/format | [语法测试](test/rust/syntax.rs) |
| 程序接受了错误类型，或拒绝了合法表达式 | compiler/check 及 compiler/model | [编译器测试](test/rust/compiler.rs)、[程序检查测试](test/rust/program.rs) |
| 类型检查正确，但生成的程序结果不对 | compiler/emit；涉及数据库、网络等操作时再查 runtime 对应模块 | [原生执行测试](test/rust/native.rs)、[运行库测试](test/rust/runtime.rs) |
| 命令、前端打包、依赖或构建输出不对 | cli、compiler/project、compiler/package、compiler/build | [构建测试](test/rust/build.rs) |

具体的构建命令和性能测试方法见[编译器与运行库开发说明](rust/README.md)。
