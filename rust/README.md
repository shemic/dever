# Dever 编译器与运行库

首次阅读源码，请先看[源码架构](../ARCHITECTURE.md)。本文列出各模块的实现细节、构建命令和性能测试方法。

语言规则和示例见[语言参考](../LANGUAGE.md)。修改编译器时，可从下面的构建命令开始，按改动选择类型检查、代码生成或运行库测试。性能测试的方法和结果见[性能与验收说明](../REMAINING.md)。

## 标准库与代码生成

文本与数值库提供 text/int/float/decimal/math，保留简短调用、Unicode 码点语义、严格解析与银行家舍入；实现直接使用 Rust 标准库和 dec。Uuid 使用 16 字节值及成熟 uuid 库，接入解析、规范输出、Map 键和协议边界。所有库源码同样参与导航和类型检查。日期时间的纯解析、格式化、毫秒运算、比较与排序复用 Chrono；now/sleep 使用真实时钟和 Tokio 计时器；只有挂起路径生成 async fn，普通函数及 domain 的纯度由调用图检查，run/wait/stop/timeout/race/group 和 Task 异步收尾已接入；进程、数据库事务、Upload 消费及存储已接入，跨能力验收见 [REMAINING.md](../REMAINING.md)。

集合更新在接收者是局部变量或其直接字段时，先计算键与更新值，再移动容器；`append(state.values, length(state.values))` 和对应 Map 更新不会因读取自身而复制整个容器。接收者包含调用时仍先求接收者，保留原失败顺序；后续还使用的原值继续保留。单行无过滤、无挂起的纯 fold 中，直接 Append/Put 回调展开局部计算并原地更新容器，空 Map 对有限输入使用 IndexMap 容量预留。一个 List、其余 Copy 字段的记录按字段保存状态；Copy 元素通过标准 Vec::extend 和 Iterator::map 追加，只读取旧列表长度时由初始长度和 enumerate 序号计算，空列表种子预留容量。字段交换、追加位置、保留原种子及故障顺序不变；其他旧列表读取或非 Copy 元素保留原有逐项追加。纯 List 映射使用 Iterator::map/collect；空种子、只追加借用 Text 片段的纯 fold 直接使用标准 map(String::as_str).collect::<String>()，非空种子继续保留同一个 String 并 push_str，其余 Text/Map 累加使用 Iterator::fold。直接遍历 entries(map) 且条目是 Copy 值时，借用 Map 迭代，不复制容器或物化条目列表。单参数纯映射 loop 只投影条目的 key 或 value，且调用方还需保留原 Map 时，直接从 IndexMap 借用迭代并复制所需字段，不复制哈希表或建立中间条目列表；拥有型字段仍交付独立副本。

Bytes 连接由成熟 bytes 库复用独占缓冲，共享输入保持不变。直接字节连接及参数透传的 fold 在循环内保留标准 Vec，结束时一次转换为 Bytes。空分隔符拆分 Text、逐片 fromText 后仅原样拼回的纯流水线使用原文本字节视图，不建立中间片段；源仅限整个调用中存活的借用输入参数，局部别名按普通路径生成，避免实际所有者提前移动。输出、重复读取及失败分支的读取都参与使用次数检查。直接字节 sum 使用标准 chunks(4096)：块内最多 4096 × 255，块间 checked_add，保留非负字节累计的溢出结果。没有按业务名、样例规模或结果分流；原生测试核对内容、Unicode、别名、缓冲地址、实际分配及错误路径，性能验收见 [完成定义](../REMAINING.md)。

领域 setting 在启动时直接解码成具体类型，复用 Serde 字段解码与同一范围生成器；配置缺失、未知、重复或不合法即失败。配置只在必要调用链中以不可变引用传递，内部读取无字典查找和重复校验。Secret 可从配置及输入边界接收，比较、公开输出、文本转换在编译时拒绝；类型含 Secret 的解码错误不回显原值。纯 sha256/hmacSha256/constantTimeEq 使用 RustCrypto，密钥释放由 zeroize 清零。密码散列与验证已接入同步阻塞标准库；随机 token 已接入；单实现 Adapter 私有配置已接入，直接复用领域配置的具体类型与范围解码。

任务运行库提供有界派生、领取、取消以及入口和后代排空，直接复用 Tokio、TaskTracker 和 CancellationToken。入口根据网络/进程效果和实际数据库配置选择 Tokio I/O 驱动；纯 SQLite 与计时任务不因编入 PostgreSQL 支持而启动网络轮询，HTTP 和 Job 服务仍启用信号与网络驱动。容量许可和故障记录共用一次共享持有；跟踪器随 Scope 建立，任务体直接交付结果与跟踪令牌。叶子任务不创建子 Scope，句柄直接持有 Tokio JoinHandle，消费由 Rust 所有权保证；任务结果移动交付，未领取结果的析构也属于跟踪范围。领取和取消保留已经完成的业务结果，FaultInfo 的原始载荷继续传播，清理时发现的额外故障不覆盖入口原错。Dever 的 run/wait/stop/timeout/race/group 已接入 flow calc 行：正常路径恰好消费一次，禁止别名、容器和签名逃逸；多输出、范围、名义错误及 handler 合同沿目标函数传递。生成直接 Tokio 调用，普通函数只传递所需 Scope；result 捕获任务调用时才建立收尾边界，实参失败仍在边界外传播。捕获 future 被取消时将未完成收尾交还父跟踪器；入口保留主错误与附加故障。共享配置使用 Arc，不复制整份设置。timeout 先收尾后执行静态 fallback，race 先确定就绪胜者再取消并排空输家，group 使用 FuturesUnordered 有界提交零输出成员；不自建调度器。错误捕获不会解除被取消成员的输入义务。

