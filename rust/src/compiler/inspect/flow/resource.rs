//! 任务与数据库的控制图保留各自的取消、失败和关系加载责任。
use super::*;

impl Builder<'_> {
    pub(super) fn task(
        &mut self,
        value: &Expression,
        operation: &TaskOp,
        fields: &[Expression],
        from: usize,
        captured: bool,
    ) -> Option<usize> {
        let mode = match operation {
            TaskOp::Run(_) => "派生任务，继续当前流程",
            TaskOp::Parallel(_) => "线程池执行纯计算，等待真实完成；取消后排空已启动工作",
            TaskOp::Blocking(_) => "线程池执行同步阻塞调用，等待真实完成；取消后排空已启动工作",
            TaskOp::Wait(_) | TaskOp::GroupWait => "消费任务，等待结果与后代释放",
            TaskOp::Stop(_) | TaskOp::GroupStop => "消费任务，取消并等待后代释放",
            TaskOp::Timeout { .. } => "限时等待；超时先取消并排空，再调用 fallback",
            TaskOp::Race(_) => "首个就绪结果胜出；取消并排空其他任务",
            TaskOp::Group => "创建有界任务组",
            TaskOp::GroupRun(_) => "等待组内空位，再派生任务",
        };
        let node = self.node(
            "call",
            format!("{mode} · {}", self.text(value.span)),
            Some(value.span),
        );
        if let TaskOp::Run(target)
        | TaskOp::GroupRun(target)
        | TaskOp::Parallel(target)
        | TaskOp::Blocking(target) = operation
        {
            self.flow.nodes[node].target = Some(
                self.program.functions[*target]
                    .as_ref()
                    .unwrap()
                    .signature
                    .label
                    .clone(),
            );
        }
        self.edge(from, node, "");
        let fault = self.node("end", "任务运行故障：收尾后退出", Some(value.span));
        self.edge(node, fault, "运行故障");
        if !captured
            && operation.targets(fields).iter().any(|target| {
                !self.program.functions[*target]
                    .as_ref()
                    .unwrap()
                    .failures
                    .is_empty()
            })
        {
            self.propagate(node);
        }
        if let TaskOp::Timeout { fallback, .. } = operation {
            let branch = self.node("branch", "任务完成还是期限到达", Some(value.span));
            self.edge(node, branch, "");
            let join = self.node("step", "交付选择结果", Some(value.span));
            self.edge(branch, join, "任务完成");
            let cleanup = self.node(
                "step",
                "取消并等待任务与后代释放；保留已完成失败",
                Some(value.span),
            );
            self.edge(branch, cleanup, "超时");
            let function = self.program.functions[*fallback].as_ref().unwrap();
            let fallback_node = self.node(
                "call",
                format!("fallback · {}", function.signature.label),
                Some(function.signature.span),
            );
            self.flow.nodes[fallback_node].target = Some(function.signature.label.clone());
            self.edge(cleanup, fallback_node, "收尾成功");
            self.edge(cleanup, fault, "运行故障");
            if !captured && !function.failures.is_empty() {
                self.propagate(fallback_node);
            }
            self.edge(fallback_node, join, "收尾后交付");
            return (captured || value.value_type != Type::Never).then_some(join);
        }
        (captured || value.value_type != Type::Never).then_some(node)
    }
    pub(super) fn database(
        &mut self,
        value: &Expression,
        record: usize,
        operation: &DatabaseOp,
        relations: &[usize],
        from: usize,
        captured: bool,
    ) -> usize {
        let node = self.node(
            "data",
            format!("数据库 · {}", self.text(value.span)),
            Some(value.span),
        );
        if let DatabaseOp::Sql { index, .. } = operation {
            let definition = &self.program.definitions[record];
            let query = &definition.model.as_ref().unwrap().sql[*index];
            self.flow.nodes[node].target = Some(format!(
                "{}.{}",
                definition.name.rsplit_once('.').unwrap().0,
                query.name
            ));
        }
        self.edge(from, node, "");
        if !captured {
            self.propagate(node);
        }
        let definition = &self.program.definitions[record];
        let mut last = node;
        if let Some(model) = &definition.model {
            let Shape::Record(model_fields) = &definition.shape else {
                unreachable!()
            };
            for &index in relations {
                let relation = &model.relations[index];
                let name = &model_fields[relation.field].name;
                let branch = self.node(
                    "branch",
                    format!("关系 {name} 是否有待加载的键"),
                    Some(value.span),
                );
                self.edge(last, branch, "成功");
                let query = self.node(
                    "data",
                    format!("批量读取 {name}；复用当前连接与事务"),
                    Some(value.span),
                );
                let loaded = self.node(
                    "step",
                    format!("{name} → Loaded；子关系保持 Unloaded"),
                    Some(value.span),
                );
                self.edge(branch, query, "有");
                self.edge(branch, loaded, "无，跳过查询");
                self.edge(query, loaded, "成功");
                if !captured {
                    self.propagate(query);
                }
                last = loaded;
            }
        }
        last
    }

    pub(super) fn http_serve(
        &mut self,
        value: &Expression,
        target: usize,
        tls: bool,
        mut from: usize,
    ) -> usize {
        let accepting = self.node(
            "branch",
            if tls {
                "接收 HTTPS 请求"
            } else {
                "接收 HTTP 请求"
            },
            Some(value.span),
        );
        self.edge(from, accepting, "");
        let function = self.program.functions[target]
            .as_ref()
            .expect("checked handler");
        let handler = self.node(
            "call",
            format!("请求处理 · {}", function.signature.label),
            Some(value.span),
        );
        self.flow.nodes[handler].target = Some(function.signature.label.clone());
        self.edge(accepting, handler, "合法请求");
        let rejected = self.node("step", "拒绝非法请求或正文超时", Some(value.span));
        self.edge(accepting, rejected, "400 / 408 / 413");
        self.edge(rejected, accepting, "继续接收");
        let response = self.node("step", "发送响应", Some(value.span));
        self.edge(handler, response, "成功");
        self.edge(response, accepting, "继续接收");
        let failed = self.node(
            "step",
            "记录原因并返回 500 / 503 / 504；释放本次任务",
            Some(value.span),
        );
        self.edge(handler, failed, "失败、故障或超时");
        self.edge(failed, accepting, "隔离本次请求");
        from = self.node("step", "停止接入，等待在途响应与后代释放", Some(value.span));
        self.edge(accepting, from, "监听器关闭");
        from
    }
}
