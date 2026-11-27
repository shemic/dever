# 小 CMS：文章、分类与评论

本例使用数据模型和事务管理文章、分类与评论。前台可匿名阅读已发布的文章；后台 HTTP 入口需要配置身份 Provider。示例不提供管理网页或登录服务。[发布流程测试](test/content/article/publishing.dv)和[分类与评论测试](test/content/article/discussion.dv)使用临时 SQLite 数据库。

在项目目录执行 `dever check .` 和 `dever test .`；测试会隔离数据库，不读写示例 data。源码工作流见自动生成的 [link.md](module/content/article/link.md)。

## 基础 CRUD

普通文章数据模型配上 REST 入口，核心就是：

~~~dever
type Article {
  title: Text(1, 200)
  body: Text raw
}
~~~

~~~dever
rest data
~~~

常规 CRUD 直接使用 REST 绑定，无需编写转发流程。REST 的入口解码、字段约束、数据库操作和权限由既有能力承担；它仍需要真实身份配置，不是匿名接口。

## 有发布规则时才写 App

本例额外要求：只编辑和删除草稿，发布后可公开阅读，撤回后不再公开。因此文章使用明确业务入口，不能用无限制 replace 绕过这些规则。

- [data/cms.dv](module/content/article/data/article.dv)：文章类型、字段约束与默认值；分类和评论分别在 [category.dv](module/content/article/data/category.dv)、[comment.dv](module/content/article/data/comment.dv)。
- [manage.dv](module/content/article/api/admin/manage.dv)：后台 HTTP 绑定。
- [flow/cms.dv](module/content/article/flow/article.dv)：真正需要的文章业务。
- [browse.dv](module/content/article/api/front/browse.dv)：公开阅读和评论绑定。

后台入口绑定到本领域 App：

~~~dever
post create = app.create
put edit = app.edit
post publish = app.publish
post unpublish = app.unpublish
delete remove = app.remove
get list = app.list
~~~

## 请求怎么写

以下是接好真实认证后的请求合同。后台请求必须携带有效身份，并具有对应入口权限；本例业务 Test 不代替 HTTP 权限验收。

| 操作 | HTTP 路径 | 输入 |
| --- | --- | --- |
| 创建 | POST /content/article/admin/manage/create | JSON：title、body |
| 编辑 | PUT /content/article/admin/manage/edit | JSON：article_id、title、body |
| 发布 | POST /content/article/admin/manage/publish | JSON：article_id |
| 撤回 | POST /content/article/admin/manage/unpublish | JSON：article_id |
| 删除 | DELETE /content/article/admin/manage/remove | query：article_id |
| 后台列表 | GET /content/article/admin/manage/list | query：page |
| 公开列表 | GET /content/article/front/browse/list | query：page |
| 公开详情 | GET /content/article/front/browse/detail | query：article_id |
| 创建分类 | POST /content/article/admin/manage/createCategory | JSON：name |
| 设置分类 | PUT /content/article/admin/manage/assignCategory | JSON：article_id、category_id |
| 提交评论 | POST /content/article/front/browse/comment | JSON：article_id、author、body |
| 审核评论 | POST /content/article/admin/manage/moderate | JSON：comment_id、approve |
| 公开评论 | GET /content/article/front/browse/comments | query：target_id、page |

创建正文例如 {"title":"第一篇文章","body":"你好，Dever。"}。创建返回 Article，后续使用实际返回的 id；编辑、发布、撤回和删除成功时 data 为 null，不为返回整条记录额外查询。

## 保留什么，省掉什么

字段长度、标题规范化和默认值只在数据模型声明。状态条件与修改在同一条 SQL 中执行，未更新到记录则报 Conflict；公开详情未找到则报 NotFound。不先查询再重复检查，不吞错或自动重试。

两个合法编辑按最后一次成功写入生效，本例不提供协同编辑冲突检测。发布/撤回保留状态约束，失败回滚。

评论默认待审核，只能提交给已发布文章；审核通过后才公开。提交与撤回通过同一文章行的条件更新串行，撤回后不再公开评论。审核使用 rule 表，取批准或拒绝的状态；没有另建审核服务或转换层。

## 认证接入与验收边界

认证按 [当前身份与权限合同](../../../LANGUAGE.md) 接入真实账号、会话及 Provider。本例没有假 verify。运行前必须完成 admin 站点的 Provider、verify、登录和授权配置；缺失时明确拒绝启动，不能将受保护接口降为匿名。

当前 Test 已验证真实创建、字段规范化、草稿隐藏、编辑、发布、公开查询、撤回隐藏和删除，以及分类外键、评论默认状态、审核和撤回后的评论隐藏。仍需随真实认证环境验收后台匿名/越权拒绝、状态冲突和 HTTP 错误响应；数据库并发错误照常传播。
