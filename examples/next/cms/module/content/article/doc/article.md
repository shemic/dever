# 文章

## content.article.app.publish

只有草稿可以发布。条件更新与结果检查在同一个事务内完成；成功无业务输出，不为回传整条文章再查询一次。

## content.article.app.edit

仅编辑草稿。数据模型处理字段规范化和长度约束，业务不重复检查。本例采用最后一次成功写入生效，不提供多人编辑的版本冲突检测。

## content.article.app.browse

公开返回已发布文章，每页十条。后台完整列表绑定需要身份与角色权限的 HTTP GET。

## content.article.app.comment

只有已发布的文章可以评论，其他情况按不存在处理。在事务中以条件更新锁定文章，再写评论，避免检查发布状态后被并发撤回。评论默认待审核，不在公开列表中出现。`article_id` 是普通外键；自动关系不参与默认接口输出。

## content.article.app.moderate

审核只处理待审核的评论，决定由 `app.verdict` 的规则表选择，条件更新与结果检查在同一个事务内完成；已审核的评论再次审核按冲突处理。

## content.article.app.comments

公开返回已发布文章通过审核的评论，每页二十条，按创建时间升序。撤回后不再公开评论。

## content.article.app.createCategory

分类名称在数据模型中唯一，重复创建由数据库约束拒绝。

## content.article.app.assignCategory

把文章归入分类；文章不存在时按不存在处理。`category_id` 是普通外键，文章直接输出存储字段。
