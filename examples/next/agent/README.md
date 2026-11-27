# 小型 ReAct Agent

本例演示 ReAct 工具调用：模型选择工具，Dever 执行计算并将结果交给模型，直到得到回答或耗尽轮次。模型通过 Ollama 的 [Chat API](https://docs.ollama.com/api/chat) 调用。[工具往返测试](test/assistant/agent/tool_roundtrip.dv)仅替换模型 Port，实际执行工具、消息追加和轮次推进。

## 从这里读

1. [chat.dv](module/assistant/agent/api/web/chat.dv)：一行受保护的 `long post ask`，外部模型调用不放进数据库事务。
2. [flow/agent.dv](module/assistant/agent/flow/agent.dv)：先看 `ask → think → step → respond`。
3. 同文件 `executeTools → executeTool → calculate`：真正执行加法、乘法，把结果追加为 tool 消息。
4. [port/agent.dv](module/assistant/agent/port/agent.dv) 和 [适配器](module/assistant/agent/javascript/chat.mjs)：一次模型调用的类型边界与 Ollama 协议转换。

```text
ask
  think：最多调用模型 max_rounds 次
    step：携带完整消息历史调用模型
      respond
        有工具调用 → 顺序执行 → 追加工具结果 → 下一轮
        无工具调用 → 保存最终回答 → 结束循环
  check：有回答则返回；预算耗尽仍未回答则明确失败
```

工具是普通的 Dever 计算，没有动态执行代码、工具注册表或通用 Agent 框架。`calculate` 的两行就是允许执行的全部工具。这里的工具无副作用；以后添加发邮件、支付等工具，须另行定义权限、确认和失败合同，不能照搬纯计算工具的处理。

## 怎么用

先在 [setting.json](config/setting.json) 填入实际 Ollama `/api/chat` 地址、支持 function tools 的模型名和每次请求的超时。示例地址故意使用 `.invalid`，不会指向某个已有服务。不自动启动、下载模型或调用收费服务。

HTTP 入口默认要求身份与对应权限，不公开模型调用能力。当前配置只列出站点路径、监听地址和模型设置，**真实登录 Provider 尚未接入，不能直接启动为完整服务**。运行前须接入 Provider、verify、登录和授权；缺失时明确报错，不增加假身份或降为匿名。

在项目目录执行 `dever test .` 验证业务；用 `dever lib install .` 准备受管 Node Worker 及原生依赖锁。真实认证和模型配置准备好之后，网页发送下列请求，携带已有登录凭据：

```http
POST /assistant/agent/web/chat/ask
Content-Type: application/json

{
  "question": "先算 12 加 30，再把结果乘以 2。请使用工具。",
  "max_rounds": 5
}
```

一种可能的调用过程如下；这不是实测记录，也不保证模型每次选择完全相同的路径：

| 轮次 | 模型请求 | Dever 执行 |
| --- | --- | --- |
| 1 | `Add(a=12, b=30)` | 得到 42，写入消息历史 |
| 2 | `Multiply(a=42, b=2)` | 得到 84，写入消息历史 |
| 3 | 最终回答 | 返回 `answer` 和 `rounds=3` |

同一轮多个工具按模型返回顺序执行，所有结果都带工具名称回传。模型最后一轮仍要求工具时，循环消耗完预算，主流程的 check 报 `BudgetExceeded`。`max_rounds` 统计模型调用次数，不是工具数。

消息追加直接写在 step 中，最终回答直接放入 State。工具循环只接收消息列表，不搬运整个 Agent 状态；不另设 remember、complete、finish 转发函数。

## 哪些检查只做一次

`Arguments` 声明参数类型与范围，受管 Worker 返回到 Dever 时按生成的合同校验，内部 `calculate` 不再检查。ToolName 使用普通枚举；未知工具名、错误参数和超范围值在 Port 边界拒绝。Ollama 的工具描述提供协议所需的名称与 JSON 形状，不在 JavaScript 重写参数范围或业务计算。

网络、超时、取消、JSON 和 Worker 合同错误直接传播，不自动重试，不补空答案。Ollama 普通回答可省略 `tool_calls`，适配器按协议转成空列表；明确的 null 或损坏结构不作“没有工具”处理。适配器接收并传播 Worker 的取消信号。

本例尚未完成真实 Ollama 模型调用与真实登录 Provider 接入。Worker 范围/枚举、受管资源和取消收尾由核心专项测试覆盖，不能据此声称已完成该项目的外部环境验收。JavaScript 单测只核对协议转换与错误传播。工作流由 [link.md](module/assistant/agent/link.md) 从真实源码生成。

## 新编译器的验收输入

| 场景 | 应有结果 |
| --- | --- |
| 未登录或没有入口权限 | 在 HTTP 边界拒绝，不调用模型 |
| 第一轮直接回答 | 返回答案，rounds=1 |
| 加法后乘法，再回答 | 工具结果进入下一轮消息，最终为 84 |
| 同轮多个工具 | 按顺序各执行一次，保留全部结果 |
| 每轮都要求工具 | 达到预算报 BudgetExceeded |
| 未知工具、缺参数、超范围 | Port 边界拒绝，不执行工具 |
| 网络失败、模型超时 | 保留失败，不返回空字符串成功 |
| 调用取消 | 停止网络与后续轮次，等待 Worker 收尾 |
