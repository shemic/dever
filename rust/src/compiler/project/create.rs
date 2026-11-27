//! 最小项目只有一个业务操作和入口；不预建没有用途的 Model、Port 或 Service。
use std::{fs, io, path::Path};

const FILES: &[(&str, &str)] = &[
    (
        "module/hello/greeting/flow/greeting.dv",
        "greet(name: Text) (message: Text) {\n  message = \"Hello, \" + name\n}\n",
    ),
    (
        "module/hello/greeting/api/greeting.dv",
        "cmd greet = app.greet\n",
    ),
    (
        "module/hello/greeting/README.md",
        "# 问候\n\n接收姓名并返回问候语。入口调用 App，不增加转发层。\n",
    ),
    (
        "module/hello/greeting/doc/greeting.md",
        "# 问候\n\n## hello.greeting.app.greet\n\n把传入姓名组成问候语，不读取配置或持久数据。\n",
    ),
    (
        "README.md",
        "# Dever 项目\n\n执行 `dever check .` 检查项目。\n\n执行 `dever run . -- hello.greeting.greet '{\"name\":\"Dever\"}'` 运行问候入口。\n\n执行 `dever inspect . --links` 生成源码流程索引。\n",
    ),
    (
        "AGENTS.md",
        "# 项目开发\n\n开始任务前先读取适用的父级 AGENTS.md；项目位于 /dm 时，先读取 `/dm/AGENTS.md`，再读取目标路径适用的子级规则。\n\n使用当前 Dever 版本的语言 Skill。在 data/ 中用 type 定义持久化数据，业务按 rule、flow、loop 的真实职责组织；不重复校验已由类型和入口保证的条件，不补默认值掩盖错误，不强制 DTO、View 或 Service 包装。源码说明放在领域 README.md 与 doc/，link.md 由 inspect 生成。\n",
    ),
];

pub fn create(destination: &Path) -> io::Result<()> {
    // create_dir 拒绝已有目录（包括软链接），因此不会写入或清理用户项目。
    fs::create_dir(destination)?;
    for (name, text) in FILES {
        let path = destination.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, text)?;
    }
    Ok(())
}
