//! 选择器只组合具体句柄；输出按已核对的具名字段转换，不装箱或再派生调度任务。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn task_combination(
        &mut self,
        op: TaskOp,
        arguments: &[Expression],
        span: Span,
        propagate: bool,
    ) {
        let targets = op.targets(arguments);
        let fallible = targets
            .iter()
            .any(|target| !self.program.functions[*target].failures.is_empty());
        let succeeds = |target: &usize| {
            self.program.functions[*target]
                .failure_summary
                .output
                .is_some()
        };
        let never = propagate
            && match op {
                TaskOp::GroupWait => !targets.iter().all(succeeds),
                TaskOp::Timeout { .. } | TaskOp::Race(_) => !targets.iter().any(succeeds),
                _ => false,
            };
        if never {
            self.put("{ let _ = ");
        }
        match op {
            TaskOp::Timeout { target, fallback } => {
                self.timeout(target, fallback, arguments, span, fallible)
            }
            TaskOp::Race(target) => self.race(target, arguments, span, fallible),
            TaskOp::Group => {
                self.put("dever_runtime::task::Group::new(task_scope, ");
                self.expression(&arguments[0], true);
                self.put(")");
                self.task_fault(span);
            }
            TaskOp::GroupRun(target) => {
                let saved = self.prepared.clone();
                self.put("{ ");
                for value in &arguments[1..] {
                    if !self.prepared.contains_key(&std::ptr::from_ref(value)) {
                        self.prepare(value, Storage::Owned, &value.value_type);
                    }
                }
                if let Some(name) = self
                    .prepared
                    .get(&std::ptr::from_ref(&arguments[0]))
                    .cloned()
                {
                    self.put(&name);
                } else {
                    let ExpressionKind::Variable(local) = arguments[0].kind else {
                        unreachable!()
                    };
                    self.output.text.append_code(format_args!("v{local}"));
                }
                self.put(".run(|| ");
                self.spawn(TaskOp::GroupRun(target), &arguments[1..], span);
                self.put(").await");
                self.task_fault(span);
                self.group_result(fallible);
                self.put(" }");
                self.prepared = saved;
            }
            TaskOp::GroupWait | TaskOp::GroupStop => {
                self.put("(");
                self.expression(&arguments[0], true);
                self.put(if op == TaskOp::GroupWait {
                    ").wait().await"
                } else {
                    ").stop().await"
                });
                self.task_fault(span);
                self.group_result(fallible);
            }
            _ => unreachable!(),
        }
        if propagate && fallible {
            self.put("?");
        }
        if never {
            self.put("; unreachable!(\"checked non-returning task\") }");
        }
    }

    fn group_result(&mut self, fallible: bool) {
        if !fallible {
            self.put(".unwrap_or_else(|_| unreachable!(\"checked infallible group members\"))");
        }
    }

    fn timeout(
        &mut self,
        target: usize,
        fallback: usize,
        arguments: &[Expression],
        span: Span,
        fallible: bool,
    ) {
        self.put("match (");
        self.expression(&arguments[0], true);
        self.put(").timeout(");
        self.expression(&arguments[1], true);
        self.put(").await");
        self.task_fault(span);
        self.put(" { dever_runtime::task::Timed::Ready(value) => ");
        self.selected_value(target, target, "value", fallible);
        self.put(", dever_runtime::task::Timed::Expired(value) => ");
        let source_fails = !self.program.functions[target].failures.is_empty();
        if source_fails {
            self.put("match value { Some(Err(error)) => Err(error), _ => ");
        }
        self.put("{ let value = ");
        let boundary = self.program.functions[fallback].effects.tasks;
        if boundary {
            self.put("task_scope.within(async |task_scope| { ");
        }
        self.call(fallback, &[], false);
        if boundary {
            self.put(" }).await");
        }
        self.put("; ");
        self.selected_value(fallback, target, "value", fallible);
        self.put(" }");
        if source_fails {
            self.put(" }");
        }
        self.put(" }");
    }

    fn race(&mut self, target: usize, arguments: &[Expression], span: Span, fallible: bool) {
        self.put("{ ");
        let mut names = Vec::new();
        for argument in arguments {
            let name = self.temp();
            self.output
                .text
                .append_code(format_args!("let mut {name} = "));
            self.expression(argument, true);
            self.put("; ");
            names.push(name);
        }
        self.put("let (winner, value) = std::future::poll_fn(|context| { ");
        for (index, (argument, name)) in arguments.iter().zip(&names).enumerate() {
            let Type::Task(source) = argument.value_type else {
                unreachable!()
            };
            self.output.text.append_code(format_args!("if let std::task::Poll::Ready(value) = std::future::Future::poll(std::pin::Pin::new(&mut {name}), context) {{ return std::task::Poll::Ready(({index}usize, value.map(|value| "));
            self.selected_value(source, target, "value", fallible);
            self.put("))); } ");
        }
        self.put("std::task::Poll::Pending }).await; ");
        for (index, name) in names.iter().enumerate() {
            self.output
                .text
                .append_code(format_args!("if winner != {index} {{ {name}.cancel(); }} "));
        }
        self.put("let mut cleanup = dever_runtime::task::Selection::new(task_scope); ");
        for (index, name) in names.iter().enumerate() {
            self.output.text.append_code(format_args!(
                "if winner != {index} {{ cleanup.join({name}).await; }} "
            ));
        }
        self.put(if fallible {
            "cleanup.finish(matches!(&value, Ok(Ok(_)))); value"
        } else {
            "cleanup.finish(value.is_ok()); value"
        });
        self.task_fault(span);
        self.put(" }");
    }

    fn selected_value(&mut self, source: usize, target: usize, value: &str, fallible: bool) {
        let source_fails = !self.program.functions[source].failures.is_empty();
        let fields = self.program.functions[target].signature.outputs.len();
        let convert = source != target && fields > 1;
        if source_fails && convert {
            self.output
                .text
                .append_code(format_args!("{value}.map(|value| "));
        } else if fallible && !source_fails {
            self.output.text.append_code(format_args!(
                "Ok::<_, {}>(",
                types::task_error(self.program)
            ));
        }
        if convert {
            self.output.text.append_code(format_args!(
                "Out_{} {{ ",
                symbol(&self.program.functions[target].signature.name)
            ));
            for index in 0..fields {
                self.output
                    .text
                    .append_code(format_args!("f{index}: {value}.f{index},"));
            }
            self.put(" }");
        } else {
            self.put(value);
        }
        if (source_fails && convert) || (fallible && !source_fails) {
            self.put(")");
        }
    }
}
