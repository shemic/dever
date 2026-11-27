# 文字游戏：逃出房间

玩家查看房间、寻找钥匙、打开门，也可以退出。业务入口 [flow/escape.dv](module/game/escape/flow/escape.dv) 和 [game.dv](module/game/escape/api/web/game.dv) 分别组织游戏流程和 HTTP 路由；状态分支定义在 [rule/escape.dv](module/game/escape/rule/escape.dv)。游戏不需要数据库或登录。两个入口都是公开 POST，直接绑定现有业务定义。

在项目目录执行 `dever check .`、`dever test .`，然后用 `dever run . -- api` 启动服务。监听配置见 setting.json；需要改地址时修改配置，不改业务源码。

启动后打开配置中的站点地址，首页是 [游戏页面](module/game/front/src/index.html)。`dever run` 读取组件的 `front/src`；`dever build` 生成并内嵌 `front/dist`。页面使用同源 API，游戏规则由 Dever 的 step 表处理，无需单独启动前端服务。

阅读顺序是 `play → advance → step`。所有状态分支集中在 `step` 规则表，`play` 负责消费行动列表；`foldUntil` 遇到胜利或退出就停止，不执行后面的行动。`start` 只是初始状态构造，不另建 Service。

## 一次玩完

以下请求使用 [setting.json](config/setting.json) 中配置的监听地址：

```http
POST /game/escape/web/game/play
Content-Type: application/json

{"actions":["Look","Search","Open"]}
```

成功响应的 data 预期为：

```json
{
  "stage": "Won",
  "message": "门开了，你逃出了房间！"
}
```

`play` 返回最后一回合的结果。空列表返回开场状态；`["Open"]` 提示需要钥匙；`["Search","Open","Quit"]` 在 Open 时获胜，后面的 Quit 不执行。

## 一步一步玩

界面逐回合向下面的路径发送 JSON，下一回合使用上次返回的 stage：

```http
POST /game/escape/web/game/step
Content-Type: application/json

{"stage":"Locked","action":"Look"}
```

| 输入状态 | 行动 | 下一状态 | 屏幕内容 |
| --- | --- | --- | --- |
| Locked | Look | Locked | 门锁着，桌上有一个盒子 |
| Locked | Search | KeyFound | 找到钥匙 |
| KeyFound | Open | Won | 逃出房间 |

这是无存档、无奖励的 HTTP 规则演示，状态由调用者保存。客户端传入的 stage 不是可信的联网游戏存档；若做排行榜、奖励或多人游戏，状态应放数据模型并由服务端推进。

## 改规则时改哪里

新增动作时修改 Action 和 `step` 表；新增房间状态时修改 Stage 和对应行。编译器必须检查组合是否互斥穷尽，不靠补一个万能 else。Won/GaveUp 的整行是“游戏已经结束”的明确业务行为。

入口收到无法识别的动作会报错。每次行动返回 `stage` 和 `message`；`stage` 为 `Won` 或 `GaveUp` 时，游戏结束。

业务测试见 [scenarios.dv](test/game/escape/scenarios.dv)。HTTP 集成测试另外验证真实入口解码与未知动作拒绝；生成的 [link.md](module/game/escape/link.md) 展示源码工作流。