CPU parallel(call) 在 flow calc 行直接返回纯目标的输出，保留 handler、多输出、范围与错误合同。沿用 Tokio spawn_blocking 和 Semaphore，默认八个工作名额；首次使用才分配共享信号量。排队取消不执行目标，已启动的计算由现有跟踪器等待退出；结果移动交付，原始故障继续传播。flow parallel 列复用原有 join 组合多个 CPU 调用，不另造调度层。blocking(call) 复用同一 worker，仅接受同步阻塞目标；run 的同步阻塞目标增加可撤销的排队等待，已启动后交付真实结果，保留迟到业务失败。密码散列和验证复用 Argon2id v19 与旧默认成本；挂起代码中的未隔离阻塞调用在编译时拒绝。Channel 与 AsyncStream 已接入；stream(List/Bytes/Channel) 和 ticks 使用共享单次游标，loop 在结束、短路、失败或取消时自动关闭，不关闭外部 Channel。同步 Stream/chunks 已接入，沿用 loop 自动关闭，不关闭外部 File；编译器拒绝同步流跨任务或挂起。有界并发 loop 已接入 List/Bytes/range/walk/AsyncStream，复用 FuturesUnordered，按输入序交付，容量同时限制在途和已完成未交付结果；性能验收见 [完成定义](../REMAINING.md)。文件 open/create/read/write/close 及 println 标准输出已接入同步阻塞效果，复用原 worker；println 复用 WriteResult，保留真实写入错误；随机 token 直接在 Secret 中填充，不增加包装层。process.arguments 直接读取 argv[1..]，严格转换 UTF-8 并交付拥有的文本列表；错误分析对零参数标准库原语同样按声明的结果类型处理。

TCP 直接使用 Tokio 网络驱动，DNS 复用已有有界 worker；共享 Socket/Listener 的关闭、时限和取消责任在运行库处理。标准库 net 复用 io 的读写结果类型，加载器沿标准库引用加载并去重；不要求业务手动声明传递依赖。TLS 配置复用 rustls/ring，保留普通函数的直接调用、共享句柄和证书验证；只在实际用到 TLS 类型时启用相关依赖。HTTP 单次请求复用 Hyper，支持 HTTP/1 与显式 HTTP/2；运行库在协议入口验证目标、头和限额，请求与响应字段在生成边界移动。HTTP 服务提供 serve/serveTls，绑定静态 handler，协议、任务生命周期及请求故障隔离在运行库处理；具名输入输出、阻塞/输出效果及共享配置在编译期确定。HTTP/2 协议任务复用连接 Scope 的跟踪与取消，不另建调度器。网络功能与性能的当前验收范围见 [完成定义](../REMAINING.md)。

## 集合性能测试

集合内核对照复用 test/performance/kernel.py，比较冻结基线、Go、独立 Rust、改动前的候选构建与采用相同算法的 Rust 实现。--argv0 可为所有被测程序指定同一进程名，交叉诊断启动参数分配对纳秒级测量的影响；未指定时仍保留原始路径调用，不能将更换进程名当作生产提速。--resource-rust-reference 可另外加入独立参考：记录入口取得输入缓冲所有权，十个具体类型样本收集完才编码 JSON，计时使用相对进程首次读取的单调纳秒及 Int 范围检查。原参考仍在同场运行，不能把参考变化称为生产提速；这是成功路径的成本诊断，不证明完整故障或应用合同等价。源码、编译器及全部业务二进制摘要随结果保存，当前证据入口见 [REMAINING.md](../REMAINING.md)。

TCP 共享 Socket 资源对照使用 `test/performance/net_resources.py --compiler <候选编译器> --baseline <原 loop.py net 结果目录> --previous <修改前 Dever 程序> --output <新目录>`。独立 Rust 直接使用 Tokio、bytes 和 CancellationToken，先验证别名关闭、读取消、操作期限及部分写取消，再固定一次预热、七轮轮换；保留原裸 Rust、Go 和修改前程序。成功顺序负载不代表监听器、DNS、Scope 故障或完整四方资源合同等价。

外部 Worker 四方进程对照使用 `test/performance/worker.py --compiler <候选编译器> --old-compiler <已核验的冻结旧编译器> --baseline-identity <冻结身份文件> --worker <已编译的真实 Worker fixture> --output <新目录>`。四方调用同一个后端，逐项校验完整文本、输入拒绝和正常退出，固定一次预热、七轮轮换，计入启动和收尾。两个 Dever 对照程序均使用内嵌镜像，独立 Rust/Go 使用磁盘可执行文件，资源责任差异随结果记录；不能据此宣称完整 Worker 合同性能等价。

Worker 每次调用的固定协议头由 Serde 直接序列化具体结构，不先构造动态 JSON 对象；已有 JSON 载荷继续借用发送。帧解码、具体输出解码、取消排空和会话重启责任保持在各自边界。

## 编译和测试

开发命令在 platform-dev/shemic-dev-0 的 dev 容器内执行，使用现有 Rust 1.95.0：

```sh
cd /dm/service/project/dever/core/rust
export CARGO_TARGET_DIR=/dm/service/project/dever/core/target/next-cargo
cargo +1.95.0 test --locked --offline
cargo +1.95.0 test --locked --offline -p dever-runtime --features http
cargo +1.95.0 fmt --all --check
cargo +1.95.0 clippy --locked --offline --all-targets -- -D warnings
```

完整外部程序/Worker 测试还需要显式使用已经准备的官方工具缓存与 SDK Python 环境。本开发容器的既有目录如下；目录缺失时先按 `dever lib install` 和 SDK 依赖说明准备，不在 build/test 中自动下载或切换系统工具：

```sh
export DEVER_HOME=/dm/service/project/dever/core/target/external-tools
export DEVER_SDK_PYTHON=/dm/service/project/dever/core/target/sdk-dependencies/python/bin/python
cargo +1.95.0 test --locked --offline --workspace --all-features -- --test-threads=1
```

PostgreSQL、C/C++ SDK、原生生态和交叉目标仍使用各测试注明的专项入口；常规测试中的 ignored 不算通过。

真实多租户 HTTP/Model/用户 Job 的 SQLite 常规并发回归包含在 build 测试中。PostgreSQL 共用同一组请求、完整键集合、回滚、物理队列和退出断言，通过 test/postgres.py 的 build suite 与 postgres_generated_concurrent_tenant_http_and_jobs_keep_complete_data_isolated 过滤器在独立实例运行。结果记录实际后端；并发功能通过不代表一小时或完整四方性能通过。

PostgreSQL 多实例回归用 `test/postgres.py --bin <PostgreSQL bin> --suite build --filter postgres_generated_replicas`。测试启动两个独立的 all 进程，核对跨端口提交和读取、撤权和租户隔离，以及在一个进程退出后，另一个接手有效任务且只提交一次。

