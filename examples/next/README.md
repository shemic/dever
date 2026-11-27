# Dever 示例项目

| 示例 | 阅读入口 | 运行条件 |
| --- | --- | --- |
| [文字游戏](text_game/README.md) | `game.escape.play`：规则表、状态推进和提前结束 | 可以直接运行，使用公开 HTTP，不需要数据库。 |
| [小 CMS](cms/README.md) | `content.article.publish`：数据模型、事务、分类与评论 | Test 使用隔离 SQLite；后台 HTTP 需要真实身份 Provider。 |
| [Agent](agent/README.md) | `assistant.agent.ask`：模型 Port、工具调用与轮数限制 | Test 使用模型替身；真实调用需要支持工具调用的模型和身份 Provider。 |

在示例目录执行 `dever check .` 和 `dever test .`。真实 HTTP 的启动方式、请求和预期结果见各示例说明。`link.md` 由 `dever inspect . --links` 从源码生成。

[业务合同夹具](workflows/README.md)用于展示订单与支付、审批、组织树、租户导入及筛选写法。它们没有组合成可运行的应用。

从空目录开发，请阅读[快速上手](../../GETTING_STARTED.md)。
