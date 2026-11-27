//! 阅读图直接来自已检查控制结构，节点保留源码；没有另一套流程执行模型。

mod expression;
mod iteration;
mod parallel;
mod resource;

use super::{Location, location};
use crate::compiler::{check::program::Analysis, model::*};
use crate::syntax::source::{Source, Span};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
pub struct Flow {
    pub symbol: usize,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Serialize)]
pub struct Node {
    pub kind: &'static str,
    pub label: String,
    pub site: Option<Location>,
    pub target: Option<String>,
}

#[derive(Serialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: &'static str,
}

pub(super) fn build(
    program: &Analysis,
    sources: &[Source],
    selected: &BTreeSet<usize>,
) -> Vec<Flow> {
    let mut flows = Vec::new();
    for &id in selected {
        if id >= program.concrete && id < program.generated_start {
            continue;
        }
        let Some(Some(function)) = program.functions.get(id) else {
            continue;
        };
        let mut builder = Builder {
            program,
            sources,
            flow: Flow {
                symbol: id,
                nodes: Vec::new(),
                edges: Vec::new(),
            },
            failure: None,
            prepared: Default::default(),
        };
        let start = builder.node(
            if function.transaction {
                "transaction"
            } else {
                "end"
            },
            &function.signature.label,
            Some(function.signature.span),
        );
        if function.transaction {
            builder.flow.nodes[start].label.insert_str(0, "事务 · ");
        }
        let finish = function
            .failure_summary
            .output
            .is_some()
            .then(|| builder.node("end", "返回结果", None));
        match &function.body {
            Body::Loop(iteration) => builder.iteration(function, iteration, start, finish),
            Body::Contract => unreachable!("abstract handler"),
            Body::Dispatch(dispatch) => {
                let branch = builder.node(
                    "branch",
                    "按启动配置选择实现",
                    Some(function.signature.span),
                );
                builder.edge(start, branch, "");
                for variant in &dispatch.variants {
                    let ExpressionKind::Call(target, _) = variant.call.kind else {
                        unreachable!()
                    };
                    let candidate = program.functions[target].as_ref().unwrap();
                    let choice = builder.node("call", &variant.name, Some(variant.call.span));
                    builder.flow.nodes[choice].target = Some(candidate.signature.label.clone());
                    builder.edge(branch, choice, "选中");
                    if !candidate.failures.is_empty() {
                        builder.propagate(choice);
                    }
                    if candidate.failure_summary.output.is_some()
                        && let Some(finish) = finish
                    {
                        builder.edge(choice, finish, "");
                    }
                }
            }
            Body::Statements {
                statements, flow, ..
            } => {
                let mut current = Some(start);
                let mut start = 0;
                while start < statements.len() {
                    let Some(from) = current else {
                        break;
                    };
                    let end = flow
                        .as_ref()
                        .map_or(start + 1, |steps| FlowStep::end(steps, start));
                    current = if end > start + 1 {
                        builder.parallel(
                            function,
                            &statements[start..end],
                            &flow.as_ref().unwrap()[start..end],
                            from,
                        )
                    } else {
                        builder.statement(
                            function,
                            &statements[start],
                            from,
                            flow.as_ref().map(|steps| &steps[start]),
                        )
                    };
                    start = end;
                }
                if let (Some(current), Some(finish)) = (current, finish) {
                    builder.edge(current, finish, "");
                }
            }
            Body::Rule(rows) => {
                builder.rules(
                    rows,
                    function.signature.inputs.iter().map(|f| f.name.as_str()),
                    &function.signature.outputs,
                    function.signature.span,
                    start,
                    finish,
                );
            }
        }
        if function.transaction && function.effects.database {
            builder.transaction_end(function.signature.span, start, finish);
        }
        flows.push(builder.flow);
    }
    flows
}

struct Builder<'a> {
    program: &'a Analysis,
    sources: &'a [Source],
    flow: Flow,
    failure: Option<usize>,
    prepared: std::collections::HashSet<*const Expression>,
}