同规模 PostgreSQL 双实例负载使用 `python3 test/postgres.py --bin <PostgreSQL bin> --load probe`（两分钟）或 `--load soak`（一小时）。在仓库根目录执行，沿用下方的 CARGO_TARGET_DIR 和 DEVER_TEST_LOAD_CPUS。两个 release 进程共用独立数据库，每租户的客户端均分两个端口，HTTP 在途上限各为 4。两个服务与 PostgreSQL 共享四个核，客户端固定在第 4 个核；4 CPU/8Gi 总预算包括所有进程。长稳需要这一整份配额，绑定 CPU 不能隔离同容器其他任务的配额消耗。报告分列两实例的 CPU/RSS 和 PostgreSQL 全部进程的 CPU、RSS 与 PSS；一小时门槛作用于服务合计资源。故障接手用上一条回归独立验证，不计入正常负载成功率。

百万记录容量和一小时持续负载分别显式运行：

```sh
# 按当前容器可用的四个不同物理核设置，前三个给服务，最后一个给驱动。
export DEVER_TEST_LOAD_CPUS=0,1,2,3
cargo +1.95.0 test --locked --offline --test build api::tenant::large_project_tenant_capacity -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::bounded_cache_capacity -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::large_project_tenant_burst -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::large_project_tenant_contention -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::bounded_contention -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::bounded_cache_contention -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::bounded_cache_growth -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::cache::bounded_small_cache_contention -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::load::cache::bounded_small_cache_growth -- --exact --ignored --nocapture --test-threads=1
cargo +1.95.0 test --locked --offline --test build api::tenant::large_project_tenant_http_and_jobs -- --exact --ignored --nocapture --test-threads=1
```

容量、burst、两分钟 contention 诊断与一小时负载均固定 4 CPU/8Gi。DEVER_TEST_LOAD_CPUS 显式选择同一节点上的四个不同物理核，避免与同机负载争用固定核号；所选核号写入日志。测试期间不并行构建或运行其他性能测试。排空结果在负载结束后 60 秒内确定；随后将测量摘要和逐请求样本保存到对应 target/next-build-tests/<进程号>-api-tenant-* 项目的 load-results.json 与 load-samples.json，排空失败也先保存再断言。大样本写出不计入排空期限。functional_verified 为 true 才表示业务核对完成。服务 stderr 保存在 config/setting.server.log。短时档位不执行一小时 SLO；contention 保留 128 在途连接对照，bounded_contention 使用正式连接上限 8，容量/burst/一小时也采用 8。客户端始终为 128，等待计入请求延迟；没有新增调度器。一小时门槛见 REMAINING，这些测试不能代替独立 Rust、Go、冻结基线、PostgreSQL、外部 Worker 或故障恢复验收。

bounded_cache_capacity 使用百万初始记录和每连接 512KiB 缓存，与保留的 512KiB 一小时结果对应，适用于有界分配采样；bounded_cache_contention 使用同一预算运行两分钟。bounded_cache_growth 从 3200000 条 Model 记录开始，顺序比较默认预算与每连接 512KiB，仍是两分钟诊断，不执行一小时 SLO。缓存预算属于正式数据库配置，未声明时沿用 SQLite 默认值；不调分配器，也不定时强制清缓存。

cache 模块的两项 bounded_small_cache 用同一入口验证每连接 64KiB，分别从 1048576/3200000 条 Model 记录开始；客户端、在途连接、池、Worker 和 CPU/内存配额不变。两者都是两分钟诊断，不执行一小时 SLO；原预算的对照入口及结果保留。当前一小时入口使用 64KiB 配置，RSS 趋势按 REMAINING 的 D2 判定：排除预热与排空，后半程全部 RSS 样本中位数不超过前半程的 1.10 倍；缺少任一半程样本则不通过。峰值、FD、线程、吞吐、延迟、排空与数据门槛保持。历史 3066189-api-tenant-large 在原末 15 分钟最大/最小比下失败，原样本保留；重新统计历史趋势不代表当前版本完成一小时验收。不得剔除样本，不据逐分钟进度输出或短测标一小时通过。

分配定位可在有界容量测试前设置 DEVER_TEST_HEAPTRACK_PRELOAD 为已核验的官方 libheaptrack_preload.so，并通过 LD_LIBRARY_PATH 指定它实际需要的库。测试只向 all 服务进程预加载，PID、信号和退出采样仍属于真实应用；原始记录写入该项目的 config/setting.heaptrack.raw。需要符号时使用诊断专用 CARGO_PROFILE_RELEASE_STRIP=none，和正式性能产物分别保存身份。采样文件大小须预先限制，完成后用官方 heaptrack_interpret/heaptrack_print 分析；不对一小时负载生成无界追踪。一小时验收拒绝启用该采样，load-results.json 另记 allocation_profiler；采样时的耗时和 RSS 不作验收成绩。

持久 Job 的独立参考由 test/performance/job_build.py 构建，资源版和完整 System 合同版共用官方 Cargo 缓存。test/performance/job.py 的 --resource-reference 保留逐操作及逐 Job 排空参考，--contract-reference 另加声明、执行身份和物理队列检查，并对候选编译器及该参考执行相同的 17 种持久记录篡改拒绝和合法对照。具名载荷只接受对象，另核对位置数组、null、缺字段和尾随内容，参考直接使用 Serde 的 map 解码。原轻量 Rust 和既有结果保留。完整 System 参考仍不覆盖用户 Provider、租户目录、cron 或外部 Worker，不据此关闭整个 Job 矩阵。

COUNT 页工作集诊断复用 runtime 单元测试：设置 DEVER_TEST_COUNT_DATABASE 为已停止负载的真实租户 SQLite 文件，DEVER_TEST_COUNT_OUTPUT 为尚不存在的结果文件，然后执行 cargo +1.95.0 test --locked --offline -p dever-runtime --all-features database::sqlite::count::large_model_count_index_cost -- --exact --ignored --nocapture --test-threads=1。它通过 SQLite 官方 VACUUM INTO 创建临时一致副本，比较表扫描与窄索引的实际查询计划和固定七轮精确计数；原文件只读，临时副本自动删除。此探针使用应用相同版本的 SQLite，未测异步资源或整个应用成本。

