//! 循环图保留拉取、每行短路、继续和耗尽出口，与源码使用同一行节点。

use super::*;

impl Builder<'_> {
    pub(super) fn iteration(
        &mut self,
        function: &Function,
        iteration: &Loop,
        start: usize,
        finish: Option<usize>,
    ) {
        let inputs = match &iteration.source {
            LoopSource::List(value)
            | LoopSource::Bytes(value)
            | LoopSource::Stream(value)
            | LoopSource::SyncStream(value) => {
                vec![value]
            }
            LoopSource::Range(start, end) => vec![start, end],
            LoopSource::Walk { seed, .. } => vec![seed],
        };
        let mut current = Some(start);
        for value in inputs {
            current = current.and_then(|from| self.expression(value, from, false));
        }
        if let Some(limit) = &iteration.parallel {
            current = current.and_then(|from| self.expression(limit, from, false));
            current = current.map(|from| {
                self.step(
                    from,
                    format!("并发容量 {}，只求值一次", self.text(limit.span)),
                    limit.span,
                )
            });
        }
        let cleanup =
            if let LoopSource::Stream(value) | LoopSource::SyncStream(value) = &iteration.source {
                let from = match current {
                    Some(from) => from,
                    None => return,
                };
                let guard = self.step(
                    from,
                    if matches!(iteration.source, LoopSource::SyncStream(_)) {
                        "单次消费；退出时关闭流及全部别名，保留外部文件"
                    } else {
                        "单次消费；退出时关闭流及全部别名，保留外部资源"
                    },
                    value.span,
                );
                current = Some(guard);
                let cleanup = self.node(
                    "step",
                    "关闭来源流，保留原失败、取消或运行故障",
                    Some(value.span),
                );
                self.propagate(cleanup);
                self.failure = Some(cleanup);
                Some(cleanup)
            } else {
                None
            };
        let cleanup = if let Some(limit) = &iteration.parallel {
            let cancel = self.node(
                "step",
                "停止拉取和提交，取消其余工作并等待资源释放；保留首个观察错误",
                Some(limit.span),
            );
            self.propagate(cancel);
            self.failure = Some(cancel);
            Some(cancel)
        } else {
            cleanup
        };
        let finish = if iteration.parallel.is_some() {
            finish.map(|finish| {
                let drain = self.node("join", "等待在途工作，按输入顺序交付剩余结果", None);
                self.edge(drain, finish, "全部完成");
                self.propagate(drain);
                drain
            })
        } else {
            finish
        };
        for row in &iteration.rows {
            for (name, value) in row.take.iter().map(|value| ("take", value)).chain(
                row.fold
                    .iter()
                    .map(|fold| (function.locals[fold.accumulator].name.as_str(), &fold.seed)),
            ) {
                current = current.and_then(|from| self.expression(value, from, false));
                if let Some(from) = current {
                    let node = self.node(
                        "step",
                        format!("初始化 {name}: {}", self.text(value.span)),
                        Some(value.span),
                    );
                    self.edge(from, node, "只求值一次");
                    current = Some(node);
                }
            }
        }
        let Some(from) = current else { return };
        let pull = self.node(
            "branch",
            if iteration.parallel.is_some() {
                "有空位才拉取；在途工作与待交付结果共用容量"
            } else {
                "全部行完成则停止，否则拉取下一元素"
            },
            Some(function.locals[iteration.item].span),
        );
        self.edge(from, pull, "来源只求值一次");
        if iteration.parallel.is_some() {
            self.edge(pull, cleanup.unwrap(), "取消或运行故障");
        }
        let (row_start, exhausted) = if let LoopSource::Walk { update, .. } = &iteration.source {
            let exhausted = self.node("step", "walk 结束", None);
            self.edge(pull, exhausted, "全部行完成");
            let advance = self.node("step", "推进 walk 状态", Some(update.span));
            self.edge(pull, advance, "仍有行未完成");
            let row_start = self.expression(update, advance, false).map(|from| {
                let branch = self.node("branch", "Walk 步进结果", Some(update.span));
                self.edge(from, branch, "");
                self.edge(branch, exhausted, "Done");
                let item = self.node("step", "保存 next_state，处理 item", Some(update.span));
                self.edge(branch, item, "Next");
                item
            });
            (row_start, exhausted)
        } else if let LoopSource::Stream(value) | LoopSource::SyncStream(value) = &iteration.source
        {
            let database = matches!(&value.value_type, Type::AsyncStream(item) if matches!(item.as_ref(), Type::Named(index) if self.program.definitions[*index].model.is_some()));
            let exhausted = self.node(
                "step",
                if database {
                    "关闭数据库游标，解除背压并归还连接"
                } else if matches!(iteration.source, LoopSource::SyncStream(_)) {
                    "关闭来源流，保留外部文件"
                } else {
                    "关闭来源流，保留外部资源"
                },
                Some(value.span),
            );
            self.edge(pull, exhausted, "全部行完成");
            let advance = self.node(
                "branch",
                if database {
                    "按需拉取下一条 Model 记录"
                } else if matches!(iteration.source, LoopSource::SyncStream(_)) {
                    "同步拉取文件流的下一元素"
                } else {
                    "挂起拉取流的下一元素"
                },
                Some(value.span),
            );
            self.edge(pull, advance, "仍有行未完成");
            self.edge(advance, exhausted, "流已结束");
            self.edge(advance, cleanup.unwrap(), "取消或运行故障");
            if database {
                self.edge(advance, cleanup.unwrap(), "数据库失败，默认传播");
            }
            let item = self.node(
                "step",
                "交付当前元素，同一次拉取分发给各行",
                Some(value.span),
            );
            self.edge(advance, item, "取得元素");
            (Some(item), exhausted)
        } else {
            (Some(pull), pull)
        };
        self.iteration_finish(function, iteration, exhausted, finish);
        let Some(mut from) = row_start else { return };
        if iteration.parallel.is_some() {
            let member = self.node("fork", "并发处理元素；同一元素内逐行执行", None);
            self.edge(from, member, "取得元素");
            from = member;
        }
        self.iteration_rows(iteration, from, pull);
    }

    fn iteration_finish(
        &mut self,
        function: &Function,
        iteration: &Loop,
        exhausted: usize,
        finish: Option<usize>,
    ) {
        if let Some(finish) = finish {
            let mut from = exhausted;
            for row in iteration.rows.iter().filter(|row| !row.sort.is_empty()) {
                let sorted = self.node(
                    "step",
                    format!(
                        "{}: 稳定排序{}",
                        function.signature.outputs[row.output.unwrap()].name,
                        if row.take.is_some() {
                            "，随后截取 take"
                        } else {
                            ""
                        }
                    ),
                    Some(row.span),
                );
                self.edge(
                    from,
                    sorted,
                    if from == exhausted {
                        "来源耗尽或全部完成"
                    } else {
                        ""
                    },
                );
                from = sorted;
            }
            self.edge(
                from,
                finish,
                if from == exhausted {
                    "来源耗尽或全部完成"
                } else {
                    "输出"
                },
            );
        }
    }

    fn iteration_rows(&mut self, iteration: &Loop, mut from: usize, pull: usize) {
        for row in &iteration.rows {
            let step = self.node("step", self.text(row.span), Some(row.span));
            let next = self.node("step", "下一输出行", None);
            if row.short_circuit() {
                let active = self.node("branch", "本行是否已完成", Some(row.span));
                self.edge(from, active, "");
                self.edge(active, next, "已完成，跳过");
                self.edge(active, step, "未完成");
            } else {
                self.edge(from, step, "");
            }
            let mut current = Some(step);
            for filter in &row.filters {
                current = current.and_then(|from| self.expression(&filter.value, from, false));
                if let Some(from) = current {
                    let condition = self.node(
                        "branch",
                        format!(
                            "{}: {}",
                            self.text(filter.value.span),
                            self.text(filter.condition.span)
                        ),
                        Some(filter.condition.span),
                    );
                    self.edge(from, condition, "过滤");
                    self.edge(condition, next, "不匹配，跳过本行");
                    let matched = self.node("step", "匹配", None);
                    self.edge(condition, matched, "匹配");
                    current = Some(matched);
                }
            }
            for key in &row.sort {
                current = current.and_then(|from| self.expression(&key.value, from, false));
                if let Some(from) = current {
                    let key_node = self.node(
                        "step",
                        format!(
                            "排序键: {} {}",
                            self.text(key.value.span),
                            if key.descending { "desc" } else { "asc" }
                        ),
                        Some(key.value.span),
                    );
                    self.edge(from, key_node, "先计算键");
                    current = Some(key_node);
                }
            }
            let result = current.and_then(|step| {
                row.value
                    .as_ref()
                    .map_or(Some(step), |value| self.expression(value, step, false))
            });
            if let Some(result) = result {
                if row.aggregate == Aggregate::Index {
                    let duplicate = self.node("branch", "index 键是否已存在", Some(row.span));
                    self.edge(result, duplicate, "计算键");
                    self.edge(duplicate, next, "首次出现，插入");
                    let failure = self.node(
                        "step",
                        "dever.collection.Error.DuplicateKey",
                        Some(row.span),
                    );
                    self.edge(duplicate, failure, "重复");
                    self.propagate(failure);
                } else if row.aggregate == Aggregate::FoldUntil {
                    let updated = self.node("step", "采用新的累积状态", Some(row.span));
                    let stop = self.node("branch", "stop 是否为 true", Some(row.span));
                    self.edge(result, updated, "更新成功");
                    self.edge(updated, stop, "随后判断停止");
                    self.edge(stop, next, "是，标记本行完成");
                    self.edge(stop, next, "否，本行继续累积");
                } else {
                    self.edge(result, next, "更新本行结果");
                }
            }
            from = next;
        }
        self.edge(
            from,
            pull,
            if iteration.parallel.is_some() {
                "按输入序交付后释放容量；继续"
            } else {
                "继续"
            },
        );
    }
}
