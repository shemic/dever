# 随包标准库

库按真实引用加载，不需要 import；签名和失败类型以对应 `.dv` 源码为准，编译器与编辑器使用同一份声明。

| 用途 | 源码 |
| --- | --- |
| 文本与数字 | [text](text.dv)、[int](int.dv)、[float](float.dv)、[decimal](decimal.dv)、[math](math.dv) |
| 标识和时间 | [uuid](uuid.dv)、[id](dever/id.dv)、[time](dever/time.dv) |
| 字节和 JSON | [bytes](dever/bytes.dv)、[json](dever/json.dv)、[文档节点](dever/json/value.dv) |
| 密码、Secret 与摘要 | [crypto](dever/crypto.dv) |
| 任务、通道与文件 | [task](dever/task.dv)、[io](dever/io.dv)、[process](dever/process.dv) |
| 网络和协议 | [net](dever/net.dv)、[tls](dever/tls.dv)、[http](dever/http.dv)、[sse](dever/sse.dv)、[websocket](dever/websocket.dv) |
| 数据库和认证 | [database](dever/database.dv)、[auth](dever/auth.dv) |
| HTTP 上下文与 Cookie | [api](dever/api.dv)：类型与安全选项；读写由编译器绑定真实请求 |
| 上传和存储 | [storage](dever/storage.dv)：Upload 经本领域 Port 交给 Adapter 保存；临时文件由请求边界回收。事务内用 putBytes 保存已有字节 |

data 读写、身份/权限、请求上下文和测试原语由编译器结合当前模型与入口绑定，其签名取决于具体的数据类型或入口。行为和边界见 [语言说明](../LANGUAGE.md)，应用写法见 [Dever Skill](../skills/dever/SKILL.md)。

普通函数用于纯计算，有外部效果时使用 flow/rule/loop。沿用声明中的具体结果和失败类型，不把错误转换成默认成功。运行库负责所属资源的取消和收尾，业务只履行语言要求的消费义务。