Job 历史工作集诊断使用 `job::schema::history::completed_history_index_cost`：设置 DEVER_TEST_JOB_DATABASE 为已停止负载的真实 SQLite 文件，DEVER_TEST_JOB_OUTPUT 为尚不存在的结果文件，再以 `cargo +1.95.0 test --locked --offline -p dever-runtime --all-features job::schema::history::completed_history_index_cost -- --exact --ignored --nocapture --test-threads=1` 执行。原文件只读，两个 VACUUM INTO 临时副本自动删除；正式 DDL 与原完整索引对照，记录查询计划、索引页及真实 claim/complete 的固定七轮耗时。这个探针只定位索引成本，不代替完整 Worker 或独立 Rust/Go 对照。

## 解析与类型检查

syntax 保存字节来源、扫描词法并构造定义节点。错误定义不生成占位函数；后续可辨认的有效定义保留，供语义检查与导航共同使用。数值原文在类型检查前不转浮点，字符串中的竖线不会被切成表格分隔符。

候选 CLI 使用本次构建产物，不替换系统版本：

```sh
cargo +1.95.0 build --locked --offline --release --bin dever
../target/next-cargo/release/dever fmt <source>
../target/next-cargo/release/dever check <source>
../target/next-cargo/release/dever run <source> --profile dev
../target/next-cargo/release/dever build <source> --profile release --output <new-file>
../target/next-cargo/release/dever inspect <source> --json
```

构建缓存位于 rust/target/generated，身份来自规范源码根和目标架构；函数体不进入缓存目录名。生成源码按稳定角色模块写出，内容相同不重写，过期文件只从自有清单删除。Cargo 管理锁和实际增量构建；首次生成的依赖必须来自核心锁中的同一版本，后续离线锁定构建。开发 profile 开启 incremental，发行 profile 保留 fat LTO/单 codegen unit/溢出检查。性能收益需由固定基线验证。

整数运算调用内联的运行库函数，直接使用 Rust 的 checked 操作；Decimal 使用现有 Decimal 上下文。失败继续沿用静态故障信息，保留 Dever 源码位置。

inspect 输出已保存文件的 SHA-256 和 UTF-16 范围，调用目标来自已检查程序；局部错误保留独立有效定义和诊断；文档绑定、领域 links 与插件已接入。按 --symbol 请求控制图，避免全项目索引重复构造全部流程。插件覆盖当前函数/rule/任务组合/顺序及并发 flow/基础 loop/handler/CMD，后续语言能力仍须同步接入。

HTTP client/request/closeClient 使用 Hyper legacy Client 管理复用，连接器只绑定固定来源、TLS 和真实连接许可；不自建连接队列或重试策略。协议执行器复用 Scope 的故障记录与任务跟踪，关闭和父边界退出会取消并等待后台协议工作。单次 send 与池请求共用 Request/Response 协议转换。open 返回 AsyncStream 正文，复用 Hyper Incoming、Bytes 切片和已有流的关闭责任；OwnedSemaphorePermit 随正文释放，错误只交付一次。PoolLimits 的 idle_ms 管空闲回收，chunk_bytes/read_ms 管下载块与单次读取时限；完整响应和流式响应共用头部验证。

## HTTP 依赖与适配边界

以下核对针对 Cargo.lock 中的 Hyper 1.11.1、hyper-util 0.1.20、h2 0.4.20、http-body-util 0.1.5、tokio-util 0.7.19、tokio-rustls 0.26.5 和 rustls 0.23.44。库已完成的协议工作不在适配层重复执行；剩余代码必须有下面列出的语言责任。

| 位置 / 行为 | 直接使用的库能力 | 剩余适配的用途 |
| --- | --- | --- |
| http/mod.rs：send、drive | Hyper handshake/send_request、Tokio timeout/select | 同一 future 驱动连接与响应，取消即释放；不额外派生无归属任务 |
| http/limits.rs | 标准整数转换、Duration、Instant | 在入口检查 Dever 声明的资源范围，内部使用 Checked |
| wire.rs：Origin、target、host | http::Uri、Authority、Method | 固定来源、禁止凭据和 fragment、origin-form 与 Host 一致性是语言 API 约束，解析器不代为执行 |
| wire.rs：header_values、http2_headers | HeaderName、HeaderValue::from_maybe_shared | 仅发送边界拒绝业务伪造帧头和非法 H2 头；Hyper 会剔除部分非法头，不能代替明确报错 |
| wire.rs：incoming | 原生 HeaderMap、Method、PathAndQuery、Authority | 传输入口验证一次目标和 Host；HTTP/2 复用 authority，保留重复 Host、凭据和来源不一致的拒绝。自动 API、认证与 Cookie 直接读取已验证的请求头 |
| wire.rs：response_head、response_headers、budget | h2 协议校验 | Dever 状态范围、响应/尾部 TE 禁止和字节预算；H1 max_buf_size 是缓冲限额，不是同一条头部预算合同 |
| wire.rs：body、response | Limited、BodyExt::collect、Full、StatusCode | 语言正文上限及禁止带正文的状态；不自建正文聚合器 |
| wire.rs：received | HeaderMap 遍历、Bytes、Vec::collect | 仅在交付 Dever Text/Bytes 头列表时转换，保留重复及非 UTF-8 值；自动 API 不再复制请求头列表 |
| http/server.rs | try_for_each_concurrent、Hyper serve_connection/graceful_shutdown、TlsAcceptor | 接入限额、监听器停止与取消的不同收尾责任，连接归属 Scope |
| http/service.rs | Tokio timeout、FutureExt::catch_unwind、serde_json | 请求错误隔离、原始原因日志、超时后的子任务排空；库不会替业务 handler 承担这些责任 |
| pool/mod.rs | Hyper legacy Client、TokioTimer、Semaphore | 固定 DNS、在途容量、关闭及归属；max_idle_per_host 只限空闲连接，不能替代总连接数或在途限制 |
| pool/connector.rs | TcpStream::connect、tokio-rustls、tokio-util::Either | Socket 仅随真实传输持有许可并提供 Hyper 连接元数据；已删除自定义 Transport trait |
| pool/download.rs | Incoming::frame、Bytes::split_to、stream::unfold、已有 AsyncStream | 分块时限、尾部校验、共享流关闭与许可释放；into_data_stream 会丢弃尾部，不能替代这些合同 |
| tls.rs | rustls 证书/密钥验证、TlsConnector::with_alpn | 单次 ALPN 直接共享配置，不再复制 ClientConfig；空服务证书链交给 rustls 拒绝。保留敏感错误脱敏与 H2 协商要求 |
| task/scope.rs：Protocol | TaskTracker、CancellationToken、Tokio spawn | 同时支持 client 局部关闭、父 Scope 排空和 panic 原因留存；裸 TokioExecutor 不提供这些责任 |
| emit/operations/io/http.rs、emit/types.rs | Rust 类型别名、直接调用运行库 | Header/Request/Response/StreamResponse 直接使用运行库类型，删除第二套结构和双向头列表转换；字段读取、更新及所有权规则不变。可序列化的 Limits 仍由通用 codec 生成，边界只传递标量配置 |
| `lib/dever/http.dv`：header | 发送边界的 HeaderName 负责名称规范化 | helper 只构造值，保留传入名称，已删除重复 text.lower |

