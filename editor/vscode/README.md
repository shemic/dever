# Dever 源码与流程阅读

插件使用项目编译器的 inspect，提供定义、引用、双向调用层级、CodeLens、诊断、悬浮说明和可点击流程。Dever: Show Calls 显示当前能力的流程及调用关系，子调用可以原地展开、折叠。流程页先显示业务说明和流程图；入口未单独写说明时，使用它绑定的处理函数说明。展开「实现细节」可查看签名、调用关系与长节点原文。Dever: Open Domain Links 打开由 inspect --links 生成且仍有效的领域文档。

在 VS Code 设置 dever.command 为编译器的绝对路径数组；远程工作区使用远程主机可执行的路径。检查命令不经过 shell，不会自动安装或替换编译器。未信任工作区不能启动源码检查。

导航依据磁盘已保存内容及 SHA-256；未保存修改显示状态提示并拒绝旧位置跳转。局部错误时仍可导航独立有效定义。当前支持普通函数、rule、flow、loop、CMD、HTTP、Job 与具名 SQL；步骤种类、守卫失败出口和具体调用均来自已检查程序。loop 展示来源、take/累积状态初始化、过滤、排序键、每行短路、循环回边、稳定排序后截取及 index 重复键失败；foldUntil 先更新状态再判断 stop，结束本行后仍走向下一输出行。同步 walk 展示 Next/Done、状态推进和停止拉取；Bytes 来源沿用逐元素循环图。随包标准库函数可以按真实调用展开并跳转源码。并发任务和流展示实际分支、汇合、取消与资源释放路径。HTTP 入口展示站点、认证、可信租户选库、实时权限和事务成功/失败出口；Job 入队是单独的队列边，不画成同步调用。

在既有 dev 容器的 editor/vscode 目录中执行 npm run build。依赖由 package-lock.json 固定，构建产物位于 dist；不手工修改产物。测试命令为 npm test、npm run test:navigation、npm run test:flows。

高亮测试额外传入 --markdown-grammar <现有 VS Code Markdown grammar>；导航和流程测试设置 DEVER_TEST_BIN 为本次编译器。浏览器测试设置 DEVER_BROWSER_TOOLS 为已有 playwright-core、@sparticuz/chromium 的依赖目录，并加载该浏览器的动态库及字体配置。共享 dev 当前使用 /cache/node/manage-browser/native/lib 和 /tmp/fonts，对应 LD_LIBRARY_PATH、FONTCONFIG_PATH。测试调用真实编译器，并在真实浏览器中核对渲染、源码点击及子流程展开；VS Code API 边界使用替身。

插件没有第二套语言解析器、后台编译服务或拖拽改源码能力。流程图描述静态调用关系；实际请求的执行顺序需通过运行日志或追踪确认。

静态 handler 的阅读名称包含具体绑定，不显示编译器的生成摘要。相同源码的不同绑定分别展开实际目标；文档仍绑定原始完整函数名，只写一份。未绑定模板可导航到声明，不生成执行图。
