# Agent

## assistant.agent.app.ask

模型可以直接回答，也可以请求使用计算工具。函数返回模型的最终回答和调用次数。如果用完允许的轮次仍没有回答，函数会报错。

## assistant.agent.app.think

每次消费一个轮次，得到最终回答便停止。全部轮次共享消息历史，工具结果进入下一次模型请求。

## assistant.agent.app.calculate

根据工具名选择加法或乘法。参数类型和范围由 Port 返回边界保证，这里只做计算。