资源性能对照使用 test/performance/http_resources.py 与独立 http_resource_reference.rs；覆盖单次请求、连接池和共享流下载，--previous-direct 指定修改前的单次请求产物，--previous 指定池/流产物目录。Rust 不依赖 Dever runtime，使用原生 Hyper Parts/Bytes，不人为复制头来放慢参考端。保留裸库 Rust、Go 和修改前 Dever，统一资源责任后仍单列表示与转换成本。HTTP 服务复用 http_server.py 的 --resource-reference。固定预热/轮次、完整字节核对、源码和二进制摘要见各次 results.json；性能结论以 [完成定义](../REMAINING.md) 的实测范围为准。

流式上传 openStream 复用 Hyper 的 Body 背压、Tokio 超时和已有 AsyncStream；上传完成、失败或响应关闭会关闭所属上传源。完整正文仍使用 Full，只有流式正文装箱。Live 与普通服务复用同一连接驱动和请求校验，start/write/finish 的单块队列只承担跨任务背压，正文持有真实路由 Task；未 finish、正文失败和取消保留原始错误与资源责任。SSE 复用 Live，只增加事件序列化和定时心跳。

公开 API 对照使用 `test/performance/http_server.py --automatic-api`。原生客户端在独立 CPU 上维持 32 个持久连接，逐条核对状态和完整响应；结果保留七轮吞吐、服务端 CPU、RSS 峰值与二进制字节数。固定 JSON 响应外层统一写出，业务数据仍由 Serde 写入同一预算；HTTP 直接发送字节，CMD 保留文本输出。

WebSocket 使用 tokio-tungstenite 0.30.0，握手、握手读取预算、消息帧与控制帧交给库。三种传输由 tokio-util::Either 静态分派，只有 TLS 状态装箱；不重新建立 Transport trait 或手写握手预算。共享会话的方向锁只管理同向顺序，协议短锁不跨 await；取消部分写入关闭传输。升级后的路由继续归连接 Scope，HTTP/1 协议完成后等待路由退出；路由取消会关闭已升级连接及其别名。库能力和语言边界的功能用例位于既有 HTTP 运行库与原生测试入口，性能仍进入 R6 集中验收。


## 数据、认证和 Job 运行库

Model 写入直接使用已证明的数值范围；没有转换或检查的可空字段不生成恒等 map/transpose，raw 文本不调用原样返回的规范化函数。Bytes 参数使用 bytes 库的拥有型 Vec 转换，独占缓冲直接移交，共享或静态输入由库处理。未知输入、自定义 SQL 输出、Float 有限值和 Decimal 存储精度仍在所属边界处理；性能验收范围见 [完成定义](../REMAINING.md)。

编译器为数据读写、事务、索引、外键和 `from`、`seed`、`drop` 迁移生成 Rust 代码。显式关系加载支持一层。下面说明这些操作如何使用连接池、事务和任务队列。

- 构建成本：下游包必须重新编译运行库里被 `.await` 的 `async fn` 状态机，泛型函数则每个调用点复制一份。Model 的 `query_one/query/query_owned` 因此只在调用点保留行解码（`One/Many`），租约、期限、取消与线程交接放进运行库的非泛型函数并返回装箱 Future，只编译一次；每条 SQL 多两次分配，同进程对照看不出耗时差异，release 构建的每个 Model 调用点开销约从 1.0 秒降到 0.6 秒。自动 API 的 `api::serve`/`serve_upload` 同样在入口把路由装箱，hyper、h2、tokio 服务栈只按固定类型在运行库编译一次，每个请求多一次装箱。新增运行库入口若会被每个调用点各自实例化（泛型 + `async`），按同样方式处理，不要把执行机制写成泛型。
- database：Database 持有成熟驱动连接池，Executor 独占租约，Context 按入口复用所属事务。SQL 使用静态双方言文本与驱动参数，行直接解码为具体类型；取消、未提交事务或连接故障不把连接归还为可复用。SQLite 建池沿用 deadpool 的惰性连接，首次 acquire 才实际打开文件；Model 启动结构核验会领取连接，不再额外预热借还一次。缺库、权限或打开错误在实际领取时上报，普通入口仍使用 mode=rw，不创建缺失文件。SQLite 路径编码直接使用 percent-encoding；每条 SQL 复用租约的取消标志和同一绝对截止时间，只交接已有 Scope worker 一次。取消后的租约不能继续使用，排空后再借出的连接已回滚。migrate_group 同时准备结构、seed 和历史；verify_schema 只核验，不执行 DDL。
- auth：authenticate 在签名、Provider、站点与时间验证后调用项目 verify，只有结果有效才建立 Verified。Access 绑定可信身份和对应物理库，授权读取实时角色与目录；全局目录与角色同库时由一次 SQL 判定，独立目录使用标量存在性查询，不为单个权限构造集合，不缓存授权结果。物理租户按既有权限键合同直接选择普通目录或 capability：`capability:` 前缀在租户库一次查询已注册能力及实时角色，再单独查询控制库组件状态；其余键先查控制目录及组件，再读实时角色。不试探其他目录，不把目录连接切入业务事务。角色写入在所属事务检查并锁定实际角色，保护 Owner；重复撤权幂等，缺失角色返回 404。initialize_owner 是显式管理接口，不覆盖业务同名角色。capability 注册/撤销及 grants 清理复用业务事务，撤销后重新注册不会恢复旧授权；Namespace 接收静态组件/领域；真实 HTTP/REST/Job 入口已绑定命名空间与实时受保护写权限。tenant::Directory 只打开现有、就绪且 schema 匹配的库，缓存有上限，不淘汰活动 Executor 持有的池。request 模块处理 Bearer/Cookie 与 Cookie 写请求的 Origin，不信任转发头。
- job：enqueue/claim/complete/fail 使用同一 Executor，入队可参与业务事务。队列领取和租约索引仅包含活跃状态，已完成/失败/阻塞记录继续保留，但不进入领取工作集；索引过滤和排序交给 SQLite/PostgreSQL。Worker 复用 Scope、Tokio 和 FuturesUnordered，按固定数量运行；领取时的连接直接移交处理器，业务与队列确认共同提交，同库连续任务复用已完成事务的连接，空闲或切换物理租户时归还池。失败或失租回滚；调度日期匹配使用 croner，数据库事务维护 cursor 与 occurrence 去重。PostgreSQL 心跳使用独立连接，失租取消并等待业务退出；SQLite 在既有 Scope 边界直接等待处理器，不再派生后立即等待一个 Task，租约在配置边界要求覆盖业务 timeout。超时和停止均先排空阻塞后代，再重试或返回。Claim::revalidate 直接类型化解码持久身份并重跑项目验证，生成的用户入口同时调用 Access 重新授权。

