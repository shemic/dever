//! 并发图保留实参求值、分叉、汇合及取消出口；同一实参不重复展示成两次调用。
use super::*;

impl Builder<'_> {
    pub(super) fn parallel(
        &mut self,
        function: &Function,
        statements: &[Statement],
        steps: &[FlowStep],
        mut from: usize,
    ) -> Option<usize> {
        for statement in statements {
            if let ExpressionKind::Call(_, arguments) | ExpressionKind::Builtin(_, arguments) =
                &statement.value().operation().kind
            {
                for argument in arguments {
                    from = self.expression(argument, from, false)?;
                    from = self.step(
                        from,
                        format!("参数 · {}", self.text(argument.span)),
                        argument.span,
                    );
                    self.prepared.insert(std::ptr::from_ref(argument));
                }
            }
        }
        let fork = self.node(
            "step",
            format!("并发组 {}", steps[0].parallel.as_ref().unwrap()),
            Some(steps[0].span),
        );
        self.edge(from, fork, "实参按行序求值完成");
        let join = self.node(
            "step",
            "等待本组全部步骤成功",
            Some(steps.last().unwrap().span),
        );
        let outside_failure = self.failure.take();
        let mut completes = true;
        for (statement, step) in statements.iter().zip(steps) {
            let branch = self.node("step", "启动步骤", Some(step.span));
            self.edge(fork, branch, "并发推进");
            if let Some(end) = self.statement(function, statement, branch, Some(step)) {
                self.edge(end, join, "成功");
            } else {
                completes = false;
            }
        }
        let failure = self.failure.take();
        self.failure = outside_failure;
        if let Some(failure) = failure {
            self.flow.nodes[failure].kind = "step";
            self.flow.nodes[failure].label = "取消其余步骤，等待资源释放".into();
            self.flow.nodes[failure].site = Some(location(self.sources, steps[0].span));
            self.propagate(failure);
        }
        self.prepared.clear();
        completes.then_some(join)
    }
}
