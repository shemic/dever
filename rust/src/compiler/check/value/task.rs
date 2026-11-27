//! 组合保持静态具名合同；Task/Group 只在 flow 步骤拥有和消费。
use super::Checker;
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::collections::BTreeSet;
mod affine;
pub(crate) use affine::check;

impl Checker<'_> {
    pub(super) fn task(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let invalid = || Diagnostic::new("C014", "invalid task operation arguments", span);
        let (op, values, kind) = match (name, arguments) {
            ("run", [call]) => {
                let (target, values) = self.task_call(call)?;
                (TaskOp::Run(target), values, Type::Task(target))
            }
            ("parallel", [call]) => {
                let (target, values) = self.task_call(call)?;
                if !self.functions[target].as_ref().unwrap().effects.pure() {
                    return Err(Diagnostic::new(
                        "C013",
                        "parallel requires a synchronous pure target",
                        call.span,
                    ));
                }
                (TaskOp::Parallel(target), values, self.task_output(target))
            }
            ("blocking", [call]) => {
                let (target, values) = self.task_call(call)?;
                let function = self.functions[target].as_ref().unwrap();
                let effects = function.effects;
                // 未绑定 handler 只检查签名；每个实际绑定仍须证明同步阻塞效果。
                if !matches!(function.body, Body::Contract)
                    && (!effects.blocking || effects.suspends || effects.tasks)
                {
                    return Err(Diagnostic::new(
                        "C013",
                        "blocking requires a known synchronous blocking target",
                        call.span,
                    ));
                }
                (TaskOp::Blocking(target), values, self.task_output(target))
            }
            ("group", [limit]) => (
                TaskOp::Group,
                vec![self.expression(limit, Some(&Type::Int))?],
                Type::Group(Vec::new()),
            ),
            ("run", [group, call]) => {
                let mut group = self.expression(group, None)?;
                let (Type::Group(targets), ExpressionKind::Variable(local)) =
                    (&mut group.value_type, &group.kind)
                else {
                    return Err(Diagnostic::new(
                        "C014",
                        "run requires a named Group",
                        group.span,
                    ));
                };
                let (target, mut values) = self.task_call(call)?;
                if !self.functions[target]
                    .as_ref()
                    .unwrap()
                    .signature
                    .outputs
                    .is_empty()
                {
                    return Err(Diagnostic::new(
                        "C014",
                        "Group members require zero outputs",
                        call.span,
                    ));
                }
                if !targets.contains(&target) {
                    targets.push(target);
                }
                self.locals[*local].kind = group.value_type.clone();
                values.insert(0, group);
                (TaskOp::GroupRun(target), values, Type::Unit)
            }
            ("wait" | "stop", [argument]) => {
                let task = self.expression(argument, None)?;
                match &task.value_type {
                    Type::Group(_) => (
                        if name == "wait" {
                            TaskOp::GroupWait
                        } else {
                            TaskOp::GroupStop
                        },
                        vec![task],
                        Type::Unit,
                    ),
                    Type::Task(target) => {
                        let target = *target;
                        if name == "stop"
                            && !self.functions[target]
                                .as_ref()
                                .unwrap()
                                .signature
                                .outputs
                                .is_empty()
                        {
                            return Err(Diagnostic::new(
                                "C014",
                                "stop requires a zero-output Task; use wait to receive outputs",
                                span,
                            ));
                        }
                        (
                            if name == "wait" {
                                TaskOp::Wait(target)
                            } else {
                                TaskOp::Stop(target)
                            },
                            vec![task],
                            self.task_output(target),
                        )
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "C014",
                            "wait/stop requires a Task or Group",
                            argument.span,
                        ));
                    }
                }
            }
            ("timeout", [argument, millis, fallback]) => {
                let task = self.expression(argument, None)?;
                let Type::Task(target) = task.value_type else {
                    return Err(invalid());
                };
                let millis = self.expression(millis, Some(&Type::Int))?;
                let edge = self.calls.by_span[&(self.caller, fallback.span)];
                let fallback_target = self.calls.edges[edge].target;
                if !self.functions[fallback_target]
                    .as_ref()
                    .unwrap()
                    .signature
                    .inputs
                    .is_empty()
                {
                    return Err(Diagnostic::new(
                        "C014",
                        "timeout fallback requires zero inputs",
                        fallback.span,
                    ));
                }
                self.task_same_outputs(target, fallback_target, span)?;
                (
                    TaskOp::Timeout {
                        target,
                        fallback: fallback_target,
                    },
                    vec![task, millis],
                    self.task_output(target),
                )
            }
            ("race", tasks) if tasks.len() >= 2 => {
                let values = tasks
                    .iter()
                    .map(|v| self.expression(v, None))
                    .collect::<Result<Vec<_>, _>>()?;
                let Type::Task(target) = values[0].value_type else {
                    return Err(invalid());
                };
                for task in &values[1..] {
                    let Type::Task(other) = task.value_type else {
                        return Err(invalid());
                    };
                    self.task_same_outputs(target, other, task.span)?;
                }
                (TaskOp::Race(target), values, self.task_output(target))
            }
            _ => return Err(invalid()),
        };
        Ok(self.task_value(op, values, kind, span, propagate))
    }

    fn task_value(
        &mut self,
        op: TaskOp,
        values: Vec<Expression>,
        kind: Type,
        span: Span,
        propagate: bool,
    ) -> Expression {
        let targets = op.targets(&values);
        if propagate {
            for target in &targets {
                let function = self.functions[*target].as_ref().unwrap();
                self.failures.extend(&function.failures);
                self.unknown_failures |= function.unknown_failures;
            }
        }
        let succeeds = |target: &usize| {
            self.functions[*target]
                .as_ref()
                .unwrap()
                .failure_summary
                .output
                .is_some()
        };
        let can_succeed = match op {
            TaskOp::GroupWait => targets.iter().all(succeeds),
            TaskOp::Parallel(_)
            | TaskOp::Blocking(_)
            | TaskOp::Wait(_)
            | TaskOp::Timeout { .. }
            | TaskOp::Race(_) => targets.iter().any(succeeds),
            _ => true,
        };
        let range = op.output_target().and_then(|target| {
            let outputs = &self.functions[target].as_ref().unwrap().signature.outputs;
            if let [field] = outputs.as_slice() {
                field.guaranteed_range()
            } else {
                None
            }
        });
        let mut value = Self::node(
            ExpressionKind::Builtin(Builtin::Task(op), values),
            if can_succeed { kind } else { Type::Never },
            span,
        );
        value.range = range;
        value
    }

    fn task_call(
        &mut self,
        call: &ast::Expression,
    ) -> Result<(usize, Vec<Expression>), Diagnostic> {
        let error = || {
            Diagnostic::new(
                "C014",
                "task execution requires a named function call",
                call.span,
            )
        };
        let ast::ExpressionKind::Call(_, arguments) = &call.kind else {
            return Err(error());
        };
        let edge = self
            .calls
            .by_span
            .get(&(self.caller, call.span))
            .ok_or_else(error)?;
        let target = self.calls.edges[*edge].target;
        let function = self.functions[target]
            .as_ref()
            .expect("checked task target");
        let send = |kind: &Type| {
            transferable(kind, &self.types.definitions, |index| {
                &self.functions[index].as_ref().unwrap().signature.outputs
            })
        };
        if function
            .signature
            .inputs
            .iter()
            .chain(&function.signature.outputs)
            .any(|field| !send(&field.kind))
            || function.failures.iter().any(|failure| {
                let Failure::Choice(index, variant) = failure else {
                    return false;
                };
                let Shape::Choice(variants) = &self.types.definitions[*index].shape else {
                    unreachable!("checked failure choice")
                };
                variants[*variant]
                    .fields
                    .iter()
                    .any(|field| !send(&field.kind))
            })
        {
            return Err(Diagnostic::new(
                "C014",
                "task inputs, outputs and failures cannot contain a synchronous Stream",
                call.span,
            ));
        }
        let ExpressionKind::Call(_, values) = self.call(target, arguments, call.span)?.kind else {
            unreachable!()
        };
        Ok((target, values))
    }

    fn task_output(&self, target: usize) -> Type {
        match self.functions[target]
            .as_ref()
            .unwrap()
            .signature
            .outputs
            .as_slice()
        {
            [] => Type::Unit,
            [field] => field.kind.clone(),
            _ => Type::Outputs(target),
        }
    }

    fn task_same_outputs(&self, target: usize, other: usize, span: Span) -> Result<(), Diagnostic> {
        let a = &self.functions[target].as_ref().unwrap().signature.outputs;
        let b = &self.functions[other].as_ref().unwrap().signature.outputs;
        if a.len() != b.len()
            || a.iter().zip(b).any(|(a, b)| {
                a.name != b.name || a.kind != b.kind || a.guaranteed_range() != b.guaranteed_range()
            })
        {
            return Err(Diagnostic::new(
                "C014",
                "task alternatives require identical named outputs, types and ranges",
                span,
            ));
        }
        Ok(())
    }
}