单实现 Port 在编译期绑定具体 Adapter，普通调用不经过分派器或生成的转发函数。有多个实现时，在启动配置的 `use` 中选择 `adapter/<实现名>.dv` 对应的实现，生成具体枚举和穷尽 match；只解码选中实现的私有 setting，借出具体配置给实现及辅助函数，仅派生任务或服务回调共享 Arc。所有实现进入调用图、类型、效果、失败与所有权分析，多输出分支只调用一次。配置选择直接复用 Serde，不自建注册表或备用路径；check/inspect/build 不读取配置秘密。实际用法见 ../LANGUAGE.md。

功能测试位于 test/rust/runtime/database、auth、job 和 test/rust/build/port、test/rust/build/database。SQLite 使用临时文件、真实池与驱动；PostgreSQL 17.11 已通过独立实库的 Model/迁移、系统 Job、实时权限和物理租户/并发撤权测试。跨租户 cron 组合覆盖 long Job、内嵌外部 Worker 与显式 Model 事务；超时组合核对已提交事务、原始超时原因、后续调用及所属入口关闭后的实际子进程退出。test/postgres.py 按用例建立独立数据库并关闭自己的实例，可用 --suite build --filter job:: 只运行 PostgreSQL Job 用例；测试中的物理租户库前缀也必须相互独立。新功能没有性能达标结论，旧有 HTTP 性能差距保留在 [完成定义](../REMAINING.md)。

授权的有界成本对照使用 `test/performance/auth.py --current <当前 release runtime 测试程序> --previous <修改前测试程序> --output <新目录>`；`--rust-reference` 可复用已核验源码、配置和锁的独立 Rust 程序。默认覆盖全局身份的同库及独立目录；`--tenant` 覆盖独立物理库的普通权限及 capability。每种均测允许与拒绝，固定一次预热和七轮交错，调用真实 SQLite 和正式 Access。该运行库探针不代表完整 Dever 应用、身份验证、租户选库或四方合同的性能验收。

Job 入队移交已编码 Json 的所有权，SQLite 阻塞操作接收其文本，不再复制整份载荷；持久合同、校验及事务责任仍在原边界。

队列领取直接交付 Worker 原本需要的 Arc<Claim>，处理与确认复用同一份不可变任务。SQLite 阻塞结果只移交共享句柄，确认不再复制 id/token；PostgreSQL 继续直接借用 SQL 参数。该调整不增加调度、缓存或配置入口；两批同场结果未证明稳定提速，完整验收仍见 [完成定义](../REMAINING.md)。

持久身份统一由 Claim::decode_execution 同步解码并核对物理租户。有 Provider 的路径继续由 revalidate 调用真实验证；无 Provider 的生成代码直接接受 System、拒绝 User，不建立永远失败的异步验证处理器。启动策略直接迭代声明，不物化临时列表；重试间隔使用标准库 saturating_pow，领取次数沿用队列表与 claim 建立的保证。

SQLite UUID 列直接使用 rusqlite 的固定数组解码，不分配中间 Vec；必填与可空列分别调用驱动对应类型，原始类型和长度错误继续传播。PostgreSQL 仍使用驱动的 UUID 类型并保留 NULL 错误分类。真实边界回归在 test/rust/runtime/database/uuid.rs 与 postgres.rs；uuid_column_cost 是显式 release 列成本探针，不替代完整 Model/事务验收。

持久 Job 对照由 `test/performance/job_build.py --compiler <候选编译器> --old-compiler <冻结编译器> --baseline-identity <R0身份文件> --output <新产物目录>` 构建；旧编译器摘要必须匹配原基线，不修改 bak。随后运行 `test/performance/job.py --artifacts <产物目录> --output <新测量目录>`，需要时用 `--current` 指定候选、`--intermediate` 保留前一候选，`--resource-reference` 加入逐 SQL 交接的独立 Rust。新构建只核验功能时使用 --functional-only，结果明确记录零计时样本。原轻量 Rust 始终保留；逐操作 Rust 和 Model 参考共用 `fixtures/sqlite_resource.rs.txt`，不链接 Dever。

对照固定一次预热和七轮，分别测入队、活跃键去重、Worker 消费并退出，检查真实业务行、回滚、租约恢复和 SIGTERM 收尾。源码、二进制身份和全部原始样本随结果保存；Worker 墙钟包含完成状态轮询及退出，不是单任务 p99。此负载仅覆盖 System Job，不能代替权限/租户、cron、外部 Worker 或整个语言的等功能验收。

