# 外部 Worker SDK

业务多文件与资源通过 external 块的 file 声明逐个选择，路径相对入口文件目录。Go 使用 go:embed；JavaScript/Python 按模块目录读取资源。未声明的业务文件不随程序交付。

SDK 绑定编译器 inspect --json 输出的 worker_contracts 条目。业务只提供对应 Port 操作的处理函数，不维护协议帧、签名副本或 schema 摘要。external exec 运行已编译的 ELF；external pip/npm/go 经 dever lib install 准备固定官方工具和原生锁，构建时生成入口并嵌入运行资源，详见 [语言说明](../LANGUAGE.md#gojavascript-与-python)。

| SDK | 处理函数 | 接入 |
| --- | --- | --- |
| Python | async def add(payload, setting) | main(Worker(manifest, handlers)) |
| JavaScript | async function add(payload, setting, signal) | await main(new Worker(manifest, handlers)) |
| Go | func Add(context.Context, any, any) (any, error) | New(manifestBytes, handlers)，再 Serve(stdin, stdout) |
| C/C++ | dever_ffi_handler 的 open/invoke/close | dever_ffi_serve(&handler, manifestBytes) |

例如 Python 只写：

~~~python
async def add(payload, setting):
    return {"out": payload["value"] + setting["offset"]}
~~~

结果保留 Port 的输出字段名，包括单输出。Python、JavaScript 和 Go 通过 manifest 在 SDK 边界检查类型，必需字段不能省略，可空字段写 null；Int 保留完整有符号 64 位精度。无载荷普通枚举使用声明名称，SDK 拒绝未知值，支持记录、列表与可空字段中的枚举。业务失败使用 BusinessError(identity, payload)，必须是 Port 声明的名义错误。C/C++ 回调输出 JSON，最终具体 Port 类型由 Dever 生成解码器检查。

处理函数须响应各自的取消机制。Python 接收任务取消，JavaScript 接收 AbortSignal，Go 接收 context.Context；一秒内未退出则 SDK 失败，父进程继续按两秒清理期限回收进程组。C/C++ 同步回调不支持协作取消，超期由父进程终止。stdout 专用于协议，日志使用 stderr。Worker 只隔离进程故障，不是运行不可信代码的沙箱。

## 依赖与开发验证

Python 需要 3.11 以上，依赖由 pyproject.toml 声明、uv.lock 锁定；simplejson 保留 Json 数字的精度。JavaScript 需要支持 JSON.rawJSON 的 Node 22 以上；使用 jsonc-parser 的访问接口解析 JSON，decimal.js 比较精确范围，package-lock.json 固定依赖。Go 需要 1.25 以上，直接使用标准库，无第三方运行依赖。

C SDK 使用 [yyjson 0.12.0](https://github.com/ibireme/yyjson/releases/tag/0.12.0)，来源与 SHA-256 固定在 c/dependency.json。把 yyjson.c、c/wire.c 和 c/dever_ffi.c 一起编译，并把 yyjson.h 与 dever_ffi.h 加入头文件搜索路径；不需要 CMake。第三方源码不复制进 SDK。

所有命令在项目开发容器执行。先准备 Python SDK 依赖，并在 sdk/javascript 执行 npm ci --ignore-scripts。DEVER_SDK_PYTHON 指向安装了 Python SDK 依赖的解释器。执行：

~~~sh
cargo +1.95.0 test --locked --offline --test build port::worker -- --test-threads=1
~~~

提供已经按 dependency.json 校验的 yyjson 源码目录后，单独执行 C/C++ 验证：

~~~sh
YYJSON_ROOT=/path/to/yyjson-0.12.0 cargo +1.95.0 test --locked --offline --test build port::worker::c_and_cpp -- --ignored --test-threads=1
~~~

测试使用编译器的真实合同，执行真实 SDK 子进程；它们不代替解释器、动态库、GPU 环境、跨架构和离线发行验收。原生生态专项使用固定官方工具、真实第三方包、删除入口源码后的产物执行及临时资源清理：

~~~sh
DEVER_HOME=/absolute/cache cargo +1.95.0 test --locked --offline --test build port::native -- --ignored --test-threads=1
~~~

该专项内部的显式 lib install 可以联网；Cargo 自身保持离线。首次执行会准备官方工具和包，后续恢复原生锁。跨架构和真实 GPU 运算须在对应环境验证。

## C ABI

ABI 为 DEVER_FFI_ABI_V1。manifest、operation、setting 和 payload 都是调用期间借用的字节，不保证 NUL 结尾，回调不能保留它们的地址。open 成功后 close 调用一次；invoke 串行执行。

输出缓冲由 SDK 分配。回调只写 capacity 以内的数据并设置 size，不能替换或释放指针。DEVER_FFI_OK 返回输出记录的 JSON；DEVER_FFI_ERROR 返回含 error 和 payload 的对象；DEVER_FFI_FAULT 使会话失败。C++ 异常不得跨 C ABI。