impl Builder<'_> {
    fn transaction_end(&mut self, span: Span, start: usize, finish: Option<usize>) {
        let failed = self.node("end", "传播原错误；附加清理故障单独记录", Some(span));
        let rollback = match self.failure {
            Some(node) => node,
            None => self.node("transaction", "", Some(span)),
        };
        self.flow.nodes[rollback].kind = "transaction";
        self.flow.nodes[rollback].label = "标记事务失败：外层回滚；嵌套交回外层".into();
        self.flow.nodes[rollback].site = Some(location(self.sources, span));
        self.edge(rollback, failed, "保留原错");
        self.edge(start, rollback, "取消，释放事务连接");
        if let Some(finish) = finish {
            self.flow.nodes[finish].kind = "transaction";
            self.flow.nodes[finish].label = "事务收尾：外层检查并提交；嵌套交回外层".into();
            self.flow.nodes[finish].site = Some(location(self.sources, span));
            let output = self.node("end", "返回结果", None);
            self.edge(finish, output, "成功");
            self.edge(finish, failed, "提交或收尾失败");
        }
    }

    fn node(&mut self, kind: &'static str, label: impl Into<String>, span: Option<Span>) -> usize {
        let id = self.flow.nodes.len();
        self.flow.nodes.push(Node {
            kind,
            label: label.into(),
            site: span.map(|span| location(self.sources, span)),
            target: None,
        });
        id
    }

    fn edge(&mut self, from: usize, to: usize, label: &'static str) {
        self.flow.edges.push(Edge { from, to, label });
    }

    fn step(&mut self, from: usize, label: impl Into<String>, span: Span) -> usize {
        let node = self.node("step", label, Some(span));
        self.edge(from, node, "");
        node
    }

    fn propagate(&mut self, from: usize) {
        let failure = match self.failure {
            Some(node) => node,
            None => {
                let node = self.node("end", "传播原错误", None);
                self.failure = Some(node);
                node
            }
        };
        self.edge(from, failure, "失败");
    }

    fn text(&self, span: Span) -> String {
        self.sources[span.source].text[span.start..span.end]
            .trim()
            .into()
    }

    fn statement(
        &mut self,
        function: &Function,
        statement: &Statement,
        from: usize,
        step: Option<&FlowStep>,
    ) -> Option<usize> {
        let label = |text: String| match step {
            Some(step) => format!("{} · {text}", step.kind.name()),
            None => text,
        };
        let site = |span| step.map_or(span, |step| step.span);
        match statement {
            Statement::Assign { local, value } => {
                let from = self.expression(value, from, false)?;
                Some(self.step(
                    from,
                    label(format!(
                        "{} = {}",
                        function.locals[*local].name,
                        self.text(value.span)
                    )),
                    site(value.span),
                ))
            }
            Statement::Action(value) => {
                let next = self.expression(value, from, false)?;
                if let Some(step) = step {
                    if next == from {
                        return Some(self.step(from, label(self.text(value.span)), step.span));
                    }
                    self.flow.nodes[next].label = label(self.flow.nodes[next].label.clone());
                    self.flow.nodes[next].site = Some(location(self.sources, step.span));
                }
                Some(next)
            }
            Statement::Check { condition, error } => {
                let from = self.expression(condition, from, false)?;
                Some(self.check(
                    from,
                    label(self.text(condition.span)),
                    site(condition.span),
                    error,
                ))
            }
            Statement::NonNull { value, error, .. } => {
                let from = self.expression(value, from, false)?;
                Some(self.check(
                    from,
                    label(format!("{} != null", self.text(value.span))),
                    site(value.span),
                    error,
                ))
            }
        }
    }

    fn check(&mut self, from: usize, label: String, span: Span, error: &Expression) -> usize {
        let branch = self.node("branch", label, Some(span));
        self.edge(from, branch, "");
        let passed = self.node("step", "校验通过", None);
        self.edge(branch, passed, "成立");
        let rejected = self.node("step", self.text(error.span), Some(error.span));
        self.edge(branch, rejected, "不成立");
        if let Some(from) = self.expression(error, rejected, false) {
            self.propagate(from);
        }
        passed
    }
}

impl Builder<'_> {
    fn rules<'a>(
        &mut self,
        rows: &[RuleRow],
        inputs: impl Iterator<Item = &'a str> + Clone,
        outputs: &[Field],
        span: Span,
        start: usize,
        finish: Option<usize>,
    ) {
        let branch = self.node("branch", "按输入选择唯一规则行", Some(span));
        self.edge(start, branch, "");
        for row in rows {
            let conditions = row
                .conditions
                .iter()
                .zip(inputs.clone())
                .filter(|(condition, _)| {
                    !matches!(condition.alternatives.as_slice(), [Pattern::Any])
                })
                .map(|(condition, input)| format!("{}: {}", input, self.text(condition.span)))
                .collect::<Vec<_>>()
                .join(" 且 ");
            let conditions = if conditions.is_empty() {
                "任意输入".into()
            } else {
                conditions
            };
            let label = match &row.name {
                Some(name) => format!("{name} · {conditions}"),
                None => conditions,
            };
            let choice = self.node("step", label, Some(row.span));
            self.edge(branch, choice, "匹配");
            let mut current = Some(choice);
            for (column, value) in row.results.iter().enumerate() {
                current = current.and_then(|from| self.expression(value, from, false));
                if let Some(from) = current {
                    let label = outputs
                        .get(column)
                        .map(|output| format!("{} = {}", output.name, self.text(value.span)))
                        .unwrap_or_else(|| self.text(value.span));
                    current = Some(self.step(from, label, value.span));
                }
            }
            if let (Some(current), Some(finish)) = (current, finish) {
                self.edge(current, finish, "");
            }
        }
    }
}