逐操作 Job 参考在每个处理器结束后排空真实阻塞后代，再重查处理器截止时间；处理器错误、异步 panic 与清理故障均保留。单 worker 直接复用 TaskTracker，不另建调度层。真实 SQLite 用例验证取消后的事务回滚、后代清理超期、晚到 panic 和下一次工作能否继续。使用 `--resource-baseline` 同场保留原逐操作参考；旧参考的进程退出排空不代表这项逐 Job 责任，旧二进制及成绩仍单独保留。

类型检查器从 `data/<领域>.dv` 读取领域主表，从 `data/<主题>.dv` 读取其他表。记录与文件同名，编译器添加 `id`、`created_at` 和分页类型 `Page`。Model ID 生成 database::Id<来源身份>，按值传递；不同来源、普通 Int 和通用 Id 不能互换。入口一次验证正整数，内部传递不重复检查。ID 类型引用同样参与领域依赖分析。

Model CRUD、first/count/exists、分页、直接批量写入和字段及复合唯一键 upsert 已贯通检查器、静态参数化 SQL 与原生执行。无关联加载的单行 SQL 及分页 COUNT 直接交付 Option，不先分配 Vec 再取首行；SQLite RETURNING 在取行后继续驱动到语句结束，隐式提交失败必须上报。分页、关系与流沿用各自路径。字段规范化/默认值/长度/范围、生成 UUID、日历、Decimal(P,S) 精确存储和 Json 原文复用已有标量库；不生成动态业务记录或查询框架。命名数据库绑定生成具体配置字段和池字段，每库只准备所属 schema。global Model 与 Claims→Identity 的 verify 候选沿完整调用图限制为只读控制数据；HTTP 认证与可信租户入口已接入，global 数据保持控制库，普通 Model 按可信身份选库。

写入时复用参数、check/rule、Model 字段及数值默认值已有的范围证明；只有不能证明满足目标字段范围的输入才生成数值检查。自定义 SQL 的计算结果仍在输出边界建立约束，数据库自身的约束与事务处理继续保留。

游标按有无 after 选择两条静态参数化 SQL，后续页直接使用复合键条件，不把可选游标标志放进 OR；这让 SQLite 能从索引定位，避免深页重扫。Model 读取对照复用 `test/performance/model.py --reads --compiler <release CLI> --output <新目录>`，覆盖完整行的 OFFSET 页、游标和批量关系。确认批使用 `--artifacts <首批目录>/artifacts` 复用产物；`--previous`、`--resource-baseline` 保留修改前同场对照，`--argv0 model-read` 固定进程名称以控制参数布局。

轻量 Rust 参考只承担连接池、SQL 交接、取消和排空；`--resource-reference <程序>` 可同时加入带入口责任的独立 Rust。后者由 `model_build.build_resource` 使用 `reads.rs.txt`、`read_boundary=<已迁移夹具库>` 和相同 Chrono 依赖构建，独立核验三个 Model 声明及真实 catalog，读取同一配置，实施具名 JSON 解码和输出字节/值数/深度预算；不链接 Dever 运行库。测试同时检查结构篡改、输入拒绝和完整返回值，原轻量参考仍保留。Model 长度与规范化按 LANGUAGE 合同只在写入边界处理，不在游标查询重复验证。这个 SQLite 读取对照仍不覆盖命名 Dever 故障、完整权限、PostgreSQL 及所有 Model 操作，不能代替整个 Model 验收。

transaction flow 已生成真实 Context 调用；普通写 CMD 自动事务，long CMD 沿调用图要求显式事务。SQLite 原生测试覆盖提交/回滚、嵌套捕获后拒绝提交、分段提交、跨库拒绝、独立任务上下文以及缺库不创建。业务代码可以用 `result(data.get(id))` 处理读取错误。开启或提交事务失败，由入口报告；清理也失败时，保留原始错误并记录清理错误。用法见[语言参考](../LANGUAGE.md)。

Model 的建表与迁移元数据由同一字段合同生成，直接使用已有 Plan/migrate_group。from 保留旧列数据，seed 按完整非空唯一键只补缺，显式 drop 与不可改写的迁移历史共同检查；没有自建迁移器。SQLite 原生测试核验外键、复合键、字段重命名、新增默认值/UUID、NUL 文本长度、约束缩窄失败回滚与迁移历史篡改拒绝。PostgreSQL 已实测对应列、命名约束、事务回滚、精确 Decimal、游标、具名 SQL 和数据迁移；before/after 双方言数据迁移及参数化具名 SQL 已接入语言，SQL 词法、语法和遍历直接复用 sqlparser。迁移原子回滚、历史参数不可改、具名 SQL 类型/参数/行数及只读效果已有真实 SQLite 测试。

Job 的语言入口已接入 api 声明、事务 enqueue/enqueueAt、系统身份 worker 与 UTC schedule；代码生成直接调用现有队列运行库，普通业务与确认共用执行器。worker 使用 Tokio 信号处理并按 job.shutdown_ms 排空，配置和限制见 LANGUAGE.md。用户来源重跑 Provider/权限校验，固定 worker 轮询租户物理队列并发现运行中新开通的租户；api/worker/all 联合服务共用池和 Scope。

SQLite 处理器 future 由标准库 pin! 原地固定，超时组合只借用执行状态；没有新增调度层。SQLite 与 PostgreSQL 在处理器及其后代退出后重查截止时间，迟到成功不能提交事务。队列 error 保存实际合同拒绝、业务失败或运行故障原因；仅 SQLite 跨阻塞线程交接时复制这些文本，PostgreSQL 直接借用参数。实库迟到成功回归与队列故障原因核对位于 test/rust/runtime/job/worker.rs。

已绑定的处理器由 worker 共享，不要求处理器实现 Clone；每项 Job 只共享处理器句柄，不再次复制其捕获环境。执行器由 worker 槽位复用，消费步骤借用槽位并返回成功或失败；失败、失租、空闲和切租户的连接释放责任不变。Test 的 drain 使用同一消费步骤。当前同场对照仍未追平完整 System Rust，具体差距和保留的原始结果见 [REMAINING.md](../REMAINING.md)。

Job 的故障原因转换同时保留 Rust 的拥有型 String 与字面量 &str panic。实库回归核对两种故障的最终 dead 状态、事务回滚和持久原因；不增加捕获边界，也不把原始文本替换成通用成功或默认结果。

