# Dever 快速上手

本教程实现一个问候函数，分别通过命令行和 HTTP 调用，并验证其返回值。示例不依赖数据库或外部服务。

## 创建项目

下载 Linux x86_64 的 `dever`，执行 `chmod +x dever`，再把它放到 `PATH` 中的目录。这个文件包含编译所需的工具，可以直接运行项目和生成可执行文件。执行 `dever --help` 查看命令。

~~~sh
dever new greeting_app
cd greeting_app
dever check .
dever run . -- hello.greeting.greet '{"name":"Dever"}'
~~~

`dever new` 要求目标目录不存在。`dever run` 执行入口 `hello.greeting.greet`，返回：

~~~json
{"code":0,"message":"ok","data":"Hello, Dever"}
~~~

如果传入 `{}`，命令会报告缺少必填字段 `name`，并以非零状态退出。

用 `dever build . --output ./greeting` 生成应用程序。生成后可以直接执行 `./greeting hello.greeting.greet '{"name":"Dever"}'`。应用程序不依赖项目源码或 `dever` 命令。

## 业务函数与入口

项目目录 `module/hello/greeting/` 表示 `hello` 组件的 `greeting` 领域。`flow/greeting.dv` 负责生成问候语；`api/greeting.dv` 定义调用它的命令。函数接收文本参数 `name`，把问候语写入输出 `message`：

~~~dever
greet(name: Text) (message: Text) {
  message = "Hello, " + name
}
~~~

`api/greeting.dv` 中的 `cmd greet = app.greet` 将命令 `greet` 绑定到本领域函数。完整命令名 `hello.greeting.greet` 依次由组件名、领域名和入口名组成。CMD 和 HTTP 可以绑定同一个函数，问候逻辑只需实现一次。

## 添加 HTTP 入口

创建目录 `module/hello/greeting/api/web/`，在其中新建 `greeting.dv`。HTTP 入口复用同一个业务函数：

~~~dever
public get greet = app.greet
~~~

在项目根创建 `config/setting.json`（如无 `config/` 目录，先创建）。配置监听地址和站点：

~~~json
{
  "http": { "host": "127.0.0.1", "port": 8080 },
  "sites": { "web": { "path": "web", "hosts": ["127.0.0.1"] } }
}
~~~

添加 HTTP 入口后，即使只运行 CMD，也需要这份 `config/setting.json`。

用 `dever run . -- api` 启动服务。在另一终端发起请求：

~~~sh
curl --fail --get --data-urlencode 'name=Dever' \
  http://127.0.0.1:8080/hello/greeting/web/greeting/greet
~~~

响应的 `data` 字段为 `"Hello, Dever"`。路径由组件、领域、API 文件相对路径和入口名组成。`public` 允许匿名访问；`get` 从查询参数读取具名输入。用 `Ctrl+C` 停止服务。若端口已被占用，同时修改配置和请求地址。

如果组件需要网页，把公开文件放在 `module/hello/front/src/`，再按[组件前端说明](LANGUAGE.md#组件前端与-typescript-客户端)挂载。

## 测试和阅读代码

新建 `test/hello/greeting/greeting.dv`。测试函数名与文件名对应，不接收输入，也不返回业务值：

~~~dever
greeting() () {
  assertEq(app.greet("Dever"), "Hello, Dever")
}
~~~

~~~sh
dever fmt .
dever check .
dever test . --filter hello.greeting.greeting
dever inspect . --links
dever inspect . --links --check
~~~

`test` 验证业务函数的返回值；HTTP 请求验证这个地址是否能接收 `name` 并返回同一句问候语。`inspect --links` 根据源码和领域说明生成 `module/hello/greeting/link.md`。

分支用 `rule`，多步操作用 `flow`，遍历和聚合用 `loop`，持久化用 `type` 数据模型。语法和边界见[语言参考](LANGUAGE.md)，库函数见[标准库](lib/README.md)，领域说明和导航见[源码说明与流程图](DOCUMENTATION.md)。

## 使用 AI 开发

按[应用开发规范](skills/dever/SKILL.md)为开发工具提供项目目录，以及与 `dever --version` 对应的语言参考和标准库说明。
