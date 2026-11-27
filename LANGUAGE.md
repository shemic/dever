# Dever 语言参考

本文描述 Dever 的语法、类型规则、运行行为和限制。入门示例见[快速上手](GETTING_STARTED.md)。

- **语言基础：**[类型与函数](#类型与函数)、[领域配置](#领域配置)、[标准库](#标准库)、[三表](#三表)、[循环](#循环)、[集合](#集合)、[JSON](#json)。
- **应用开发：**[项目与命令](#项目与命令)、[数据模型与事务](#数据模型存储与事务)、[HTTP](#http-入口)、[REST](#声明式-rest)、[Job](#job-与-utc-调度)、[项目测试](#项目测试)。
- **外部能力：**[并发](#并发)、[任务组合](#任务组合)、[网络与资源](#网络与资源)、[Port 与 Adapter](#port-与-adapter)、[外部 Worker](#外部-worker)、[Package](#dever-package)、[上传与存储](#上传与存储)。

Dever 源文件使用 UTF-8 编码，扩展名为 `.dv`。语句末尾不写分号。函数使用 lowerCamelCase，类型使用 UpperCamelCase，字段和局部值使用 lower_snake_case。先用 `dever fmt` 统一格式，再执行 `check`、`run` 或 `build`。

`#` 注释到行末，也可跟在代码后。`/* ... */` 是可跨行的块注释，不嵌套，作为空白处理；块内换行不分隔语句。字符串内的标记仍是普通文本，`//` 仍表示整数除法。`dever fmt` 保留注释，生成 Rust 时不输出注释。局部实现的原因写在源码，业务规则写在[领域说明](DOCUMENTATION.md)。

## 类型与函数

普通函数只进行值计算，可以使用赋值、字段更新、check 和零输出调用。参数只读，输出必须全部赋值。普通记录、带载荷 choice、error 分支、Int、Float、Decimal、Bool、Text、Bytes、Json、Secret、Uuid、DateTime、Date、Time、Duration、List、Map 和可空类型均参与静态类型检查，并编译为具体 Rust 类型。Decimal 使用 decimal128；不能与 Float 隐式混合。时钟、顺序异步调用、独立任务和并发资源的用法见下文。

普通数据操作直接传 Text 参数；只有业务需要在操作前使用规范化后的值或验证长度时，才在函数入口引用非空文本字段。例如字段为 `account: Text(1, 64) lower unique`，参数声明为 `username: data.account.account`。进入函数体前，语言按该字段规则去除首尾空白、转小写，再检查 Unicode 字符数；长度不合规时返回 Invalid。函数直接按 username 查询，内部函数接收普通 Text。引用不继承 unique 或默认值，也不影响独立的 Secret 参数。

常量使用 const name = value，可按需标注类型与范围。值只能是标量字面量、无载荷 choice 或已有常量引用，支持明确类型的 null；不执行函数或算术表达式。常量在编译期检查，范围与布尔事实直接传给使用方；同文件只能引用前面声明，跨文件按依赖顺序解析，访问仍受角色与领域无环约束。Decimal 使用固定字节构造，Text 只读时使用静态字面量，需要持有时才构造 String。修改常量会更新真正受影响的生成模块，导航保留声明与各处引用。

~~~dever
const min_quantity: Int >= 1 = 1
const price: Decimal = 19.90
const label = "标准套餐"
~~~

## 领域配置

领域配置在 app/domain 中声明 setting name: Type，读取 config/setting.json 的 module.<组件>.<领域>.<名称>。支持 Bool、Int、Float、Decimal、Text、Secret、Uuid、日期时间、可空值、列表、确定字段的普通 record 和无载荷非错误 choice；Adapter 私有配置和实现选择见下文。配置字段必须出现，可空字段用显式 null；嵌套记录也拒绝缺失、重复和未知字段，不补默认值。根配置按项目声明和实际能力生成，module/adapter 只接受已声明字段；database、http、job 和 tenant 配置见各能力章节。

~~~dever
setting page_size: Int >= 1 and <= 100
setting site_name: Text

pageSize() (size: Int >= 1 and <= 100) {
  size = page_size
}
~~~

对应 demo.site 领域的配置：

~~~json
{"module":{"demo":{"site":{"page_size":20,"site_name":"内容站"}}}}
~~~

配置仅在进程启动时按声明解码一次，错误拒绝启动；范围保证直接进入后续类型检查。读取配置是纯计算，可在普通函数和三表中使用，受角色边界与领域无环约束；const 不能读取 setting，同领域不能重复声明同名配置。check、inspect 和 build 不读取实际配置，也不把配置值嵌入生成源码或缓存。

run 从源码项目根读取 config/setting.json；单文件从所在目录读取。构建产物从自身目录读取 config/setting.json，可在应用参数开头显式传 --config <路径>；开发运行同样可用 run <源码> -- --config <路径>。配置启动后保持不变，修改文件在下次启动生效。生成代码只向真正使用配置的调用链传不可变引用，文本、列表和记录只读时借用；返回拥有值或修改副本时才复制所需数据。业务不添加 Context、查字典或重复校验。

## 标准库

文本和数值使用随包的普通函数，按引用加载源码；领域中的纯计算也能直接调用，无需自己的包装层：

~~~dever
flow readQuantity(value: Text) (quantity: Int?)
| step | kind | do |
| cleaned | calc | text.trim(value) |
| quantity | calc | int.parse(cleaned) |

displayPrice(value: Decimal) (label: Text) {
  label = decimal.toText(decimal.round(value, 2))
}
~~~

| 库 | 函数与边界 |
| --- | --- |
| text | trim/lower/upper、contains/startsWith/endsWith/isEmpty、replace/join 直接采用 Rust 标准库语义 |
| text | codepoint 要求恰好一个 Unicode 码点；fromCodepoint 拒绝负数、代理区和超出 Unicode 的值；无效输入返回 null |
| text | at/slice/indexOf 按码点计数，slice 为半开区间；非法下标、范围或未找到返回 null；split 的空分隔符拆成码点且不添加首尾空项，非空分隔符保留空段 |
| int | parse 接受有符号十进制 Int，越界或非法文本返回 null；toText 输出十进制文本 |
| float | fromInt 显式转为 Float，parse/toText 使用 f64；特殊文本只接受 NaN、inf、-inf，拒绝空白和下划线；超出有限范围可得到无穷值 |
| decimal | fromInt 精确转换；parse 要求有限且可精确表示，非法文本返回 null；toText 输出规范十进制文本；round 使用银行家舍入，负 places 表示舍入到十、百等位 |
| math | sqrt/sin/cos/log/pow/isNan/isFinite/isInfinite 直接使用 f64，log 是自然对数 |
| uuid | parse 返回 Uuid?，只接受 8-4-4-4-12 带连字符的十六进制形式，大小写等价；toText 输出小写标准形式 |

decimal.round 无法表示指定结果时产生带库源码位置的运行故障，不补零或返回原值。Float 的 NaN/无穷可以参与计算，但不能跨 JSON 输出边界。可空解析结果必须通过实际业务的 rule/check 收窄；内部使用已经检查的具体类型，不重复解析。标准函数与项目函数使用同一调用图和导航；dever.system 原语只供随包库使用。

Secret 只能从 setting、CMD 输入和 typed JSON 边界接收，不能由普通 Text/Bytes 转换而来，也不能用于 const、字符串拼接、普通比较、contains、JSON 编码或入口输出。限制会穿透 record、choice、List、Map 和多输出结果。Secret? 可判断是否为 null，并用 rule/check 收窄；内部函数可传递 Secret，只有受控运行库操作能读取其字节。

~~~dever
setting signing_key: Secret

sign(payload: Bytes) (signature: Bytes) {
  signature = dever.crypto.hmacSha256(signing_key, payload)
}
~~~

dever.crypto.sha256(Bytes) 返回 Bytes，hmacSha256(Secret, Bytes) 返回 Bytes，constantTimeEq(Bytes, Bytes) 返回 Bool。实现使用 RustCrypto 的 sha2/hmac/subtle；恒定时间比较只隐藏相同长度输入的内容差异，不隐藏长度。Secret 自身及拥有的副本释放时由 zeroize 清零，原生 Debug 只显示脱敏标记；业务没有打印接口。含 Secret 的输入合同在解码失败时仅报告错误类别和行列位置，不回显原值；启动配置文本缓冲区用后清零。随机令牌、密码散列和验证的执行方式及错误类型见并发章节。

Uuid 是 16 字节不透明值，支持相等比较和 Map 键；不隐式转成 Text，也不参与大小比较、min/max 或排序。JSON/CMD 输入必须为标准 UUID 字符串，输出规范化为小写；这只在协议边界解析一次。

~~~dever
rule requireId(value: Uuid?) (id: Uuid)
| value | id |
| null | fail(Invalid) |
| other | value |
~~~

null/other 对所有可空类型统一收窄，包括 Float、Uuid、集合和记录。未区分 null 的通配格不建立非空保证。

### 日期时间与时钟

日期时间通过 dever.time 的 parseDatetime/formatDatetime、parseDate/formatDate、parseTime/formatTime、duration/add/subtract/difference 使用。四类值内部均为 8 字节，支持同类型比较、min/max 和稳定排序；类型之间及与 Int/Text 不隐式转换。

~~~dever
flow postpone(start: DateTime, millis: Int) (next: DateTime)
| step | kind | do |
| delay | calc | dever.time.duration(millis) |
| next | calc | dever.time.add(start, delay) |
~~~

DateTime 解析 RFC3339 并归一化为 UTC，接受 0–9999 年、最多三位小数，拒绝闰秒。Date 严格使用 YYYY-MM-DD；Time 使用 HH:MM:SS 或 HH:MM:SS.sss，拒绝跨日与闰秒。格式化省略零毫秒，否则保留三位小数。Duration 为有符号 i64 毫秒，DateTime 的加减和差值检查 i64 溢出；算术结果可以超出四位年份，但此时格式化和 JSON 输出明确失败。

解析及 DateTime 运算/格式化的业务失败默认传播，也可用 DateTimeResult/DateResult/TimeResult/DurationResult/TextResult 显式接收处理。Date、Time 的类型已保证有效，格式化不会失败，不能添加冗余 result 捕获。JSON 将前三种类型编码为规范字符串、Duration 编码为整数；字段类型在入口检查一次。

时钟调用写成普通表格步骤，不需要 async/await 修饰：

```dever
flow measured(millis: Int) (elapsed: Duration)
| step | kind | do |
| before | flow | dever.time.now() |
| - | flow | dever.time.sleep(millis) |
| after | flow | dever.time.now() |
| elapsed | calc | dever.time.difference(after, before) |
```

now 读取系统 UTC 时钟，保持同步；unixMillis 返回同一业务时钟的 Unix 毫秒值，Test 的 advanceClock 同时推进二者。monotonicNanos 返回相对本进程首次读取的单调纳秒，复用标准库 Instant，不受业务时钟推进影响；不可跨进程比较或当作日期保存。两种整数读取沿 ClockResult 传播越界错误，没有挂起或额外任务。sleep 接收毫秒、使用 Tokio 计时器挂起，不阻塞线程。负数或无法表示的截止时间传播 SleepResult.Failed；允许 0，仍按计时器调度。系统时钟可能调整，示例的 elapsed 不是单调时钟性能测量。业务失败默认传播，需要恢复时才显式 result/recover。

普通函数和 domain 保持无外部效果；有时钟或挂起效果的调用放在 app/adapter 的 flow 步骤、rule 结果格或 loop 结果格。实参、普通嵌套表达式、check、过滤列（含全为 - 的列）、排序键和 take 值必须纯；不能把调用藏进函数实参、记录或列表。编译器沿实际调用图和 handler 绑定传播效果，result 不抹掉效果，kind 为 calc 也不能绕过检查。已有纯库函数仍能正常嵌套调用。

只有实际挂起的函数生成 async fn/直接 await；只读参数跨挂起继续借用，不自动 clone，也不为每一步创建 Task。顺序 loop/fold/walk 在当前调用内逐步 await，错误立即停止后续处理。CMD 和单文件入口为挂起调用建立一个 Tokio current-thread 运行时；同步入口不创建运行时。计时器取消使用 future 析构；Task 在所属入口、实际派生任务或显式失败捕获边界完成异步收尾。

## 并发

flow 的 parallel 列把相邻步骤组成一个并发组：

~~~dever
flow delayed(value: Int, millis: Int) (out: Int)
| step | kind | do |
| - | flow | dever.time.sleep(millis) |
| out | calc | value |

flow together() (left: Int, right: Int)
| step | kind | parallel | do |
| left | flow | read | delayed(11, 5) |
| right | flow | read | delayed(22, 10) |
~~~

组名只能出现在一个连续段，至少两步；顺序行的 parallel 填 -。组内不能写 check 或读取同组结果，组后可直接使用全部结果。调用实参先按行序各计算一次，全部成功后才启动本组；实参失败时整组不启动。kind 的 - 仍可由 fmt 填写。

并发组在当前调用内同时推进，不承诺独立线程。首次观察到的失败取消其余步骤，同一次轮询多个就绪错误按行序选择；当前计时器和拥有的值在返回前析构。result 显式捕获的业务失败仍是该步的正常结果，不自动取消其他步骤，其错误义务仍须处理。调用者取消或运行故障同样释放本组当前支持的资源。只读值共享借用，借用与移动重叠才复制；独立字段可以分别移动。无挂起调用的组仍按行直接执行，但同样先准备全部实参。Task 在同组不能重复消费；失败退出后在所属捕获边界或入口等实际任务释放，完成收尾后才能恢复业务。进程、事务和其他独占资源仍待对应能力实现。

独立任务使用 flow 的 calc 行，参数先按源码顺序求值，目标函数随后在同一 Tokio 运行时中执行：

~~~dever
flow query(value: Int) (out: Int)
| step | kind | do |
| - | flow | dever.time.sleep(1) |
| out | calc | value |

flow main() (out: Int)
| step | kind | do |
| task | calc | run(query(42)) |
| out | calc | wait(task) |
~~~

run 接收静态具名调用，也支持已绑定 handler；不是先执行 query 再传给 run。纯计算目标仍在异步任务中执行，不能抢占不挂起的长计算；同步阻塞目标按下述 blocking 合同使用工作线程。wait 消费 Task 并交付目标函数的单个或多个输出，保留数值范围和名义错误义务。stop 只消费无输出 Task，取消后等待真实退出；已经完成的业务失败仍传播。需要接收错误时使用 result(wait(task)) 或 result(stop(task))，choice 仍须匹配目标函数的失败身份。run 只转交已有输入错误的处理承诺，wait 完成后才解除相应义务；stop 可能在工作执行前取消，不能借此丢掉尚未处理的输入错误。

Task 类型由 run 推导，不能声明为模型字段、函数参数或输出，不能复制、建立别名、存入容器或用于普通嵌套表达式。正常退出前必须通过 wait、stop、timeout 或 race 恰好消费一次；错误退出由所属执行边界取消并排空任务，不要求业务补清理步骤。任务操作写在 flow 的 calc 行；wait/stop/timeout/race 的 Task 参数允许直接嵌套 run，除此之外不能嵌入普通表达式。任务操作不能藏在 rule、loop 的结果格或普通函数里；rule/loop 可以调用包含这些步骤的 flow，并保留实际效果。

所有后代共用入口容量，当前沿用 4096 个同时在途任务的默认限额；容量耗尽明确报告带源码位置的运行故障，不排无界队列。参数最后使用时移动，需要保留原值时才复制；任务读取配置共享已经验证的配置，不重新解码或复制整份配置。普通顺序调用不增加 Scope；result 捕获会派生任务的调用时，先完成该调用的任务收尾再交付 choice。整个捕获 future 被取消时，收尾责任归还父边界。原始运行故障和附加故障保留，不能转为恢复成功。

CPU 计算使用 parallel(call)，直接等待并返回目标输出：

~~~dever
loop calculate(value: Int) (out: Int)
| each item in range(0, 4096) | result |
| out | sum (value + item) % 97 |

flow calculateBoth(value: Int) (out: Int)
| step | kind | parallel | do |
| left | calc | compute | parallel(calculate(value)) |
| right | calc | compute | parallel(calculate(value + 1)) |
| out | calc | - | left + right |
~~~

parallel 只写在 flow calc 行，接收同步纯函数的静态调用或已绑定 handler；编译器拒绝有时钟、挂起或其他外部效果的目标。目标可返回多输出，保留类型范围与名义错误义务；需要恢复时使用 result(parallel(call))，纯实参的失败仍在提交前向外传播。它返回普通结果，不能再用 wait 消费。单独的顺序行等待本次计算完成；示例的 parallel 列才让两次计算同时推进。

工作线程使用 Tokio 阻塞池，默认最多八个；提交前等待名额，排队时被取消不会执行调用。已开始的同步计算不能强制抢占，所属任务、捕获边界或入口须等待它真实结束；运行故障保留原始来源与载荷。实参先取得拥有权，工作线程内部仍按目标合同借用或移动；共享配置不重新解码。此工作名额独立于 run 的任务容量，业务不用补线程管理和清理代码。同步 Stream 使用文件 chunks；有界并发 loop 的写法见下文。

同步阻塞调用使用 blocking(call)，直接交付成功值，业务失败默认传播：

~~~dever
flow verifyPassword(password: Secret, hash: Text) (valid: Bool)
| step | kind | do |
| valid | calc | blocking(dever.crypto.passwordVerify(password, hash)) |
~~~

passwordHash(password) 生成 Argon2id v19 的 PHC 文本，每次使用新的 16 字节随机盐；沿用成熟库默认成本 m=19456 KiB、t=2、p=1。passwordVerify(password, hash) 在密码不匹配时返回 false；格式、算法、版本或成本不合法时传播 VerifyResult.Failed，格式错误与密码不匹配可分别处理。PHC 必须明确给出 m/t/p，成本不超过上述默认值；缺少参数时验证失败。Secret 在输入边界建立，内部不重复解码，释放时清零。dever.crypto.token(bytes) 是有随机效果的 flow，接收 16–1024 的字节数，直接从系统安全随机源生成 Secret。长度或随机源失败传播 TokenResult.Failed，保留随机源失败原因；不会返回空密钥或换用普通伪随机数。Secret 原地填充并在释放时清零，不转换为可打印文本。普通函数、纯计算 parallel、过滤或嵌套参数不能隐藏生成操作；run 可以显式派生它。

blocking 只写在 flow calc 行，目标须为已知的同步阻塞调用；可以传递已绑定 handler，保留多输出、范围与名义错误。纯计算用 parallel，已经挂起的调用直接调用，编译器拒绝混用。普通函数保持纯；同步 flow 可以直接调用阻塞标准库，但调用链一旦包含挂起，所有同步阻塞操作必须通过 blocking 或 run 隔离。result(blocking(call)) 只捕获目标业务失败，实参失败仍在提交前传播，运行故障不能恢复。

run 接收同步阻塞目标时返回 Task，并放到同一有界工作线程池；其 Task 容量和工作名额分别生效。排队取消不执行目标，调用已开始后须等待实际完成。stop/timeout/任务组 stop 保留该阻塞任务随后交付的业务失败，不能用取消或 fallback 抹掉错误。blocking 与 parallel 共用工作线程和故障记录，不另建线程池；文件、数据库等阻塞能力随相应标准库接入。

通道使用共享句柄；发送与接收只写成 flow calc 步骤：

~~~dever
flow mailbox(value: Text) (out: Text?)
| step | kind | do |
| messages | calc | channel<Text>(8) |
| - | calc | send(messages, value) |
| - | calc | close(messages) |
| out | calc | receive(messages) |
~~~

Channel<T> 的容量为 1–65536，创建时检查一次。send 等待空位并移交消息，receive 等待消息；close 同步关闭所有别名共享的通道并唤醒等待者，重复关闭无副作用。关闭后仍可领取缓冲消息，读空返回 null；发送到已关闭通道是带源码位置的运行故障。取消尚未完成的发送释放待发值，取消接收不丢队列消息。句柄复制只共享通道；不能比较、编码或跨 CMD/API 边界，包进 record、List 也不能绕过。Channel<T?> 的 receive 返回 T?，空消息和通道结束都表示为 null；需要区别“空消息”和“结束”时用具名 choice 表达空消息。发送错误值不解除调用方的错误处理义务。最后一个句柄释放时销毁剩余缓冲，不需要业务手动释放内存。

异步流按需消费，loop 自动负责关闭：

~~~dever
loop summary(values: AsyncStream<Int>) (first: Int?, sum: Int)
| each value in values | result |
| first | first value |
| sum | sum value |

flow total(values: List<Int>) (out: Int)
| step | kind | do |
| source | calc | stream(values) |
| result | loop | summary(source) |
| out | calc | result.sum |
~~~

stream 接收 List、Bytes 或 Channel，返回 AsyncStream；创建时不读取元素，Bytes 的元素为 Int。句柄别名共享同一个游标；loop 一次拉取后按行序分发，已完成的行不再执行。第一行 first 停止不会妨碍 sum 继续。来源耗尽、全部行完成、业务失败、运行故障或消费被取消时关闭源及其别名，不关闭调用者另外持有的 Channel；take=0 也关闭源但不拉取。显式 close(source) 是同步 flow calc 步骤，会唤醒挂起的拉取并释放源。AsyncStream<T?> 保留 null 元素，不将其误当作结束。

dever.task.ticks(millis) 是随包 flow，返回 AsyncStream<Int>；正数周期在创建边界校验，首次消费才注册定时器，计数从 1 开始，跳过错过的时刻。关闭不等待下一次到期。流不能比较、编码或跨 CMD/API 边界，普通函数不能隐藏创建和消费效果；count、first、close 不能借丢弃值解除未处理错误。同步 Stream 使用文件 chunks；AsyncStream 可以作为有界并发 loop 来源。

同步文件流使用 dever.io.chunks(file, limit)，返回 Stream<dever.io.ReadEvent>。构造时检查正数块大小及文件状态一次；每次拉取交付 Chunk(Bytes)，EOF 结束，读取错误交付一次 Failed(Text) 后结束。loop 的结果调用负责传播或显式处理该错误，过滤/count 不能丢弃已读取的失败。没有读取时不制造未来的错误义务。

同步流别名共享游标，消费结束、短路、失败或故障自动关闭全部别名；take=0 也关闭但不读取。关闭不关闭外部 File，调用者可继续从当前位置读取文件。同步 Stream 不能跨任务或挂起边界；在同步 flow 中创建并消费，再通过 blocking 调用整段 flow。业务不必逐块重复检查上限或手写清理分支。

文件操作使用随包 dever.io：

~~~dever
flow save(path: Text, bytes: Bytes) ()
| step | kind | do |
| file | flow | dever.io.create(path) |
| - | flow | dever.io.write(file, bytes) |
| - | flow | dever.io.close(file) |
~~~

open(path) 只读打开已有文件；create(path) 创建可读写的新文件，已存在则失败，不覆盖。两者返回 dever.system.File。read(file, limit) 要求正数上限，返回 ReadState.Read(bytes) 或 ReadState.End；一次读取可能少于上限，不补齐、不重试为伪成功。write(file, bytes) 使用 write_all 完成写入，close(file) 关闭所有别名；重复关闭、已关闭后的读写都传播具名错误。关闭不承诺持久化同步；最后一个别名释放时自动释放文件，失败和运行故障不要求业务补析构步骤。

File 别名共享文件位置与关闭状态，不复制底层文件描述符；不能比较、编码或跨 CMD/API 边界，嵌套 record 也不能绕过。文件操作是同步阻塞效果，挂起调用链通过 blocking 或 run 执行，沿用既有工作名额与真实收尾合同。open/create/read/write/close 的业务错误分别使用 OpenResult、ReadResult、WriteResult、CloseResult，默认传播；需要恢复时仍显式 result/recover。文件分块 Stream 的行为见上文。

## 网络与资源

标准输出使用 dever.io.println(text)，写入完整文本后追加一个换行。一次调用持有标准库 stdout 锁，不为追加换行复制整份文本；系统写入失败传播已有 WriteResult.Failed，保留原原因。它是明确的同步阻塞输出步骤，挂起流程使用 blocking(dever.io.println(text)) 或 run；不能藏在普通函数、过滤或纯计算 parallel 中。阻塞包装、子任务和静态 handler 保留输出效果。命令显式输出会出现在最终 JSON 响应之前，调用方应将业务输出与命令响应分开读取。

~~~dever
flow announce(text: Text) ()
| step | kind | do |
| - | flow | dever.io.println(text) |
~~~

进程参数使用 dever.process.arguments()，返回原始 argv[1..] 的 List<Text>，不包含程序路径；空字符串、空格、Unicode 和参数顺序原样保留，不解释命令行选项，也不自动去掉 CMD 的名称或 JSON 输入。系统参数在这一边界严格转换为 UTF-8，失败传播 ArgumentsResult.Failed，错误不回显参数内容。它是显式的进程读取效果，不是阻塞操作；可以在 flow/rule/loop 步骤或 run 中调用，普通函数和纯计算 parallel 不能隐藏它。



TCP 使用随包 dever.net，连接和监听返回共享的 dever.system.Socket / Listener；不能比较、编码或跨入口传输。业务沿同一个 flow 顺序调用：

~~~dever
flow sendPacket(host: Text, port: Int, bytes: Bytes) ()
| step | kind | do |
| socket | flow | dever.net.connect(host, port) |
| - | flow | dever.net.write(socket, bytes) |
| - | flow | dever.net.close(socket) |
~~~

connect(host, port) / listen(host, port) 允许域名或数值 IP；DNS 使用既有有界工作线程，已开始的系统解析须真实结束后收尾。端口在网络边界校验为 0–65535，listen 的 0 表示由系统分配，port(listener) 返回实际端口。connectTimeout(address, port, milliseconds) 只接受数值 IP 和正毫秒期限，超时取消建立连接，不将不可取消的 DNS 悄悄包含进时限。accept(listener) 挂起等待单个连接。

read(socket, limit) 返回 dever.io.ReadState.Read(Bytes) 或 End，limit 必须为正；读取最多 limit 字节，允许短读。write(socket, bytes) 完成整段写入；两个方向可并行，各方向内部串行。timeout(socket, milliseconds) 设置后续读写的正毫秒时限，包含等待同方向锁；不改变已经启动的操作。读取消不消耗尚未交付的数据；写取消、超时或失败发生在部分写入之后时撤销整个连接，避免后续调用接着发送残缺消息。close(socket) / closeListener(listener) 撤销全部别名并唤醒挂起操作，重复关闭明确失败；最后一个别名释放时自动释放资源。

chunks(socket, limit) 返回 AsyncStream<dever.io.ReadEvent>，按需读入 Chunk(Bytes)，EOF 结束，读取失败交付一次 Failed 后结束。connections(listener) 返回 AsyncStream<dever.net.ConnectResult>，每次拉取执行一次 accept，失败交付一次后结束。流关闭释放内部别名，保留调用方另持有的 Socket/Listener。它们沿用 AsyncStream 的错误义务：已交付的错误必须传播或明确恢复，不能通过 count/first/close 丢弃；仅取一个连接使用 accept，不要求先建立流。网络是显式效果，普通函数、过滤和 CPU parallel 不能隐藏网络操作；run、任务组与阻塞包装保留目标实际效果，仅隔离同步阻塞本身。TLS 和 HTTP 的连接参数见下文。

TLS 配置使用随包 dever.tls：system() 返回使用随包 Mozilla 根证书集合的 ClientTls；client(ca_pem: Bytes) 使用显式 CA，server(cert_pem: Bytes, key_pem: Bytes) 使用服务器证书链和一个私钥。空 CA、无效证书、缺少或重复私钥、证书与私钥不匹配都沿 ClientResult/ServerResult.Failed 传播，错误不回显 PEM 或私钥。

ClientTls / ServerTls 是不可变共享配置，可直接返回或在任务间传递，不能比较、编码、放进 setting 或跨 CMD/HTTP 边界。配置构造是纯操作，普通函数可直接调用，不要求额外的 flow、Service 或转换对象。握手由 rustls 验证信任链、有效期和主机名；HTTP/2 必须协商 h2。派生连接的 ALPN 不修改共享配置。服务入口使用下述 serveTls；HTTPS 客户端使用下面的 client/request。

HTTP 单次请求使用 `dever.http.send(address, port, request, limits)`，是显式挂起网络步骤。address 为数字 IPv4/IPv6；域名与 HTTPS 使用 client/request。Request 包含 method、target、headers 和 body；Response 包含 status、headers 和 body。`header(name, value)` 保留传入名称并构造文本头，名称验证与大小写规范化由发送边界的 http 库完成一次；直接构造 Header 则保留 Bytes 值。响应重复头和非 UTF-8 头值不合并、不丢失。

```dever
flow fetch(address: Text, port: Int) (response: dever.http.Response)
| step | kind | do |
| request | calc | dever.http.Request { method = "GET", target = "/articles", headers = [dever.http.header("Host", "example.test")], body = dever.bytes.fromText("") } |
| response | flow | dever.http.send(address, port, request, dever.http.defaultLimits()) |
```

默认 Limits 为 8192 字节头、1048576 字节正文、5000 毫秒整次请求时限、32 个连接及 `http2 = null`。显式 Http2Limits 选择明文 HTTP/2 prior knowledge，默认流数 16、流窗口 65535、连接窗口 262144；不自动降级协议。目标只接受 origin-form 路径或 OPTIONS `*`，必须恰好一个有效 Host；Content-Length、Transfer-Encoding、Upgrade 交给协议引擎，不允许业务伪造帧边界。连接失败、响应头或正文无效、超过限额时，调用返回 ResponseResult.Failed。连接驱动与响应共用调用 future，结束、超时或取消释放连接。单次 send 不建立连接池；流式下载使用下文的 open。

HTTP 连接池使用 client(origin, tls, limits, pool)、request(client, request)、closeClient(client)。origin 是固定的 http/https 来源，不含凭据、路径、查询或 fragment；域名在创建时通过有界 worker 解析一次，需要刷新地址时重建 client。TLS 使用显式 ClientTls 验证来源主机和证书；失败不改用其他 CA、明文或其他协议。请求没有 Host 时按来源补入，显式 Host 必须与来源一致；不跟随重定向、不自动重试。

~~~dever
flow load(client: dever.system.HttpClient) (response: dever.http.Response)
| step | kind | do |
| request | calc | dever.http.Request { method = "GET", target = "/articles", headers = [], body = dever.bytes.fromText("") } |
| response | flow | dever.http.request(client, request) |

flow readTwice(origin: Text) (first: dever.http.Response, second: dever.http.Response)
| step | kind | do |
| client | flow | dever.http.client(origin, dever.tls.system(), dever.http.defaultLimits(), dever.http.defaultPoolLimits()) |
| first | flow | load(client) |
| second | flow | load(client) |
| - | flow | dever.http.closeClient(client) |
~~~

PoolLimits 的 idle_ms 默认 10000 毫秒，由 Hyper 回收空闲连接；chunk_bytes 默认 65536 字节，read_ms 默认 60000 毫秒，两项用于流式下载。三项必须大于零。Limits.connections 限制真实 TCP 连接数，HTTP/1 在途请求不超过此值；HTTP/2 对同一来源共享连接，在途请求不超过 http2.streams，对端 SETTINGS 不会放大应用限额。request 的整次时限包含等待许可、连接、TLS、响应头和正文。超时或取消由 Hyper 取消该请求，后续请求可继续使用 client；不把未完整读取的 HTTP/1 响应连接当作可复用连接。

流式下载使用 `dever.http.open(client, request)`，取得响应头后返回 StreamResponse；status、headers 与 Response 相同，body 为 AsyncStream<dever.io.ReadEvent>。loop 按需读取 Chunk(Bytes)，每块不超过 chunk_bytes，不收集整个响应。EOF 结束流，正文失败只交付一次 Failed 并结束；业务沿用 rule 的显式错误传播，不补空正文或重试。流持有在途许可，读取结束、loop 短路/失败或显式关闭即归还；未读完的 HTTP/1 响应不会回到连接池，HTTP/2 仅取消该流。

流式上传使用 `dever.http.openStream(client, request)`；StreamRequest 的 method、target、headers 与 Request 相同，body 为 AsyncStream<dever.io.ReadEvent>。Hyper 按背压读取 Chunk，每块受 PoolLimits.chunk_bytes 约束，每次读取受 read_ms 约束；空块不重置期限。返回 StreamResponse，上传源由请求消费并关闭，响应结束或关闭时取消仍未结束的上传。完整 Request 继续直接使用 Full 正文。源失败沿打开结果或响应正文传播，业务仍须消费返回流中的失败。

open 的 timeout_ms 约束排队至响应头，之后每次拉取使用 read_ms，调用方处理数据的时间不算读取等待。流式响应不受完整正文的 body_bytes 收集限额限制，发送的 Request.body 仍受限；流只保留当前协议帧的共享切片，Hyper 的协议缓冲与接收窗口仍按 Limits 约束。连接池关闭或所属 Scope 退出后，未结束的 body 交付关闭错误；正文读完不会关闭调用方持有的 client。请求体流式发送、SSE/WebSocket 另行实现。

HttpClient 是共享资源，可从普通 flow 返回、传入子任务，不能比较、编码或成为 setting/CMD 参数。closeClient 撤销所有别名，取消在途请求并等待协议任务退出；重复关闭明确失败，最后一个别名释放时也关闭连接。资源属于创建它的任务边界，父边界退出会撤销留下的别名；需要跨任务复用时在父 flow 创建，再传给子任务。result 建立的任务隔离边界同样负责收尾：捕获整段创建、请求、关闭的 flow，不从该边界带出一个已经关闭的 client。协议故障保留原因并进入所属任务的故障记录。

HTTP 服务使用静态具名 handler，输入为 Request，具名输出必须为 response: Response。普通纯函数可直接处理请求，有外部步骤时使用 flow/rule；不要为每个请求另写异常捕获、超时包装或连接清理。

```dever
echo(request: dever.http.Request) (response: dever.http.Response) {
  response = dever.http.Response { status = 200, headers = [], body = request.body }
}

flow start(port: Int) ()
| step | kind | do |
| listener | flow | dever.net.listen("127.0.0.1", port) |
| - | flow | dever.http.serve(echo, listener, dever.http.defaultLimits()) |
```

serve(route, listener, limits) 支持 HTTP/1 和显式明文 HTTP/2；serveTls(route, listener, limits, tls) 接收 ServerTls，按 limits.http2 选择协议，HTTP/2 要求 h2 ALPN。复用 Limits：connections 限制正在服务的连接，满额后不继续 accept；http2.streams 限制每连接并发流。timeout_ms 分别约束 TLS 握手、HTTP/1 请求头、正文读取和 handler 执行；超时取消 handler 后，先等待其后代真实退出再交付响应。同步阻塞调用须使用 blocking(...)；已启动的阻塞工作仍等待真实结束，所以超时不是强制杀线程的时限。超时在可挂起点生效，长时间纯计算使用 parallel(...) 隔离。

协议边界验证一次输入与输出，内部直接使用具体 Request/Response。非法请求返回 400，正文超限 413，正文超时 408，handler 超时 504，handler 任务容量不足 503；业务失败、运行故障和无效 Response 返回空正文 500，并记录原因。业务失败日志只含名义错误身份，故障保留源位置，不把业务错误载荷发给客户端。单个请求失败不停止接收其他请求。绑定 handler 的类型、具名输出、真实效果与循环依赖由编译器检查；不能直接阻塞执行器或写标准输出，blocking/run 不能隐藏输出效果。只有会派生工作的 handler 建立请求子 Scope，配置按需要共享，不逐请求复制配置。

dever.net.closeListener(listener) 停止接入，serve 等在途响应与后代退出后返回；取消 serve 则撤销连接和在途请求并排空后代。监听器归创建者，取消 serve 不自动销毁调用方另持有的监听器。监听或连接任务提交失败沿 ServeResult.Failed 传播；连接协议错误保留日志并隔离该连接。此处是低层 HTTP 服务，不能代替自动 API 的鉴权、用户、租户与数据库合同。工作流图可展开实际 handler，并展示请求隔离与关闭分支。

流式服务使用 `serveLive(route, listener, limits, live)` 或 `serveLiveTls(route, listener, limits, live, tls)`，route 的签名为 `handler(request: Request, reply: dever.system.HttpReply) ()`。完整回复调用 respond；分块回复按 start、write、finish 执行。请求读取、协议与连接限额复用普通服务。LiveLimits 默认 chunk_bytes=65536、idle_ms=60000、heartbeat_ms=15000；单块超限明确失败，普通流空闲超时中止。路由必须完成响应，返回但没有 respond/finish 的情况不能当作正常 EOF；正文中途失败会中止正文并记录原因，不能再伪造第二份状态响应。客户端断开取消路由，正常 EOF 等待路由及其后代退出。

SSE 使用 `dever.sse.start(reply, headers)`、`dever.sse.send(reply, event)`，最后调用 `dever.http.finish(reply)`。Event 包含 event、data、可空 id 和 retry_ms；data 的 CR/LF/CRLF 按 SSE 规则分行，event/id 不允许注入换行。Content-Type 由标准库设置，调用方不能重复设置；心跳周期内无数据就发送注释帧，SSE 使用心跳而非普通流的空闲截止。

WebSocket 使用 `dever.websocket.accept(reply, limits)` 升级 Live 请求，客户端使用 connect(address, port, target, limits) 或 open(url, tls, limits)。握手、消息帧、自动 Pong 和关闭握手直接交给 tungstenite；不自建协议解析器或重试。Message 包含 Text、Binary、Ping、Pong；send 发送消息，receive 返回 Read/End，messages 提供 AsyncStream<MessageEvent>，close(socket, code, reason) 完成关闭握手。Limits 默认单消息 1048576 字节、读取 60000 毫秒、写入/握手 5000 毫秒；同向操作共享期限与顺序，部分写入取消后关闭连接。服务端升级只支持 HTTP/1.1；升级后 handler 仍归原连接管理，取消路由也关闭外部保留的 socket 别名，不能因 HTTP 协议 future 结束就提前取消仍在执行的 handler。

Id 是保留原文的不透明文本标识，使用 dever.id.fromText/toText 转换；不检查 UUID 格式、不修剪或改变大小写。拥有型往返直接移动 String，内部不重复编码或复制。Id 与 Text、Uuid 是不同类型，不能隐式混用；数据模型的名义 ID 合同随数据库能力单独实现。

需要用记录 ID 组成文本键时，直接调用 dever.id.toText(row.id)，例如记录 ID 42 得到文本 "42"。这不会把另一张表的 ID 当成本表的 ID；可空 ID 须先区分 null，不会自动转成文本 "null"。


## 任务组合

任务可以设置超时、竞争首个结果或作为一组等待：

~~~dever
flow select() (out: Int)
| step | kind | do |
| out | calc | timeout(run(query(42)), 1000, fallback) |

fallback() (out: Int) { out = 0 }

flow fastest() (out: Int)
| step | kind | do |
| out | calc | race(run(query(42)), run(query(43))) |

flow batch() ()
| step | kind | do |
| tasks | calc | group(2) |
| - | calc | run(tasks, dever.time.sleep(10)) |
| - | calc | run(tasks, dever.time.sleep(20)) |
| - | calc | wait(tasks) |
~~~

- timeout 的毫秒数必须为正，且截止时间在时钟范围内；无效值报告带源码位置的运行故障。Task 已就绪时优先交付。超时先取消并等待任务和后代退出，再调用零输入的具名 fallback；支持已绑定 handler。Task 和 fallback 的输出名称、类型和范围必须完全一致。收尾时发现已完成的业务失败仍传播，不能改为 fallback 成功。
- race 至少接收两个 Task。所有任务的具名输出合同一致；第一个就绪结果胜出，包括业务失败，同轮按实参顺序选择。先向全部输家请求取消，再等它们退出，最后交付胜者结果。输家的业务结果不替换胜者；运行故障保留，已有主错误时作为附加故障交付。
- group(limit) 创建独占任务组，limit 的有效范围为 1..65536。run(tasks, work(...)) 要求零输出任务，先按源码顺序计算纯实参，再等待空位并启动。已观察到成员失败时停止提交、取消并排空全组，再传播失败。wait(tasks) 等全部成员完成；stop(tasks) 取消并排空，保留已完成失败。Group 不能复制、逃逸或重复消费，同一 parallel 组不能重复借用或消费同一个 Group。
- result(timeout(...))、result(race(...))、result(run(tasks, ...))、result(wait(tasks)) 和 result(stop(tasks)) 按候选任务的名义失败集合检查 choice。提交失败被显式捕获后，任务组已关闭，只能 stop(tasks) 结束持有；继续提交或等待报告运行故障。
- 输入错误义务由编译器跟踪：timeout 要考虑 fallback 路径；race 只认可每个可能胜出路径都处理的输入；任务组正常 wait 才兑现成员处理承诺，stop 不兑现。捕获失败后可能有成员未执行，不能把这些输入当成已处理。fallback 自己派生任务时，返回捕获结果前也完成收尾。

完整可运行用法见 [任务组合测试样例](test/rust/native/combinations.dever)。

## 集合

| 操作 | 当前行为 |
| --- | --- |
| length(value) | List/Map 元素数、Bytes 字节数或 Text 的 Unicode 码点数 |
| contains(values, target) | 判断 List 中是否有相等元素，只读借用 |
| get(values, key) | Map 键或 List 下标查询；不存在、负下标或越界得到 null |
| append(values, item) | 返回追加后的 List |
| put(values, key, value) | 返回更新后的 Map；已有键保持位置，新键追加到末尾 |
| remove(values, key) | 返回删除后的 Map，保持其他键顺序；不存在的键不改变内容 |
| entries(values) | 按插入顺序返回 List<MapEntry<K, V>>，每项提供 key 和 value |

集合保持值语义，调用者仍使用原值时不会被修改；最后使用时可直接移动。get 的结果仅用于读取时借用元素，并将借用期关联到原集合；返回拥有的数据时才复制所需元素。可空元素查询不产生双层可空。contains、length、覆盖或删除元素不能解除未处理的错误义务。entries 转移完整集合中的错误义务；当前生成拥有的列表，最后使用的 Map 直接移动键和值。

## 三表

顺序流程可以用花括号。短循环可以直接写在赋值或另一个聚合中；需要独立调用时再具名。例如：

~~~dever
type Line { amount: Int, discounted: Bool }

flow discountTotal(orders: List<List<Line>>) (out: Int) {
  out = loop order in orders {
    sum loop item in order {
      rule item.discounted {
        true => sum item.amount
        false => skip
      }
    }
  }
}
~~~

内层 skip 只跳过当前聚合的一次更新。其他统计继续执行；空集求和为 0。内联循环返回一个结果，其类型来自输出、外层聚合或局部类型标注。布尔聚合规则有一个聚合分支和一个 skip 分支。具名规则可以按多个输入匹配，各分支必须互斥且穷尽。

短分支可以直接写在使用处。单条件写作 `rule user`，多条件按括号中的顺序匹配。条件可以是函数输入或前一步得到的局部变量；只有命中的分支才求值。各分支必须互斥且覆盖全部输入，返回相同类型，或以错误结束。

~~~dever
flow authorize(level: Int, granted: Bool) (out: Bool) {
  admin = level > 0
  out = rule (admin, granted) {
    (true, -) => true
    (false, true) => true
    (false, false) => fail(Forbidden)
  }
}
~~~

foldUntil 的 stop 结束所属聚合；如果只有这一个聚合，循环不再拉取下一项。多输出循环继续计算尚未完成的聚合。

~~~dever
rule shipping(remote: Bool, amount: Decimal) (fee: Decimal)
| remote | amount | fee |
| true   | -      | 15  |
| false  | >= 199 | 0   |
| false  | < 199  | 8   |

main() (fee: Decimal) {
  fee = shipping(false, 100)
}
~~~

rule 必须互斥且穷尽，书写顺序不决定优先级；other 匹配本列其余条件未覆盖的值。条件不调用函数，结果只执行选中行，按列顺序求值。支持具名行、choice 载荷、可空收窄和 Int/Decimal 区间；证明超预算报“未完成证明”，不生成默认分支。

check 条件 else 错误在失败时传播指定错误；成功后建立非空或范围事实。重复或恒真的检查、必然失败的检查被拒绝。重新赋值使旧事实失效。result 仅捕获已有具体 choice 能接住的业务失败；恢复必须显式 recover，运行故障不能变成默认成功。

表格形式的顺序 flow 使用固定三列，绑定只能引用输入和前面已完成步骤，每个名字只绑定一次。守卫、范围收窄、完整输出和失败义务共用普通语句的检查；生成直接 Rust 语句，没有运行时流程对象。flow 可以读取时钟、顺序等待、并发执行或传播业务错误。流程不持久化；数据库写入的原子性由事务边界决定。

~~~dever
flow quote(remote: Bool, amount: Decimal) (total: Decimal)
| step | kind | do |
| fee | rule | shipping(remote, amount) |
| total | calc | amount + fee |
~~~

kind 与最外层实际调用一致；result 使用被捕获调用的种类。kind 写 - 时 fmt 按同一检查结果填入，未知目标报错，不猜 calc。静态 handler 参数调用统一写 calc，实际实例仍核对具体目标，图中分别展开绑定。check 行绑定写 -；其他 - 行仅能舍弃不需要的普通成功值，业务失败照常传播，捕获后未处理的错误不能悄悄丢弃；纯且不会失败的非零值不能当动作。flow 定义只允许 app、adapter 或编译器加载的 Test。

静态 handler 只用于输入参数。传入具名函数、规则、flow、loop 或已有 handler 参数；同一绑定复用一次特化，生成直接调用，不传运行时函数对象。不能保存、赋值、比较或返回 handler，也不能作为 CMD 输入。输入类型须一致，回调接受的范围不能更窄；具名输出及类型须一致，输出保证不能更弱。尚未调用的模板同样检查类型与错误义务；实际绑定再次核对具体失败集合。更强的回调输出保证可以消去该实例中已证明成立的守卫分支，条件内的调用和失败仍须执行；源码本来就恒真的检查仍被拒绝。

~~~dever
lengthOf(value: Text) (size: Int) {
  size = length(value)
}

measure(value: Text, operation: handler(value: Text) (size: Int)) (size: Int) {
  size = operation(value)
}

main() (size: Int) {
  size = measure("你好", lengthOf)
}
~~~

rule 中 handler 对应的输入列只能写 -；静态绑定不参与运行时选行。handler 调用仍受角色、直接/间接递归和错误传播约束。inspect 显示源码名及具体绑定，按该绑定展开流程；未绑定模板只提供声明导航，不生成执行图。

## 项目与命令

普通调用、rule、flow 和 loop 共用类型、失败、角色和依赖检查，禁止直接或间接递归及领域环。项目源码在 `module/<组件>/<领域>/`。新代码按职责放入 flow/、rule/、loop/、data/、api/；外部能力放入 port/、adapter/。领域主文件以领域命名，例如 `data/article.dv` 是 article 的主表，`data/category.dv` 是其中的 category 主题。flow、rule、loop 子目录共用 app 命名空间，文件名不增加调用层级。跨领域调用目标领域的 App；`domain` 用于本领域内部的纯规则。`public` 和 `authenticated` 只用于 HTTP 访问要求，不修饰普通函数。主题文件不额外增加调用层级。

CMD 使用 cmd 名称 = app.操作，输入是一个 JSON 对象，按声明的字段、类型和范围在入口校验。Decimal 用字符串传输；未知、重复或缺失必填字段失败。缺少可空字段得到 null，不能用默认值掩盖解码错误。

启用物理租户后，调用链使用租户数据模型或提交 Job 的 CMD 须在命令名前显式传入正整数内部租户 ID：

~~~sh
dever run . -- --tenant 12 inventory.item.recount '{}'
./app --config config/setting.json --tenant 12 inventory.item.recount '{}'
~~~

事务开始前核对租户已准备，以及权限目录中涉及的组件已启用。CMD 不建立 HTTP 用户身份；提交的 System Job 继承该租户。只使用 global 数据模型的命令与单库部署沿用原用法。

生成程序使用具体 Rust 类型、直接调用及必要的 Result，所有权在生成前确定。只读借用、最后使用移动，需要保留原值时才复制。运行故障包含 Dever 来源，CMD 隔离故障并释放栈资源。

使用 `dever --help` 查看命令和参数。`build` 默认使用 release，`run` 和 `test` 默认使用 dev；用 `--profile dev|release` 显式选择。HTTP、数据模型、Job、外部依赖及上传能力的合同见对应章节。

## 循环

顺序 loop 当前接入 List、Bytes、惰性 range(start, end) 和同步 walk(seed, next)，支持 list、group、index、sum、count、first、min、max、any、all、do。来源只求值一次，各元素按表中行序处理，每个具名输出恰好一行；行序可以与输出声明顺序不同。空来源的 list/sum/count/first/min/max/any/all 分别返回空列表、0、0、null、null、null、false、true。first/any/all 只停止本行，全部行完成才停止拉取。Int 和 Decimal 按元素顺序检查累加溢出，Float 保持顺序累加；min/max 当前接受 Int、Decimal、Text、Bool 的全序。

~~~dever
loop summarize(values: List<Int>) (positive: List<Int>, total: Int, first: Int?)
| each value in values | value | result |
| positive | > 0 | list value |
| total | - | sum value |
| first | > 0 | first value |
~~~

过滤列从左到右判断；不匹配只跳过本行，已短路的行不再执行过滤或结果。条件使用 rule 的标量、区间、可空和 choice 匹配，逗号表示同格候选；不支持 other。- 不求值相应列头。列头只能引用元素和输入，不能传播业务失败；运行故障仍正常报告，不能静默跳过。列头直接引用元素或参数时，匹配得到的范围、非空、布尔和 choice 事实供本行结果使用，不泄漏给其他行；不需要再写一遍 check。choice 条件可绑定载荷，同格候选必须绑定相同名字和类型，字段范围取共同保证；绑定只在本行可用。直接按元素 choice 分支过滤时，失败分析逐分支核对所有错误都已返回或传播；如果额外的条件或提前退出会跳过某个错误，编译器不认为该错误已处理。

do 仅在 app/adapter 中调用实际动作，失败直接传播；具名输出为成功完成次数，零输出 loop 使用唯一的 - 行，不生成无用计数。过滤不能掩盖来源中的未处理错误，提前返回不表示已处理剩余元素。生成直接迭代器与累加器，普通只读遍历借用输入，range 不建立中间列表；流程图保留过滤分支、逐行短路、回边和失败出口。挂起 walk 与挂起结果调用使用同一直接异步循环；AsyncStream 只能消费一次，循环结束时自动关闭；同步 Stream 遵循相同的关闭规则。

有界并发在来源后写 parallel，容量是已证明为 1–65536 的纯 Int 表达式，可来自输入或 setting。当前只允许 list/do 行，不允许 sort/take 或其他聚合。同一元素内按行序执行；list 按输入顺序交付，外部副作用不承诺顺序。来源先求值、容量后求值，各一次；在途工作和等待按序交付的结果共用容量限制，慢的前项不会造成无界缓存。首次观察失败即停止拉取和提交，取消其余工作；已启动任务与工作线程沿所属捕获/入口边界排空。捕获失败不能解除被取消成员的输入错误义务。

~~~dever
loop process(values: List<Int>, limit: Int >= 1 and <= 65536) (out: List<Int>)
| each value in values parallel limit | result |
| out | list app.processOne(value) |
~~~

processOne 是项目中已有的处理调用。并发 loop 属于 app/adapter，可以使用 List、Bytes、range、同步或挂起 walk、AsyncStream；walk 的 next 仍串行，同一次挂起拉取不会因其他成员完成而重新执行。同步 Stream 及未隔离的文件操作不能跨挂起边界，应在同步 blocking 调用内完成读取。CPU 密集工作仍用 parallel(call)，不把这里的 I/O 并发当作线程并行。

fold 的初值按输出类型检查，空列表和 null 可直接写。来源先求值，然后按行序初始化状态或 take，全部初始化完成才拉取元素；空来源仍返回初值。累积变量只在本行更新调用中可见，不遮蔽输入、元素、输出或过滤载荷。每轮按输出合同检查范围，不把初值的字面量范围当成所有轮次的保证。

~~~dever
add(value: Int, previous: Int) (out: Int) {
  out = previous + value
}

addUntil(value: Int, previous: Int, limit: Int) (acc: Int, stop: Bool) {
  acc = previous + value
  stop = acc >= limit
}

loop totals(values: List<Int>, limit: Int) (total: Int, bounded: Int)
| each value in values | result |
| total | fold(acc = 0, add(value, acc)) |
| bounded | foldUntil(acc = 0, addUntil(value, acc, limit)) |
~~~

更新必须是具名函数或静态 handler 调用。fold 返回状态类型的单输出；foldUntil 返回 (acc: S, stop: Bool)，先采用新状态，再停止本行，其他行继续。允许过滤，不允许 sort/take。更新按需要引用元素、累积变量和输入，无须传入未使用的参数。错误检查覆盖任意轮次及字段间的传递，不能用新状态吞掉此前未处理的错误；原初值的别名关系保留，更新新产生的错误独立追踪。状态生成直接局部变量，最后使用时移动，不建立运行时回调或累积对象。

walk(seed, next) 的 next 接收一个状态 S，返回 Walk<T,S>。Next(item, next_state) 先保存新状态再处理当前元素，Done 正常结束；允许静态 handler，仍检查角色、递归及状态类型。来源先初始化，各行随后初始化，只有仍有行未完成才调用 next。take=0 不推进来源；短路不能丢掉已产生元素或保留状态里的未处理错误，尚未产生的未来元素不增加错误义务。状态直接移动；语言不隐式建立队列或替业务去重。

~~~dever
rule next(state: Int) (out: Walk<Int, Int>)
| state | out |
| < 3 | Next(state, state + 1) |
| >= 3 | Done |

loop collect(seed: Int) (out: List<Int>)
| each value in walk(seed, next) | result |
| out | list value |
~~~

## Bytes

Bytes 是不可变字节序列，使用 bytes::Bytes 共享存储。dever.bytes 提供 fromText、toText、fromInts、length、at、slice、concat。fromText 在最后使用时接管文本缓冲区；slice 使用半开区间，结果共享原内容，负数、倒置和越界通过 BufferResult.Failed 传播。at 越界返回 null；fromInts 只接受 0–255；toText 拒绝非法 UTF-8，通过 DecodeResult.Failed 传播。需要恢复时使用 result 和显式 choice，内部不重复验证。Bytes 不直接跨 JSON/CMD 边界，应按实际协议显式转换。

~~~dever
readPrefix(text: Text) (prefix: Text) {
  data = dever.bytes.fromText(text)
  prefix = dever.bytes.toText(dever.bytes.slice(data, 0, 3))
}

loop checksum(data: Bytes) (total: Int)
| each byte in data | result |
| total | sum byte |
~~~

Bytes 循环直接借用内容，元素为已保证 0–255 的 Int，不构造 List<Int>。只读 Rust 适配接受 &[u8]；生成函数保留 &Bytes 共享句柄引用，使切片和跨轮次捕获始终能共享存储，不因中间切片视图丢失所有者而复制整份内容。标准库按实际引用加载，与项目共用类型、调用、失败、handler 及源码导航；fmt 和 links 不修改随包库。

## JSON

Json 是已验证的不透明原文。dever.json.fromText 校验一次语法、重复键和资源预算，最后使用时接管文本；toText 移回原文，保留空白、字段顺序和 1e9999 等数字写法。重复键按解码后的名字判断。propertyValue 返回字段的 Json?，不存在为 null；setProperty 保持字段顺序，替换原字段或在末尾追加。asText/asInteger 检查目标标量；string/integer/boolean/nullValue、array 和 object 用于构造 Json。普通 Json 限制为 64 层容器、65,536 个值、16 MiB，组合时合并已有结构统计，不重复验证已保证的字段。

读取已验证的 Json 时，kind(value) 返回 dever.json.Kind（Null、Boolean、Number、String、Array、Object），忽略前导空白；无需比较原文或构造 Document。dever.json.elementValue(value, index) 按零起始下标返回 Json?，非数组、负下标和越界返回 Dever 的 null；数组中的 JSON null 是存在的 Json 值。返回的子值保留原文，包括大指数和容器内部空白。

encode 直接接收可跨 wire 的类型；decode 从输出位置或局部类型标注取得目标类型。两者复用 CMD 的具名字段与范围 codec，不要求项目额外声明 DTO 或转换函数。Decimal 仍用字符串；private、带载荷 choice、错误值和 Bytes 不可直接跨 wire。非有限 Float 编码明确失败。类型化 decode 使用 Json 已建立的语法和预算保证，只检查目标 type；嵌套 Json 保留原文，不经过浮点转换。

~~~dever
type Payload {
  label: Text
  quantity: Int >= 1
}

flow readPayload(text: Text) (payload: Payload)
| step | kind | do |
| value | calc | dever.json.fromText(text) |
| payload | calc | dever.json.decode(value) |

writePayload(payload: Payload) (text: Text) {
  text = dever.json.toText(dever.json.encode(payload))
}
~~~

错误默认传播，需要处理时用 result 接收原名义错误。fromText/encode/decode/setProperty 及构造操作使用 dever.json.JsonResult.Failed，字段访问使用 PropertyResult.Failed，标量读取使用 TextResult.Failed 或 IntResult.Failed。捕获 typed decode 时，成功分支声明目标类型，错误分支载荷声明 dever.json.JsonResult；不能舍弃捕获结果。result 只捕获目标操作，实参计算失败仍向外传播。

已有 Json 值需要遍历节点时用 dever.json.document(value)，无需先转文本。只判断空对象用 dever.json.isEmptyObject(value)：忽略 JSON 空白，仅空对象为真；数组、标量和非空对象均为假。

dever.json.parse/stringify 提供显式的 dever.json.value.Document 与 Value 节点，文档最多 256 层，值数和字节上限同上。数字节点保存原文，children/members 引用必须指向父节点之前的节点；stringify 检查全部节点及共享子图实际展开预算，未被根引用的非法节点也会拒绝。node 返回指定节点，property/element 直接借用节点查询，不复制整张对象或数组；非法编号、类型不匹配和缺项返回 null。解析失败通过 ParseResult.Failed(position, message) 报 Unicode 码点位置，写出失败通过 WriteResult.Failed(node, message) 报节点编号。

CMD 输入包含 Json 时，由整次入口统一校验动态子树、重复字段和全局预算；生成字段只接收已验证的原文。输出将 Json 原文直接写入同一响应缓冲区，仍计入整个响应的资源预算。

## 循环的分组、排序与截取

group 按键收集来源元素，输出为 Map<K,List<T>>，T 与来源元素类型一致。键沿用 Map 的类型约束，按首次出现顺序排列，组内保持输入顺序；空来源返回空 Map。每个参与元素先计算一次键，再移入本组；多个输出仍需使用同一元素时才复制。允许过滤，不允许 sort/take；键计算失败直接传播。

~~~dever
loop byLength(names: List<Text>) (out: Map<Int, List<Text>>)
| each name in names | result |
| out | group length(name) |
~~~

index 输出 Map<K,T>，保留首次出现的键顺序，空来源为空 Map；过滤、键类型和元素持有方式与 group 相同。重复键直接传播内建 choice 的 dever.collection.Error.DuplicateKey，不覆盖旧值。检查器自动推断这一失败效果；需要接收时，result 的错误分支载荷明确写 dever.collection.Error，仍按现有 rule、fail 和 recover 合同处理。错误类型不能由项目重定义，也不伪造用户源码位置。流程图显示重复失败与首次插入两个出口。

list 行可以使用 sort、take 列，顺序固定为过滤列、sort、take、result；不使用的格写 -。排序键写成 [表达式.asc, 表达式.desc]，当前支持 Int、Decimal、Text、Bool、DateTime、Date、Time、Duration，不接受可空值和 Float。每个参与元素先按顺序计算所有键，再计算结果；使用 Rust 标准库稳定排序，同键保留来源顺序，随后才截取 take。没有 sort 时，take 取满就停止本行；有 sort 时必须消费完来源，不能用提前截取隐藏后续失败。

~~~dever
loop largest(values: List<Int>, limit: Int >= 0) (out: List<Int>)
| each value in values | value | sort | take | result |
| out | >= 0 | [value.desc] | limit | list value |
~~~

take 必须证明为非负 Int，只能引用循环输入与常量，在来源求值后、开始消费前按行序计算一次。take=0 不执行本行过滤、键和结果；仍执行来源及初始化。静态 take=0 不会为不可执行的结果复制输入。无过滤的 list 使用迭代器已知容量，避免反复扩容；过滤行不会按整份来源预分配。排序键与结果按需持有，字符串最后使用时移动，排序不复制其内容。


## Port 与 Adapter

Port 只声明输入、输出及允许传播的错误，不写转发函数。Adapter 使用同名 port 操作实现；没有错误的合同省略 fails。支持单个或多个 Dever 实现，也支持 external command 和 external exec Worker；选择与私有配置使用同一套规则。

以 demo.service 领域为例，`port/service.dv` 声明接口：

~~~dever
read() (out: Text)
~~~

`adapter/service.dv`：

~~~dever
setting {
  prefix: Text
}

port.read() (out: Text) {
  out = setting.prefix
}
~~~

`flow/service.dv`：

~~~dever
flow load() (out: Text)
| step | kind | do |
| out | port | port.read() |
~~~

配置只写这个 Adapter 实际声明的字段：

~~~json
{"adapter":{"demo.service":{"setting":{"prefix":"内容"}}}}
~~~

Adapter 的 setting 是私有记录，不能在 app 读取，也不从 module 配置补字段。字段可使用领域 setting 已支持的具体类型、范围和 Secret，启动时一次解码，缺少、重复、未知或越界字段均失败。内部读取直接借用已经验证的值。

Port 与实现的输入输出名称、类型、范围和 private 合同必须一致；实际传播的失败，包括间接调用的失败，必须包含在 Port 声明的 fails choice 中。实现不重复声明 fails。普通函数仍只能纯计算；有顺序效果时写 flow port.read，条件和遍历可用 rule/loop 实现。每个 Adapter 都必须完整实现本领域 Port，每个操作在同一实现内只写一次。App 只能经 Port 调用；所有候选的签名、实际效果、错误义务和循环依赖都要通过检查。单实现直接调用，不生成转发函数。多实现使用具体枚举选择，不建立动态注册表，调用图显示选择节点和所有候选。


多实现分别放在 adapter/<实现名>.dv，各文件拥有独立的私有类型、setting 和辅助函数。例如 adapter/local.dv 与 adapter/remote.dv 均实现上面的 port.read；业务 App 不变。配置在进程启动时选择，修改后重新启动同一二进制即可，不需要重新编译：

~~~json
{"adapter":{"demo.service":{"use":"local","setting":{"prefix":"本地内容"}}}}
~~~

只按选中的实现解码 setting；另一个实现可以声明完全不同的私有字段。缺少 use、未知选择、重复键、额外字段或选中配置不合法均拒绝启动，不自动换实现。无私有 setting 的实现只写 use。单实现自动绑定，仍使用前面的无 use 配置。与领域同名的 adapter/service.dv 在此例中的实现名为 default，不能与 adapter/default.dv 同时声明。不同实现不能直接调用彼此的辅助函数。

选择时一次借出具体配置，辅助函数直接使用；跨任务共享不可变配置。每条分支调用一次实现，多个输出不会重复执行；失败沿原路径传播，不尝试其他候选。check/inspect/build 不解码 Adapter 的运行参数，也不根据构建机配置删掉其他候选。

## 数据模型、存储与事务

持久化记录可以声明表的展示名，例如 type Article name "文章"。表级展示名不改变物理表名、接口路径或权限。dever api . --json 按类型返回 fields（公开字段元信息）及可选的 name（表的展示名）。字段的物理列名、展示名称和说明分别声明。例如：

~~~dever
type Status {
  Draft name "草稿"
  Published name "已发布"
}

type Article {
  title: Text(1, 120) name "标题" description "显示在列表和详情页。"
  status: Status default Draft name "状态"
}
~~~

同一数据库绑定中的数据模型不能生成相同的物理表名；冲突时，dever check 指出两个模型的位置。

两个展示属性均可省略。普通代码注释不会变成字段说明。`dever api . --json` 输出按数据类型和公开字段组织的元信息；枚举选项保留声明值，翻译名称不改变传输值。普通 `dever api .` 的接口基线不含这些文案。PostgreSQL 在迁移时把名称和说明以换行连接后写入列注释；删除文案会清除注释。修改文案不重命名列，不改变已有行。SQLite 没有列注释，构建元信息仍然可用。

在 article 领域，data/article.dv 中的记录 Article自动增加 id 和 created_at。data/revision.dv 对应 Revision，主题拥有独立 ID。不同数据模型 ID、Int 和通用 Id 不能互换；外部输入只接受正整数，内部不重复校验。不得覆盖生成字段和 data.Page/data.Cursor 类型。Page 包含 items、page、size、total、pages；Cursor 包含 items、next、has_more。

数据模型支持 Bool、Int、Float、Text、Bytes、Decimal、Json、Uuid、Id、日期时间、名义数据模型 ID、无载荷非错误 choice 及其可空类型。Text/Bytes(min,max) 约束长度；Decimal 必须指定 Decimal(precision,scale)，precision 为 1–34，scale 不超过 precision。存储不舍入、不转 Float；超出精度或小数位明确失败。SQLite 使用已有精确排序编码，PostgreSQL 使用 NUMERIC。Json 保留原文，存储读取边界验证其语法与预算。

~~~dever
type Status { Draft, Published }

type Article {
  title: Text(1, 120) unique
  status: Status default Draft index
  content: Json?
  price: Decimal(12, 2)?
  token: Uuid generated unique
}
~~~

字段修饰支持 default、index、unique、generated、private、from、raw、lower、upper。default 只用于创建时缺省的字段，未提供的可空字段为 null。Text 默认 trim，raw 保留原文，lower/upper 在 trim 后改变大小写，三者不能混用。写入时按字段规范化，再校验长度与范围。普通 data 查询的 ==、!=、in 以及 ifSet 中的等值比较，按目标文本字段的同一规则处理查询值；null 保持 null，不对普通查询值套用写入长度约束。范围和子串匹配使用原始参数，读取结果不再清洗。generated 仅允许无 default 的非空 Uuid，由库生成 UUIDv7，创建和更新不能覆盖。无效字段类型、重复修饰、不合类型的默认值以及超出长度/数值范围的默认值在编译期报错；Decimal 存储精度在实际写入时核验。

操作只允许所属领域的 App 调用，完整路径不能绕过：

~~~dever
flow create(title: Text) (out: data.Article)
| step | kind | do |
| out | data | data.create({title = title}) |

flow find(keyword: Text, page: Int) (out: data.Page)
| step | kind | do |
| out | data | data.page(title.contains(keyword), order = [created_at.desc, id.desc], page = page, size = 20) |

transaction flow publish(article_id: data.id) ()
| step | kind | do |
| - | data | data.update(article_id, {status = Published}) |
~~~

create/get/update(id, fields)/upsert 返回具体记录，get 和按 ID update 未命中返回 NotFound。按条件取必需记录用 data.get(条件)：与 first 一样默认按 id.desc 取第一条，也可指定 order；无匹配时报数据库 NotFound，其他数据库错误原样传播。first 返回可空记录。update({where}, fields)、delete、count、createMany 返回数量，exists 返回 Bool。条件写必须显式 where；查询支持字段比较、null，以及用 and、or、not (...) 组合条件。可空等值比较包含 null 等于 null 的语义。

- ifSet(field == value) 用于可选筛选：参数为 null 时忽略该条件，否则执行字段比较。支持六种比较符以及 ifSet(field.contains(value))。省略发生在 and、or、not 运算之前；整组条件都被省略时，读取不按该组筛选。条件更新和删除若没有剩余条件，则报 InvalidData，不写入任何记录。
- in(field, [a, b]) 匹配 1–100 项直接列表中的任一值。非空 Int、模型 ID、Text 字段也可使用同类型运行时列表（至多 100 项）；空列表不匹配记录。
- between(field, lower, upper) 匹配包含两端的范围。
- startsWith(field, prefix)、endsWith(field, suffix) 用于 Text 和 Text? 字段，field.contains(value) 用于非空 Text 字段。匹配区分大小写，%、_ 是普通字符。用 field == null 匹配空值。

list 返回 List，只取记录、不查总数。limit 默认为 20，必须在 1 到 max_page_size 之间。page 返回分页记录（items、page、size、total、pages）。两者都以第一个位置参数表示筛选条件，多个条件使用 and、or 和括号分组；单字段排序写 order = id.desc，多字段写 order = [price.asc, id.asc]。limit 不能与分页参数混用。

page 默认 page=1、size=20、id.desc；page/size 必须为正，size 不超过配置 max_page_size，偏移溢出报错。分页读取精确总数和当前页，越过末页返回空 items，仍保留 total。只需要某一页的记录时，直接写 `data.page(...).items`，编译器省略总数查询；页码、大小、排序和关联加载规则不变。PostgreSQL 无筛选的总数由数据库触发器随插入和删除在同一事务内维护；有筛选或 PostgreSQL 行级权限生效时按可见记录计数。所有用户值参数绑定，不拼入 SQL。

cursor 接受可选位置条件及 order、after、size，默认 after=null、size=20、id.desc。order 只允许非空字段，不能重复；未包含 id 时追加 id.desc，保证相同业务排序键下仍能稳定翻页。一次查询最多取 size+1 条判断 has_more，不执行 count 或 OFFSET；还有下一页时 next 是本页末记录，否则为 null。把 next 直接作为下一次 after，即使该记录后来被删除，也能按其排序值继续。并发修改排序字段可能改变结果位置，游标不承诺跨请求快照。

~~~dever
flow nextPage(after: data.Article?, size: Int) (out: data.Cursor)
| step | kind | do |
| out | data | data.cursor(order = created_at.desc, after = after, size = size) |
~~~

createMany 接受直接的字段块列表，一条 INSERT 完成整个批量，任意一行约束失败时该语句整体失败；空批量返回 0。upsert 接受唯一键、创建字段、更新字段三个块，由一条 ON CONFLICT 完成；支持字段 unique 及完整复合 unique 键；字段块顺序不要求与索引一致，任一键值为 null 时拒绝。空更新块保留原记录并返回它，不重建 id/created_at/生成 UUID。

~~~dever
flow seed() (changed: Int)
| step | kind | do |
| changed | data | data.createMany([{title = "第一篇"}, {title = "第二篇"}]) |

flow ensure(title: Text) (out: data.Article)
| step | kind | do |
| out | data | data.upsert({title = title}, {}, {}) |
~~~

失败默认传播；result(data.get(...)) 等直接捕获本次操作的名义 dever.database.Error，仍须显式处理失败。没有使用的普通成功结果可写 -，无需制造变量。实参求值失败不属于被捕获的操作。

数据库使用 config/setting.json 的 database.default；数据模型文件可以用 database archive 选择命名配置。同一二进制按配置选择 SQLite 或 PostgreSQL；SQLite 路径相对应用根，PostgreSQL 沿用 url/tls 配置。命名绑定编译成具体字段引用，不在业务中查字典或重复解析配置。

~~~json
{"database":{"create":true,"default":{"type":"sqlite","path":"data/main.db","max_connections":4,"max_page_size":100},"archive":{"type":"sqlite","path":"data/archive.db"}}}
~~~

SQLite 可用 cache_size_kib 配置每个连接的原生页缓存预算（正整数 KiB，不超过 2147483647）；不设置时沿用 SQLite 默认值。物理租户库继承此预算，租户数与连接数都会影响总缓存成本。它对应 SQLite 的 PRAGMA cache_size 建议上限，不是整个进程的内存硬限制；PostgreSQL 不接受此配置。

应用目录和 data 目录由项目准备。database.create 为 true 时，生成程序在 api、all、worker 启动前按数据模型建表、迁移，再接收请求或领取 Job；失败直接退出。仅托管组件前端的服务也适用。关闭或省略时只校验结构，缺库或结构漂移会失败。显式 --config <文件> migrate 不受开关影响；普通 CMD 不执行迁移。

服务声明的数据模型即使尚未被入口调用，也按启动配置准备结构。每个命名库只准备其绑定数据模型的表，create 是保留配置名。global type 标记控制数据并参与 verify 的只读限制；启用 tenant 后仍使用控制库，物理租户库继续用 tenant migrate 显式准备。

transaction flow 只允许定义在 app，真实生成 Context.enter/finish，嵌套复用外层。内层事务失败即使被捕获，外层仍不能提交；跨物理库事务拒绝。业务失败和清理失败同时出现时保留业务原错，并将清理故障交入口记录。普通写 CMD 自动建立整体事务；外部 I/O 的流程必须使用 long cmd，写库放在显式 transaction flow 中，已提交阶段不因后续失败撤销。纯读 CMD 不建立整体事务。

事务允许计算、读时钟和所属数据库所需挂起，禁止等待、外部 I/O、并发访问同一连接、派生任务与密码计算；约束沿真实调用图传播。没有数据库操作的表不打开连接。任务、HTTP 低层 handler 及并发读取使用独立 Context，共享入口创建的池。

数据模型流使用 AsyncStream。loop 结束或提前停止时自动关闭流，释放占用的数据库连接。使用 with 可以显式加载一层关系。

## 声明式 REST

同领域 API 文件写 rest data，或选择具名数据模型：rest data.article。自动生成列表、详情、创建、替换和删除；使用受保护 HTTP、实时入口权限和整体写事务，业务无需补写五个 App 函数。

~~~dever
type Article {
  private owner user_id: data.user.id = dever.auth.userId()
  title: Text(1,80) index create = text.trim(input) replace = text.trim(input) search = text.trim(input)
  body: Json?
  score: Int >= 0 default 7
}
~~~

集合路径支持 GET/POST，/{id} 支持 GET/PUT/DELETE。路径非法或对象不可见返回 404，不支持的方法返回 405 和 Allow。列表使用 page/size；一个公开非空标量字段可声明 search，必须有 index/unique，查询参数用该字段名。缺省不执行搜索转换；提供时转换后的值与 owner 条件一起进入参数化 SQL，列表和计数使用同一过滤。

owner 必须是 global 用户或租户数据模型的非空名义 ID，直接读取 dever.auth.userId() 或 tenantId()。创建时从可信身份注入，其他操作把归属条件放进实际 SQL；角色 Owner 也不能绕过。跨物理库的身份引用不创建外键。自定义 App/SQL 仍由业务所有者集中实现对象授权，不自动继承 REST 过滤。

create/replace/search 使用普通表达式检查器，只允许值运算、同领域纯 Domain 函数、标准值函数、可信身份及请求元数据读取；禁止有外部效果的转换和 App 包装。只有读取 input 的公开可写字段进入请求；generated、owner 和 private 字段不能由客户端覆盖。private 字段只声明 create 时，替换保留旧值。响应只包含公开字段，无需新增 DTO/View。默认值只用于缺省输入，显式 null 仍服从字段可空合同。

## 接口合同快照

dever api <项目> [--output <新文件>] 生成 dever-api 6 合同，记录 App/Port 签名、静态 handler、可见类型、实际错误与效果、CMD/HTTP/REST/Job 入口和存储绑定。使用稳定名称，不记录源码绝对路径、内部类型编号或函数体。已有输出文件不会覆盖。

项目根存在 dever.api 时，check/run/build/test 核对该文件；变更报告删增差异并停止。审查新快照后显式替换基准。api 命令可以在基准过期时导出候选，不会自动接受变更。测试先检查生产合同，再加载用例和替换 fake，不把测试声明写入生产快照。

## Provider verify 的编译约束

dever.auth.Claims 包含 subject、session、tenant: Text? 和 site。仅有一个 Claims 输入的 App 函数是 verify 候选，输出必须是本领域 App 的身份记录，恰有 id: Text、user_id: 某个数据模型 ID?、tenant_id: 某个数据模型 ID?，无 private 字段或数值范围。

整个调用链只允许值计算、读时钟及 global 数据模型读取，不能藏入写库、等待、外部 I/O、任务、请求身份或租户数据模型读取。Claims 是待验证数据，候选函数返回的记录也不自动建立可信上下文。Provider/HTTP 绑定和默认入口执行实时权限检查，HTTP/Job 的可信租户自动传播。

业务通过 `dever.auth.id()`、`session()`、`userId()`、`tenantId()` 读取已经验证的身份，不接收客户端提供的身份记录。`id/session` 返回 Text；两个 ID 的结果必须声明为对应的可空数据模型 ID：

```dever
flow currentUser() (user_id: data.user.id?)
| step | kind | do |
| user_id | calc | dever.auth.userId() |
```

名义 ID 与所选 Provider 的 verify 输出在配置绑定时核对，类型不匹配不能启动。身份按调用效果传递，子任务沿用当前入口身份；用户 Job 执行前重新 verify 和授权。public、CMD、定时 System Job、verify 和低层 HTTP handler 不能读取用户身份。

角色调用沿用简短接口：`permissions()`、`currentPermissions()` 返回 `List<dever.auth.Permission>`；`roles()`、`userRoles(user_id)` 返回 `List<dever.auth.Role>`，`role(id)` 返回可空 Role。`isOwner(user_id)` / `hasProtectedRoles(user_id)` 检查实际受保护角色，没有特殊用户编号。

`saveRole(id, name, all_permissions, permission_keys)`、`grantRole(user_id, role_id)`、`revokeRole(user_id, role_id)`、`disableRole(role_id)`、`deleteRole(role_id)` 直接使用实时角色库，并与业务共用事务。授权变更只允许普通受保护写入口，编译器沿调用图拒绝 public、authenticated、GET、long、CMD 和 Job 绕过；读取授权仅要求可信身份。Owner 只能经显式管理命令初始化，普通角色接口不能覆盖、禁用或删除它。

租户资源使用 `registerCapability(id: Uuid)` 和 `removeCapability(id: Uuid)`。命名空间来自真实 HTTP 入口的组件、领域和可信站点，跨领域 helper 也不能更换它；注册返回 `capability:组件.领域.站点.UUID`。撤销同时清理角色授权，重新注册不恢复旧 grants。注册仍受普通受保护写入口及事务约束，不代替业务自身的对象授权。


会话签发使用 `dever.auth.issue(subject, session, tenant)` 返回 Secret，`issueCookie(subject, session, tenant)` 暂存本站点 Cookie，`clearCookie()` 暂存清除响应。这些调用仅用于 HTTP 写入口，不能从 CMD、Job、verify 或低层 HTTP handler 使用；按实际效果传递到子流程与任务。

Provider、站点及 Cookie 配置在启动时绑定。匿名 Cookie 写入口核对配置 Origin/Host；认证 Cookie 请求沿既有入口检查一次。业务或事务失败不会发送暂存的 Cookie；成功提交后才附加响应头。签发不会替业务认证密码、创建会话或检查成员关系；清 Cookie 也不会撤销已有令牌，退出流程仍须删除或停用业务会话，后续 verify 拒绝它。密码验证使用显式 blocking，数据库写入放在 transaction flow，不把阻塞密码运算放进事务。

复合索引、外键与初始化沿用数据模型内声明：

```dever
type Article {
  author_id: demo.user.data.id
  code: Text lower
  heading: Text(1, 120) from title
  amount: Decimal(8, 2) >= 0 default 0.00
}

unique(author_id, code)
index(heading, created_at)

seed {
  { author_id = 1, code = "welcome", heading = "欢迎" }
}

migrate remove_legacy {
  drop legacy_body
}
```

索引按实际查询计划声明。SQLite 的整数主键与记录共用 B 树；宽记录表频繁执行精确分页总数时，可用 index(id) 提供较小的计数索引，由数据库选择覆盖扫描。索引会增加写入和存储成本，应连同真实读写负载验证。

数据模型 ID 字段自动生成数据库外键；非空与可空引用均由数据库核验，不先查记录存在再写入。外键必须属于同一数据库绑定和相同 global/tenant 存储，跨表按依赖建表，自引用允许，跨表引用环在编译期拒绝。只保存另一物理库中 global 记录的 ID 时显式标记 external，例如 account_id: manage.tenant.data.account.id external。它保留目标表的 ID 类型，不创建跨库外键或可加载关系；成员资格等由业务在操作边界核验。同库存储不能用 external 取消外键。外键索引自动生成，已有唯一约束或同列开头的复合索引时不重复建立。

from title 只声明旧列来源，不是运行时字段别名。显式 migrate 和启用 database.create 的服务启动使用同一套结构变更规则。新增字段由声明的 default、可空或 generated 合同处理；必填字段没有可用值时，迁移失败。迁移保留原记录、ID 和创建时间，按新约束验证旧数据，失败回滚。Text 长度按 Unicode 码点计数，内含 NUL 不截断；Decimal 缩窄约束不经过 Float，也不舍入业务值。

seed 接受静态字段块，每行必须提供至少一个完整、非空唯一键。按规范化后的键只插入缺失记录，重新迁移或修改 seed 不覆盖已有值；不能指定 id/created_at 或 generated 字段。外键依赖的表和 seed 先就绪，真实约束仍由数据库执行。

删列必须在同一数据模型文件声明具名 migrate ... { drop ... }；不能删除 id、created_at 或仍在 type 中的字段。已应用迁移的名称、内容、顺序不能修改或删除。before/after 接受双方言静态 SQL 和字面量参数：

~~~dever
migrate revise_titles {
  before {
    sqlite = "UPDATE demo_article SET title = title || ?1"
    postgres = "UPDATE demo_article SET title = title || $1"
    parameters = ["（修订）"]
  }
  drop legacy_code
  after {
    sqlite = "UPDATE demo_article SET summary = title"
    postgres = "UPDATE demo_article SET summary = title"
    parameters = []
  }
}
~~~

before 在结构变化前执行，after 在结构变化后执行；每个阶段保留声明顺序。新建数据库直接建立目标结构并记录历史，不重放面向旧结构的数据变换。已有库的数据、结构和历史共用迁移事务，任一步失败全部回滚。每个块必须显式给出 sqlite、postgres、parameters；只接受一条 INSERT/UPDATE/DELETE，参数使用连续完整的 ?1…/$1… 编号，禁止访问内部表。参数支持 Bool、Int、Text、null 和指数形式 Float；文本及参数都进入不可改写的历史签名。SQL 语法和遍历复用 sqlparser。


PostgreSQL 的 `data.notifyChange(key)` 随当前事务提交通知，回滚不改变版本。`data.waitChange(key, cursor)` 只返回版本，调用方仍须检查权限并重新读取数据。首次传 null 立即取得当前版本；版本未变时最多等待 15 秒。版本属于物理库、模型和 key，可在另一实例续读。等待期间不持有查询连接，不在事务中使用。

## 数据模型具名 SQL

在数据模型文件声明查询，App 像普通数据模型操作一样调用；不增加 DTO、Service 或转换函数。

~~~dever
# data/article.dv
type Article { title: Text }

sql titles(limit: Int >= 1 and <= 100) (rows: List<app.Title>) {
  sqlite = "SELECT title FROM demo_article ORDER BY id LIMIT ?1"
  postgres = "SELECT title FROM demo_article ORDER BY id LIMIT $1"
}

# flow/article.dv
type Title { title: Text }

flow titles(limit: Int >= 1 and <= 100) (out: List<Title>)
| step | kind | do |
| out | data | data.titles(limit) |
~~~

双方言均须提供单条 SELECT/WITH 查询，参数直接绑定到驱动。返回本数据模型、同文件结果 record 或同领域 App record，可为单条、可空或 List；列顺序与返回类型一致。额外结果 record 的字段须为公开且无数值范围的存储标量；不能嵌套业务 record。参数的数值范围由编译器证明。SQL 的字段类型和数据模型结果约束在数据库读取边界校验，错误沿原路径传播；无行的单条返回 NotFound，可空返回 null，List 返回空列表。单条/可空最多一行，List 最多 database.max_page_size 行，超限明确报错。

SQL 使用成熟解析库检查占位符及内部对象访问；文本中的注释、引号和参数样式不会被字符串替换。自有数据模型的直接投影、条件和排序可证明只读；函数调用、CTE、联表、未知关系和锁定查询保留写效果，受普通/long 事务约束。已识别的数据模型依赖不能跨库或混用 global 与租户表。自定义 SQL 的对象授权仍由所属 App 集中处理，不自动推导 owner。查询声明、调用边和流程节点有源码导航。

Decimal(P,S) 参数采用相同存储编码；PostgreSQL SQL 须显式将文本参数转 NUMERIC，NUMERIC 结果须投影为 TEXT。无存储精度的结果 Decimal 使用标准十进制文本，已有数据模型 Decimal 仍使用其固定精度存储合同。


## Job 与 UTC 调度

Job 声明放在 api 文件，目标是本领域 App，零输出，零个参数或一个本领域 App record。普通 Job 使用整体事务；long job 只在显式 transaction flow 中写库和入队，已提交阶段不因后续失败撤销。参数类型必须与目标一致；retry 为 1–100 次总尝试，timeout 为 1–3600000 毫秒。Job 名使用 lowerCamelCase，同领域所有 api 文件不能重名。

~~~dever
job publish(input: app.PublishRequest) retry(3) timeout(30000) = app.publish
long job notify(input: app.NotifyRequest) retry(3) timeout(30000) = app.notify
job cleanup() retry(3) timeout(30000) = app.cleanup
schedule nightly = "0 3 * * *" = app.cleanup
~~~

schedule 绑定同一 api 文件中唯一一个指向该 App 的零参数 Job，沿用它的重试、超时、数据库和 long 合同。每个 Job 只能绑定一个调度；cron 为五字段数字 UTC 表达式，星期为 0–6，日期匹配使用 croner。调度窗口去重和入队在同一数据库事务完成。

App 用 enqueue(job.name, payload, key) 或 enqueueAt(job.name, payload, key, at) 入队，零参数 Job 省略 payload，at 为 DateTime。返回通用 Id；key 是实际业务幂等键，活跃任务中相同目标和 key 返回同一 Id。入队是数据库写效果，和当前数据模型事务一起提交或回滚；执行目标的效果与失败不被当作入队时的同步效果。

~~~dever
flow request(input: PublishRequest, key: Text) (task_id: Id)
| step | kind | do |
| task_id | calc | enqueue(job.publish, input, key) |
~~~

App 可用 enqueueMany(job.name, submissions) 立即提交一批任务。带参数 Job 的 List 元素是含 key: Text 和 payload（类型及约束符合 Job 声明）的记录；无参数 Job 直接传 List<Text>。返回与输入顺序一致的 List<Id>；同批重复键也返回已有 Id。空批返回空列表，整批和当前数据模型事务一起提交或回滚。

空批也需要已确定的元素类型。例如，下面的空列表赋给返回类型已声明的 `List<Submission>`，再交给 enqueueMany；直接传裸 `[]` 无法确定元素类型，报 C005。

~~~dever
type Submission { key: Text, payload: PublishRequest }

emptySubmissions() (out: List<Submission>) {
  out = []
}

flow submitEmpty() (task_ids: List<Id>)
| step | kind | do |
| task_ids | calc | enqueueMany(job.publish, emptySubmissions()) |
~~~

`dever.job.states(ids)` 在 App 内批量读取默认队列，只返回当前已验证的同站点、同租户、同账号任务。`dever.job.states(ids, "system")` 只读取当前物理库的系统任务。查询范围由代码中的字面量指定；应用须先按领域权限获取已保存的系统 Job ID，不能把客户端提供的 ID 当成授权。

两种调用的 ID 参数都是 `List<Id?>`，返回 `Map<Id, Text>`。状态是 pending、running、completed、dead 或 blocked。空 ID 和不可见的任务不返回，读取失败按数据库错误传播。查询不暴露载荷、会话或内部失败原因，不能用于匿名 HTTP。

api 文件可用 database archive 绑定队列，省略则使用 database.default。显式 migrate 或启用 database.create 的服务启动同时准备该库的队列表。生成程序用 --config config/setting.json worker 启动当前所有已声明队列；每个物理库共用一组有界 worker。配置根 job 使用现有 worker 策略，workers 默认 2、poll_ms 默认 250、lease_ms 默认 60000、retry_base_ms 默认 1000、retry_max_ms 默认 300000；shutdown_ms 默认 30000。多租户 Worker 检查一轮就绪队列都没有领到任务时，才等待 poll_ms。数据库连接数必须多于 workers；SQLite lease_ms 必须大于所有绑定任务的 timeout。 PostgreSQL 运行中掉线时，Worker 释放失效连接并暂停轮询至少一秒，连接恢复后按原租约和次数重新领取，不直接重放中断的事务。

~~~json
{"database":{"default":{"type":"sqlite","path":"data/main.db","max_connections":4}},"job":{"workers":2,"shutdown_ms":30000}}
~~~

普通 Job 的业务写入与完成确认共用 worker 已开启的同一个执行器和事务；失败、取消、失租不能提交业务。持久化载荷在 worker 入口按当前合同解码一次，声明指纹变化则阻止旧任务执行。SIGINT/SIGTERM 停止领取并排空已启动任务，期限耗尽取消并等待资源释放；worker 自身失败直接使入口失败。

当前生成入口支持单库 System 来源的 CMD/Job/schedule，以及默认受保护 HTTP 来源的用户 Job。入队保存可信 Provider、Claims 和精确入口权限；执行时重跑 verify 并读取当前授权，账号停用或撤权进入 blocked，基础设施失败按既有重试策略处理。未知 Provider 不降级为 System。api/worker/all 分别运行 HTTP、队列或二者共用池；租户 worker 使用固定数量任务轮询 ready 物理队列，重新核对租户及用户身份，运行中新准备的租户自动进入轮询；测试通过 advanceClock/drainJobs 驱动同一队列，见“项目测试”。PostgreSQL 已验证队列领取行锁、过期换主、旧 owner 拒绝确认和动态租户轮询；完整性能仍待验收。

多实例使用相同的应用二进制、PostgreSQL 控制库和租户库配置，以及同一套站点与身份配置。先单独完成 migrate 和租户准备，再启动各实例的 api、worker 或 all。每个实例按自身配置建池；数据库连接预算按实例数合计。任务未完成且租约到期时，其他实例可在剩余尝试次数内接手；普通 Job 的数据库写入与确认同事务。long Job 已提交的步骤和外部调用不随进程退出撤销，重复执行的约束由业务操作承担。

## HTTP 入口

入口写在所属领域的 `api/<领域名>.dv` 或 `api/<站点>/<主题>.dv`：

~~~dever
public get health = app.health
authenticated get current = app.current
post create = app.create
long post generate = app.generate
~~~

路径沿用组件/领域/API 相对主题/操作。例如 module/demo/article/api/admin/manage.dv 的 post create 对应 POST /demo/article/admin/manage/create。API 文件只绑定同领域 app；重复方法和路径拒绝。GET/DELETE 从 query 解码标量，POST/PUT 从 JSON 对象解码；后者要求 application/json 且不接收 query，前者不接收 body。未知字段、重复字段、缺必填及范围错误均拒绝；可空字段缺失为 null。返回 code/message/data，零输出的 data 为 null；业务错误映射 400/401/403/404/409/429，内部错误仅记录服务日志并返回安全的 500。

GET 不写库、不入队，也不能标 long。public 匿名，authenticated 只要求身份，默认入口还查询实时权限 component.domain.site.action。public/authenticated 的完整调用链不能入队权限绑定 Job。启用 tenant 时，public 路由及其间接调用只能访问 global 数据模型；dever check 按项目配置检查，生成程序按实际配置在监听前检查。普通写入口共用整体事务；long 的写入必须位于显式 transaction flow。

配置沿用 config/setting.json 的 http.host/port/limits 与 sites。sites 的键是可信站点名，path 对应 API 相对主题前缀，hosts 是允许的 Host；站点路径不能重叠。匿名应用无需 auth。认证站点通过 auth 指定 auth.providers 中的 Provider，Provider 声明 verify（component.domain.function）、jwtSecret、ttlSeconds 及可选 cookie；Cookie 站点同时声明 origin。verify 必须是通过上述受限调用链检查的 App。令牌签名有效后仍执行项目 verify，随后查询当前角色；请求参数不能覆盖身份。verify 返回的内部 tenant_id 选择已显式准备的物理数据库；没有 tenant 配置、租户未就绪或结构过期就失败，不回退控制库。

生成二进制的 migrate 显式准备数据模型/权限表并同步入口权限目录，普通请求不写 DDL。api 启动 HTTP，worker 启动队列，all 共用数据库池运行两者。收到 SIGTERM 或 SIGINT 后，HTTP 停止接入并等待在途请求，包括上传。http.shutdown_ms 指定等待期限（默认 30000，范围 1–3600000 毫秒）；到期取消请求并报告超时。all 模式下，HTTP 排空到期不缩短 job.shutdown_ms。

TLS 直接复用已有 rustls 配置：在 http 下声明 tls = {"certificate":"server.pem","key":"server-key.pem"}，路径相对 setting.json 所在目录。HTTP/1 与 HTTP/2 共用入口、身份及事务合同。不带运行模式时，有 HTTP 和 Job 默认 all，仅有其中之一默认 api 或 worker。

### 物理租户与显式管理

按需启用，不要求普通单库项目填写 tenant。SQLite 示例配置：

~~~json
{
  "database": {
    "default": {
      "type": "sqlite", "path": "data/control.db",
      "tenant_directory": "data/tenants", "max_connections": 2
    }
  },
  "tenant": {"database":"default", "max_pools":32, "idle_timeout_ms":300000}
}
~~~

此配置片段合并到现有 HTTP/Job 配置。tenant.database 指定已有的控制连接；各含普通数据模型/Job 的 database 绑定提供 tenant_directory，PostgreSQL 则提供 tenant_database_prefix，并复用该绑定的 url/tls/连接限制。普通数据模型、角色和 Job 使用选中租户的独立数据库；global 数据模型与权限目录保留在控制库。所有租户来源共用 max_pools 总上限，活动连接持有池，不因缓存回收而失效。租户路径/数据库名只由配置和内部正整数 ID 派生；拒绝与控制库或其他租户来源重叠的命名空间。

生成程序提供以下显式命令（program 指本项目生成的二进制）：

~~~sh
program --config config/setting.json migrate
program --config config/setting.json dever.tenant.migrate '{"tenant":12}'
program --config config/setting.json dever.auth.owner '{"site":"front","user_id":7,"tenant":12}'
program --config config/setting.json dever.tenant.component '{"tenant":12,"component":"shop","enabled":true}'
~~~

先准备控制库，再迁移租户库；所有所属库完成后才标记 ready。迁移中或失败的租户不会服务请求。租户迁移不默认授权任何用户，也不默认启用组件。Owner 只在明确指定的站点和物理库初始化，仍受组件和租户边界约束；单库初始化省略 tenant。普通数据模型在启用 tenant 后缺少可信身份就失败，客户端传入 tenant/user 字段不能改变执行身份。

Job 所在 API 文件可用 database audit 声明其命名队列库。普通 Job 的数据模型读取、写入及子入队必须同属此绑定，否则编译失败；long Job 的业务按各显式事务执行，完成确认仍归原队列。角色库与命名队列库分开时，授权使用角色库的独立短查询，不把两库混成事务；同库时复用已有执行器。


## 数据模型关系

指向数据模型 ID 的字段以 _id 结尾时自动增加同名关系，例如 category_id 对应 category；owner 字段不自动开放关系。反向集合在所属数据模型文件声明：

~~~dever
type Author {
  name: Text
}

relation articles = data.article.author_id
~~~

查询处用条件 get、first/list/page/cursor 的 with = [category, author] 选择一层关系；不能嵌套、重复或传动态字段名。关系不能跨物理数据库。默认是 Related<T>.Unloaded，显式加载后为 Loaded(value)；可空外键没有值时是 Loaded(null)，反向没有记录时是 Loaded([])。子记录自身的关系仍为 Unloaded，自关联也不递归读取。

每个关系按本页外键去重后执行一次批量查询，复用当前连接与事务；没有键时不发查询。反向记录按 id.desc，单个父记录的子项超过 max_page_size 明确失败，不静默截断。关系不参与建表、写入、seed。

数据模型默认只用存储字段进行 CMD、HTTP 和 JSON 编解码，包括普通外键 ID；虚拟关系不参与协议。输入中的关系字段按未知字段拒绝，解码后的关系为 Unloaded。`with` 只改变业务内部的加载状态，不改变默认输出形状。含 private 字段的原始数据模型仍不能跨普通 wire 边界，Secret 仍不能输出；REST 继续只输出公开存储字段。需要嵌套关系输出时显式声明结果记录，普通数据模型无需配套 DTO、View 或转换函数。

Json 字段可声明文本形式的 JSON default。编译器直接使用运行库同一解析器验证语法、重复键、深度和数量预算，生成时保留已验证原文，不在每次创建时重复解析。


通过 result 捕获含 API 业务失败的函数时，可以在结果 choice 中声明 error Request(reason: dever.api.Error)，再按 Invalid、Unauthorized、Forbidden、NotFound、Conflict、TooManyRequests 分支处理。数据库和 JSON 等名义错误仍按各自类型处理。

## 请求上下文

自动 HTTP 入口按需要建立请求上下文，App 的 flow/rule/loop 可直接读取，同一请求派生的任务共享它。普通函数仍须纯；CMD、Job、Test 和低层 HTTP handler 不会获得自动 HTTP 上下文，编译器沿调用链拒绝使用。

| 调用 | 结果与边界 |
| --- | --- |
| dever.site.key() | Text；入口绑定的 sites 配置键，不取请求参数、路径片段或转发头 |
| dever.api.request.requestId() | Text；首次读取生成 UUID v4，同一请求及其子任务一致，跨实例独立生成 |
| dever.api.request.method() | Text；实际 HTTP 方法 |
| dever.api.request.path() | Text；不含 query 的请求路径 |
| dever.api.request.clientAddress() | Text；真实连接对端 IP，不信任转发头 |
| dever.api.request.header(name) | Text?；首个匹配的 UTF-8 头，不存在为 null |
| dever.api.request.setHeader(name, value) | 暂存业务响应头，成功提交后发送 |

header 禁止将 Authorization、Proxy-Authorization、Cookie、Set-Cookie 和 X-Api-Key 读取为普通 Text。非法名称或非 UTF-8 值传播 Invalid，敏感头传播 Forbidden。响应头使用 Hyper 的名称和值校验并受头部预算限制；Content-Type、Set-Cookie 及协议定界头由入口拥有，不能通过 setHeader 改写。失败或回滚不发送暂存头。

数据模型的 create/replace/search 可读取上述元数据，不能改响应头；字段来源仍受一次解码与禁止伪造输入的原有合同约束。

通用 Cookie 同样由真实 HTTP 上下文提供：

| 调用 | 合同 |
| --- | --- |
| dever.api.cookie(name) | Text?；缺失为 null，敏感值拒绝作为 Text 读取 |
| dever.api.secretCookie(name) | Secret?；缺失为 null，编码非法传播 Invalid |
| dever.api.setCookie(name, value, options) | 写入 Text Cookie；只在入口成功后发送 |
| dever.api.setSecretCookie(name, value, options) | 写入 Secret Cookie；必须 secure 与 http_only |
| dever.api.secureCookieOptions() | 返回 path=/、domain=null、SameSite.Lax、secure=true、http_only=true、max_age=null |

CookieOptions 使用 type，字段为 path:Text、domain:Text?、same_site:SameSite、secure:Bool、http_only:Bool、max_age:Int?；SameSite 包含 Strict/Lax/None。普通文本由 cookie 库编码和解码，重复的同名 Cookie 拒绝。max_age 单位为秒，0 删除，负值非法。SameSite.None 和 __Secure- 前缀要求 secure；__Host- 还要求 path=/ 且无 domain。名称、路径、域及响应预算在所属边界验证。

通用读写不能访问或覆盖本站点 Provider 的认证 Cookie。写入要求 sites 中配置 origin，核对真实 Origin/Host；不会信任转发头。Secret 使用 v1. 加 base64url 表示，类型保证它不能当作普通文本泄漏；该编码不提供加密或防篡改，客户端传回的值仍是外部输入，身份验证使用 Provider。普通接口拒绝 v1. 值。业务失败或事务回滚不发送暂存 Cookie；CMD、Job 和纯函数不能取得 HTTP 上下文。

## 外部命令

Port 声明固定输入输出，Adapter 只声明可执行文件：

~~~dever
execute(args: List<Text>, stdin: Bytes?) (output: dever.process.Output) fails dever.process.Error
~~~

~~~dever
external command "bin/tool" {}
~~~

路径相对领域目录，adapter/<实现名>.dv 也使用领域目录为根。要求目标平台的可执行 ELF，拒绝目录外链接。主 ELF 内嵌到程序，运行时不读取原源码文件。Output 包含 code: Int、stdout: Bytes、stderr: Bytes；非零退出码正常返回。启动、超时和输出超限通过 dever.process.Error.Failed(message) 传播。

空块使用 30 秒超时与 1 MiB 合并输出上限；可在块内显式设置 timeout_ms = 1000、output_limit = 65536，范围分别为 1–3600000、1–8388608，同一项只能声明一次。argv 总量不超过 64 KiB，stdin 不超过 8 MiB；参数直接交给程序，不执行 shell 展开。进程不继承应用环境变量；取消会终止进程组并等待主进程回收。

构建使用 lddtree 收集动态加载器和依赖库，随主 ELF 内嵌。静态 ELF 使用密封 memfd；动态 ELF 由固定官方 patchelf 0.18.0 设置自有库搜索路径并预留解释器路径，运行时只填入所属私有目录中的加载器路径，直接执行主程序。这样 Node process.execPath、Python sys.executable 与 /proc/self/exe 保留主程序身份，子进程仍能使用内嵌运行时。入口排空任务和 Worker 后删除目录，同一入口重复调用复用准备好的资源。动态程序首次构建前也需执行 lib install 准备 patchelf；build/run 不下载。带绝对路径的 DT_NEEDED 或无法解析的动态依赖明确拒绝；运行时通过 dlopen 才确定的外部插件不在普通 ELF 静态依赖闭包内。

## 外部 Worker

Port 声明业务参数和输出，Adapter 不重复签名。例如 `port/service.dv`：

~~~dever
add(value: Int) (out: Int, calls: Int)
~~~

`adapter/service.dv`：

~~~dever
setting { offset: Int, token: Secret }
external exec "bin/worker" {
  allow network
}
~~~

App 仍直接调用 port.add(value)。多输出只执行一次；有业务失败的操作在 Port 声明 fails，结果沿普通失败路径传播，也可使用 result 捕获。Worker 返回未声明错误、缺失/额外字段或越界值时，关闭进程并报告原始原因，不造默认结果。

allow 可声明 network、file、process、gpu，不能重复；它记录接口需要的能力，不是沙箱或系统权限授予。external 文件只能包含一个 external 和可选的私有 setting。路径和可执行 ELF 要求与外部 command 相同。

每个根入口按选中 Adapter 复用一条串行 Worker 会话。协议为 dever-component-1，使用四字节大端长度和 UTF-8 JSON；SDK 负责握手、健康检查、取消和停止。应用不手写帧。握手、写入和取消/停止排空各限两秒，普通业务调用没有统一的固定超时，可用任务 timeout 显式管理。取消排空当前唯一终态后允许下次调用；协议或输出类型失败先回收进程组。后续新调用可重新启动会话，十秒最多三次启动；失败调用不重放，旧会话已排队调用明确失败。

inspect --json 的 worker_contracts 是 SDK 使用的完整合同，包含身份、输入输出、错误、私有配置和范围；schema 摘要由编译器生成。可传递标量、记录、列表、可空、Json 和无载荷普通枚举；枚举按声明名称编码，未知值在边界拒绝。Secret 仅允许在私有 setting；资源、带载荷 choice 和含 error 分支的 choice 不跨当前 Worker 数据边界，业务错误仍通过 Port fails 传播。SDK 接口见 [Worker SDK](sdk/README.md)。

### Go、JavaScript 与 Python

原生依赖写在所属 Adapter，无需在应用配置重复声明：

~~~dever
external npm "javascript/render.mjs" {
  lib "marked@15.0.12"
}
~~~

对应写法为 external go "go/render.go"、external pip "python/render.py"。Go handler 使用导出的操作名，JavaScript 导出同名函数，Python 定义同名 async 函数；入口及 SDK 绑定由编译器生成。

dever lib install 使用固定官方 Go 1.25.14、Node 24.21.0（附带 npm）、uv 0.9.21 和 uv 管理的 Python 3.12.12。工具归档核对固定 SHA-256 与大小，不借用系统解释器。原生工具分别生成 go.mod/go.sum、package.json/package-lock.json、pyproject.toml/uv.lock，dever.lock 记录声明与这些文件的摘要。重复安装恢复已有锁；声明改变后显式安装才更新，未受管理或被修改的原生锁不覆盖。共享一个原生锁目录的 Adapter 必须声明相同生态和依赖。

复制或检出项目时保留源码、dever.lock 与原生锁文件；所需工具和依赖缓存已经准备时，可直接离线构建。target 不属于依赖声明，构建按需创建其中的并发锁，不要求复制历史构建目录。

build/run 离线使用已准备工具与依赖，缺失时明确报错。Go 编译为静态 Worker；Node 和 Python 连同标准库、已锁定第三方依赖、SDK、原生扩展及其动态依赖一起交付。运行不需要部署机器安装语言环境。第三方包中的模块和资源保留；业务辅助源码和资源在 external 块内逐个声明 file "helper.mjs"、file "assets/message.txt"。路径相对入口文件目录，保持相对布局，不隐式打包整个目录。拒绝越界链接、重复路径、入口本身以及编译器管理的 SDK、依赖和锁路径。Go 资源直接使用 go:embed；删除 file 声明后，下次构建不再保留该文件。Python 的 PYTHONHOME 指向内嵌运行时，不读取系统 site-packages。

外部工具与 Package 缓存默认位于 ~/.dever；可用绝对路径 DEVER_HOME 指定缓存根。工具缓存的 archives 目录保存按摘要命名的官方归档，缓存命中仍校验摘要和长度。GPU 仅通过 allow gpu 转发设备选择环境，真实设备和目标机器驱动需另行验证。

## Dever Package

项目 config/setting.json 的 package 声明仓库来源与根依赖，业务配置仍保留在原位置。只使用锁定组件的项目无需空 module/；本地源码仍放在 module/，两者可共用同一个项目：

~~~json
{"package":{"registry":"https://registry.example","use":["toolkit@^1"]}}
~~~

显式依赖命令：

~~~sh
dever package add <项目> toolkit@^1
dever package update <项目> toolkit
dever package remove <项目> toolkit
dever package list <项目>
dever package doctor <项目>
dever lib install <项目>
dever package export <项目> toolkit front/dist --output <新目录>
~~~

add/update 由 PubGrub 和 node-semver 求解依赖，先验证全部归档再发布配置和 dever.lock。锁固定 HTTPS 来源、版本、归档及 manifest 的 SHA-256 和完整依赖闭包。来源只接受无凭据的 HTTPS origin，不重定向到其他来源；不执行归档脚本。remove 完全离线，保留仍需要的依赖和已有缓存。

普通 fmt/check/inspect/build 只使用已锁定缓存，不隐式联网。lib install 先按锁恢复缺失的 Dever Package，再准备 external go/npm/pip 的原生依赖。list/doctor 核对 Package 实际缓存，不只显示锁中的声明。配置、来源、摘要、版本闭包或本地同名组件冲突时明确失败。

归档缓存在 ~/.dever/packages/<sha256>；已验证源码解包到同摘要的 .unpacked 目录，供编译器与编辑器导航。普通构建只加载归档清单中的 Dever 源码；组件前端不参与 Dever 源码扫描。fmt 和 links 只修改本地项目，不修改依赖缓存。

Package 内的 external go/npm/pip 必须随源码携带作者生成的两份原生锁文件。lib install 按包内锁恢复依赖，将摘要写入消费项目的 dever.lock；不会改写共享 Package 缓存。声明、SDK 或原生锁不一致时，发布者修正并发布新包，消费者不能静默重写该版本内容。锁的资产键使用 module/<组件>/... 相对路径，不绑定缓存机器的绝对路径。

ZIP 限 64 MiB，单包展开限 256 MiB，闭包展开限 1 GiB，单包最多 65536 条目；重复、越界路径、特殊文件、文件/目录冲突、加密和 CRC/长度错误均拒绝。export 从已验证缓存原子发布到不存在的新目录，保留声明的可执行标记，并返回逐文件摘要清单；不会覆盖已有目录。

## 项目测试

~~~sh
dever fmt my_app
dever test my_app
dever test my_app --filter news.article
dever test my_app --filter news.article.publish --profile release --timeout-ms 60000
~~~

每个 test/<组件>/<领域>/<主题>.dv 是一个用例；主题转为 lowerCamelCase 作为零输入、零输出入口。有副作用时写 flow，纯断言可用普通函数。每例独立检查、构建和进程执行，拥有临时 SQLite 与独立业务时钟；不读取项目 config/setting.json，也不创建项目 data。筛选按完整名字或领域前缀匹配，未选用例不进入检查和执行。语义失败、断言失败与执行超时使命令非零退出，但继续执行后续选中用例。默认执行超时 60 秒，不包含构建时间。

~~~dever
flow publish() ()
| step | kind | do |
| before | data | data.count() |
| - | flow | app.publishDraft() |
| after | data | data.count() |
| - | calc | assertEq(after, before + 1) |
~~~

本领域测试可以操作本领域数据模型，也可调用本领域 app/domain；跨领域仍调用公开 App。用例中的 port.name 实现替换本领域生产 Adapter，仅在内存中替换，生产文件不变；仍须完整满足 Port 的类型、效果和失败合同。可达生产 Adapter 被拒绝，排空 Job 时也检查 Job 处理器的可达 Port。没有伪造数据库、HTTP 身份或权限的测试开关。

assert(condition) 与 assertEq(actual, expected) 只允许 Test 使用，后者沿用类型相等比较，Secret 与资源不能借断言泄露。secret(text) 构造测试 Secret。assertRow(app.ruleCall(...), "row_name") 检查该次调用实际选中的具名行，实参和选中结果只执行一次，业务错误照常传播；非 rule、未知行名、动态行名在编译期拒绝。行追踪仅存在于测试生成的相关 rule，不进入正式产物。

测试业务配置显式写在 test/setting.json，沿用 module 与 adapter 的配置形状。未知、重复、缺失或类型错误仍由同一配置解码器拒绝；该文件不能设置 database、tenant、job 或 HTTP 入口。数据库与队列资源由运行器提供，不允许测试配置把它们切换到业务实例。

~~~dever
flow delayedJob() ()
| step | kind | do |
| now | flow | dever.time.now() |
| at | calc | dever.time.add(now, dever.time.duration(60000)) |
| - | flow | app.schedulePublish(at) |
| early | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(early, 0) |
| - | calc | dever.test.advanceClock(60000) |
| completed | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(completed, 1) |
~~~

advanceClock(millis) 推进本进程的业务日期时间，非负且不能溢出。数据模型时间字段、Job 可执行时间与 UTC 调度读取同一时钟；sleep、Task timeout 和用例执行期限仍使用真实单调时钟，推进业务时间不会跳过资源超时。

drainJobs(limit) 同步驱动真实 tick/claim/handler/complete/fail，使用与正式 worker 相同的消费步骤和事务；不启动后台轮询。limit 为 1–10000，返回本次处理的尝试数，包含已按策略记录的业务失败，不代表全部成功次数；成功与失败要结合实际数据模型状态断言。未到期重试须先推进业务时间。达到上限保留剩余任务，没有 Job 时返回 0；事务中禁止排空独立任务。当前 Test 驱动隔离的单租户 System 队列，用户权限和多租户入口使用真实 HTTP/SQLite/PostgreSQL 集成测试验收。

## 组件前端与 TypeScript 客户端

前端归组件所有：源码放在 `module/<组件>/front/src/`，成品放在同组件的 `front/dist/`。项目根不设 `web/` 或 `front/` 资源入口。

- `dever build` 自动构建本地组件的前端。纯静态文件直接复制；需要打包时，在组件的 `front/` 下提供可执行的 `build` 脚本。脚本以 `front/` 为工作目录，第一个参数是本次构建的绝对输出目录。脚本按项目约定调用前端工具并写入该目录；Dever 不替项目安装依赖。成功后生成 `front/dist/`，失败停止发布，不使用旧成品。
- `dever run` 读取本地组件的 `front/src/`，不运行前端构建。需要转译或热更新时，使用前端工具的开发服务；后端可用 `dever run . -- --config config/dev.json api` 加载未挂载该前端的开发配置。
- 通过 `sites.<站点>.front` 挂载的组件，其公开文件与 API 共用同一 HTTP/TLS 服务；`build` 只把这些组件的 `dist/` 内嵌进二进制。未挂载的构建产物（如桌面应用）留在组件的 `dist/`，单独分发。纯静态站点也可独立启动。

在已有 sites 中选择组件和挂载目录：

```json
{
  "http": {"host": "127.0.0.1", "port": 18092},
  "sites": {
    "web": {
      "path": "web",
      "hosts": ["localhost", "127.0.0.1"],
      "front": {"component": "game", "path": "/"}
    }
  }
}
```

外层 path 绑定 API 主题，内层 front.path 是以 / 开头和结尾的 URL 目录。锁定 Package 在 build 和 run 中都只使用归档内的 front/dist，不执行依赖包的前端脚本。发布时可更改 URL 挂载路径，但只能选择编译时已内嵌的组件。重复静态路径或与 API/REST 路径冲突时启动失败。未知 Host 或文件返回 404；index.html 对应目录 URL。静态文件只支持 GET/HEAD，URL 只查询内嵌文件表。挂载目录内的文件公开，不放凭据、私有配置、隐藏文件、软链接或特殊文件。

`dever client <项目> --output <新文件.ts>` 从同一已检查 HTTP/REST 合同生成 TypeScript 客户端，不重写已有文件、不启动服务、不读取认证秘密。客户端使用标准 fetch、Headers、URL 和原生 JSON，无需额外运行依赖，也不会自动重试。

```typescript
import {createClient} from './client.ts';
const client = createClient(location.origin);
const turn = await client['POST /game/escape/web/game/play']({
  actions: ['Search', 'Open'],
});
console.log(turn.message);
```

方法键采用真实 METHOD /path；REST 详情以 /{id} 标识，id 参数编码入路径。输入可空及已有默认字段可省略；输出保持具体类型，REST 排除 private 字段。无需手工维护另一份 DTO、View 或接口说明。Bearer 通过 defaults 或单次 options.headers 提供；Cookie 沿 fetch 的 credentials 规则。options.signal 交给 fetch 取消；失败状态抛出包含 status/code 的 ApiError。

Int/ID/Duration 使用 number | bigint：安全整数返回 number，超出安全整数范围返回 bigint；大整数输入使用 bigint。Decimal 保持协议中的精确字符串。任意 Json 中的数字使用原生 RawJson 保留词法原文，可用 rawJson('12345678901234567890.123') 构造；转换为 number 的位置由应用明确决定。要求 JSON.rawJSON 和 JSON.parse 的 source 上下文，缺失时明确失败，不降级精度。

单文件 `dever` 在 Linux x86_64 上包含本机编译和链接所需资源。使用说明见[发行说明](build/README.md)。源码开发环境及平台工具包使用 Cargo；平台工具包的启动器从自身位置设置 `DEVER_ROOT`。


## 构建目标

`dever build <项目> --output <新文件>` 默认构建宿主架构。Linux x86_64 单文件发行仅支持 `linux-x86_64`；`run` 和 `test` 均在宿主上执行。构建时不下载编译工具。

使用源码开发环境或备妥目标工具的平台开发包时，可以通过 `--target linux-x86_64` 或 `--target linux-aarch64` 选择目标。Cargo 按架构维护缓存，源码开发使用固定 Rust 1.95.0。

交叉构建前须准备对应官方标准库与 C 链接器，使用 Cargo 的 CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER 和 cc 库的 CC_aarch64_unknown_linux_gnu、AR_aarch64_unknown_linux_gnu 配置；x86_64 反向构建使用对应名称。离线开发包可按 build/README.md 在组装时附带官方目标工具。缺依赖原样报告 Cargo 错误，不退回本机产物。输出文件必须不存在。

external command/exec 的 ELF 按目标架构核验；跨架构只接收静态 ELF，动态 Worker 须在目标环境构建，避免把宿主动态库混入产物。Go Worker 将同一原生锁交给官方 Go，用目标 GOARCH 构建静态程序。npm/Python 的原生依赖和解释器依赖目标环境，因此不支持在不同架构的主机上交叉构建此类 Worker。在 x86_64 交叉构建 aarch64 程序需要对应的目标标准库、链接器和系统库；aarch64 应用产物不等同于 aarch64 开发安装包。

## 上传与存储

Upload 只用于 POST 的顶层 multipart 文件参数，每个入口一个文件。其他参数使用标量和可空标量，仍由同一字段 codec 验证。HTTP 先检查站点、认证、权限和租户，再接收正文；未授权请求无需发送文件即可收到拒绝。文件内容流式写入临时文件，不收集为整份 Bytes；协议解析直接使用 multer。

App 读取 file.filename、file.content_type、file.size；文件名仅是元数据，不作为磁盘路径。Upload 不能复制、别名、嵌套、输出、进入 CMD/Job/外部 Worker 或派生任务；并发组不能共享同一个 Upload。正常路径恰好关闭一次，或交给本领域 Port，由 Adapter 调用 dever.storage.put。错误默认传播；失败、断开、超时和取消会回收尚未提交的临时文件。

以 upload 领域为例，`flow/upload.dv`：

    flow save(file: Upload) (key: Uuid)
    | step | kind | do |
    | key | port | port.store(file) |

`port/upload.dv`：

    store(file: Upload) (key: Uuid) fails dever.storage.PutResult

`adapter/upload.dv`：

    flow port.store(file: Upload) (key: Uuid)
    | step | kind | do |
    | key | flow | dever.storage.put(file) |

`api/front/upload.dv`：

    post save = app.save

丢弃使用 flow 的 calc 行 close(file)。storage.put 同步文件内容后，以随机 UUID 为键不覆盖地发布；真实 I/O 失败保留原因并传播 PutResult.Failed。数据库事务不能回滚已经成功提交的文件；同时写数据库时按现有 long 入口与显式事务合同组织步骤。

已有二进制内容可在写事务中调用 `dever.storage.putBytes(bytes)`，返回文件键。文件使用同一个上传目录和租户路径。事务执行期间只暂存内容；业务失败不会创建文件。提交时先发布文件，再提交数据库。若进程在两者之间退出，或数据库提交结果未知，目录中可能留下未被记录引用的文件。每个事务按上传配置限制文件大小、总大小和文件数。标准 Base64 文本可用 `dever.bytes.fromBase64(text)` 解码；无效编码报错。

使用上传的程序必须配置 http.upload：

    {"http":{"upload":{"directory":"../data/uploads"}}}

这是已有 HTTP 配置中的局部片段。directory 相对 setting.json 所在目录，必须是已经存在的目录；启动绑定一次。普通请求写入其 global 子目录；已验证身份带租户时写入 tenant/<内部租户 ID>，请求参数不能决定存储位置。已存文件不会自动作为静态 web 公开。

upload.limits 可声明 total_bytes、file_bytes、field_bytes、parts、fields、header_bytes、filename_bytes，默认依次为 67108864、33554432、65536、32、16、8192、255。非法、重复或未知字段拒绝；超限返回 413，输入协议错误返回 400。上传和业务处理受 http.limits.timeout_ms 的入口期限限制，超时先取消并排空后返回 504。非上传路由仍使用原有 JSON 正文上限。

生成 TypeScript 客户端将 Upload 输入表示为 Blob，接受浏览器 File；用原生 FormData 发送，不手写 multipart boundary。普通接口继续使用 JSON。