CLI 的 wire::run 复用同一故障转换，保留 String、字面量、I/O 错误及 Dever 源码位置，退出状态仍为失败。子进程回归核对入口最后输出的原因，避免被 panic hook 已打印的原文掩盖原因丢失。

Worker 切换租户前归还上一库的执行器，同租户连续任务继续复用连接。test/rust/build/job/tenants.rs 用单池预算执行两个租户的真实 cron，核对任务、去重记录、业务写入及退出；SQLite/PostgreSQL 均通过。池预算还须容纳真实并发使用的绑定，不能用该顺序测试推断 HTTP 并发容量。

HTTP 绑定使用 get/post/put/delete；public 匿名，authenticated 只认证，默认入口调用实时精确权限。生成程序以 api 启动监听，worker 启动队列，有两类入口时 all 共用数据库池运行二者；收到 SIGTERM 后停止接入并排空。Query 解码使用 serde_urlencoded，JSON 复用现有 wire；未知/重复/缺必填字段由同一参数合同拒绝。首批 HTTP、身份重验、Cookie Origin、写入回滚和用户 Job 已通过 SQLite 原生测试，租户路由、显式租户迁移/Owner/组件管理及动态队列已通过 SQLite/PostgreSQL 原生测试；业务身份、角色/capability、Session 签发与 REST owner 已贯通。REST 字段转换复用普通表达式检查器；公开响应直接投影，不要求业务 DTO/View。


## Test 与请求上下文

Test 的具体用法见 [语言说明](../LANGUAGE.md#项目测试)。编译器仅加载选中的 `test/<组件>/<领域>/<主题>.dv`，按原 Port 合同绑定本例 fake，并校验入口及 Job 处理器的可达外部边界。生产合同先检查，Test 不写入 dever.api。测试构建使用独立缓存身份与 testing feature；生产运行库不包含虚拟时钟分支或规则行追踪。

runner 每例建立临时工作目录、SQLite、专用配置和输出文件；失败或执行超时后回收进程，再执行后续用例。test/setting.json 仅允许显式 module/adapter 夹具，只移除本用例 fake 对应的 Adapter 配置，其余保留原始 JSON 交给既有配置解码器；数据库和队列配置由运行器拥有，不能改指业务实例。

业务时钟在每个测试进程开始时固定，advanceClock 只推进业务日期时间，真实睡眠和期限仍用 Tokio。drainJobs 使用生产 worker 的同一个 process 消费步骤及既有调度/队列操作，先释放用例当前执行器，再按上限处理已到期尝试，不复制事务、重试或确认逻辑。System 单租户 Test 不替代真实用户/租户 HTTP 与 PostgreSQL 测试。

自动 HTTP 入口仅在调用链需要元数据时建立 RequestContext，移入已经解析的 method/target/headers 并使用实际 socket 地址；子任务共享上下文。头名和值直接复用 Hyper 校验，只增加敏感头、协议所有权及响应预算的语言约束。响应头与 Cookie 同在成功提交后交付，失败不发送。Model 字段来源允许只读请求元数据，写响应头及非 HTTP 入口沿调用链拒绝。


## Package 与外部 Worker

Package 的读取、下载、解包、求解和发布集中在 compiler/package。PubGrub/node-semver 处理版本约束，ureq 负责 HTTPS，rawzip/flate2 负责 ZIP 与 CRC，tempfile 和文件系统原子发布负责缓存；不实现第二套解算器、HTTP 客户端或 ZIP 解压。配置与锁发布失败恢复原配置；缓存并发发布采用 NO_REPLACE，竞争失败核对胜出内容。

external exec 从 Port 展开具体签名，Worker 私有 setting 与多实现选择复用普通 Adapter。生成器直接使用既有 wire 编解码和范围检查；同一 Adapter 共享一份内嵌 ELF 与合同。运行库复用 Tokio LengthDelimitedCodec、任务 Scope、取消令牌、pidfd 与进程组回收；不重放业务调用。响应类型验证完成后才释放会话许可，非法输出回收进程后才返回。根入口持有空闲会话，真实请求的跟踪令牌归调用者，取消后的半帧仍由库解码器排空。

Worker 响应由 LengthDelimitedCodec 分帧，String 建立 UTF-8 保证，RawValue 定位载荷，具体输出由 Serde 解码。整帧预算和重复键在协议入口检查，输出字段、范围及错误身份由所属 Port 边界验证；协议层向生成解码传递普通 String，类型解码完成后才交还会话许可。真实半帧取消和非法输出回收测试见 test/rust/runtime/worker；显式 release 回包基准需要 DEVER_WORKER_BENCH_FIXTURE 指向既有 worker_fixture.rs.txt 编译产物，不能用该探针代替完整四方验收。

SDK 验证入口位于 test/external-sdk，Rust 构建测试先调用真实 inspect 生成 manifest，再执行 Python/JavaScript/Go SDK；C/C++ 使用单独的已锁定 yyjson 源码测试入口。SDK 环境准备和依赖见 ../sdk/README.md。

compiler/external 直接调用固定官方 Go、npm 和 uv，分别恢复原生锁；dever.lock 仅记录声明及锁文件摘要。DEVER_HOME 指定绝对缓存根，默认 ~/.dever。构建保持离线，Go 输出静态 Worker，npm/Python 打包自己的解释器、SDK、锁定依赖和运行资源。Package 源码使用包内原生锁，只在消费项目发布 receipt，不修改共享包缓存；共享入口或锁目录的依赖冲突在准备工具前拒绝。

动态依赖由 lddtree 收集；Python 标准库的 DT_NEEDED 中 ORIGIN 引用只补库缺少的相对展开。patchelf 0.18.0 负责 ELF 重写，--no-sort 保留 Node/BOLT Python 的原始程序头顺序，设置 $ORIGIN/lib 并预留解释器路径。运行时填入私有加载器路径后直接执行主 ELF，保留自派生所需的可执行文件身份，不运行自制 ELF 编辑器。静态 ELF 仍复用密封 memfd；资源目录归根 Scope，任务和 Worker 收尾后清理，清理错误沿原故障路径上报。x86_64 工具离线附件已有搬移与三生态构建验证；当前源码重打包、跨架构及真实 GPU 运算的验收状态见 [完成定义](../REMAINING.md)。
