//! 派生前取得自有实参；任务内部仍按目标的真实借用合同直接调用。
use super::*;
use crate::compiler::emit::AppendCode;
mod selection;

impl Writer<'_> {
    pub(in crate::compiler::emit) fn task(
        &mut self,
        operation: TaskOp,
        arguments: &[Expression],
        span: Span,
        propagate: bool,
    ) {
        if let TaskOp::Run(_) = operation {
            self.spawn(operation, arguments, span);
            return;
        }
        if !matches!(
            operation,
            TaskOp::Parallel(_) | TaskOp::Blocking(_) | TaskOp::Wait(_) | TaskOp::Stop(_)
        ) {
            self.task_combination(operation, arguments, span, propagate);
            return;
        }
        let (target, stop) = match operation {
            TaskOp::Parallel(target) | TaskOp::Blocking(target) | TaskOp::Wait(target) => {
                (target, false)
            }
            TaskOp::Stop(target) => (target, true),
            _ => unreachable!(),
        };
        let fallible = !self.program.functions[target].failures.is_empty();
        let never = !stop
            && propagate
            && self.program.functions[target]
                .failure_summary
                .output
                .is_none();
        if never {
            self.put("{ let _ = ");
        }
        if matches!(operation, TaskOp::Parallel(_) | TaskOp::Blocking(_)) {
            self.spawn(operation, arguments, span);
        } else {
            if stop {
                self.put("match ");
            }
            self.put("(");
            self.expression(&arguments[0], true);
            self.put(if stop {
                ").stop().await"
            } else {
                ").wait().await"
            });
            self.task_fault(span);
            if stop {
                self.put(if fallible {
                    " { Some(value) => value, None => Ok(()) }"
                } else {
                    " { Some(()) | None => () }"
                });
            }
        }
        if propagate && fallible {
            self.put("?");
        }
        if never {
            self.put("; unreachable!(\"checked non-returning task\") }");
        }
    }

    fn spawn(&mut self, operation: TaskOp, arguments: &[Expression], span: Span) {
        let (target, group, worker) = match operation {
            TaskOp::Run(target) => (target, false, false),
            TaskOp::GroupRun(target) => (target, true, false),
            TaskOp::Parallel(target) | TaskOp::Blocking(target) => (target, false, true),
            _ => unreachable!(),
        };
        self.put("{ ");
        let mut inputs = Vec::new();
        for value in arguments {
            let input = self.temp();
            self.output.text.append_code(format_args!("let {input} = "));
            self.expression(value, true);
            self.put("; ");
            inputs.push(input);
        }
        let function = &self.program.functions[target];
        let blocking_task = !worker && function.effects.blocking;
        if function.effects.request {
            self.put("let request_context=std::sync::Arc::clone(request_context);");
        }
        if function.effects.identity {
            self.put("let identity = std::sync::Arc::clone(identity);");
        }
        if function.effects.session {
            self.put("let session = std::sync::Arc::clone(session);");
        }
        if function.effects.entry_namespace {
            self.put("let entry_namespace = *entry_namespace;");
        }
        if function.adapter_setting.is_some() {
            self.put("let adapter_setting = std::sync::Arc::clone(adapter_setting);");
        }
        if function.uses_settings {
            self.put("let settings = std::sync::Arc::clone(settings); ");
        }
        if function.effects.database {
            self.put("let database = database.clone(); ");
        }
        let direct = !group
            && !function.effects.request
            && !function.effects.identity
            && !function.effects.session
            && function.effects.suspends
            && !function.effects.scope()
            && !function.uses_settings
            && function.adapter_setting.is_none()
            && self.decisions[target]
                .parameters
                .iter()
                .all(|storage| *storage == Storage::Owned);
        if worker {
            self.put("task_scope.parallel(move || { ");
        } else if blocking_task {
            self.put("task_scope.spawn_blocking(move || { ");
        } else if function.effects.scope() {
            self.put("task_scope.spawn(move |scope| async move { let task_scope = &scope; ");
        } else if direct {
            self.put("task_scope.spawn_leaf(");
        } else {
            self.put("task_scope.spawn_leaf(async move { ");
        }
        if function.effects.database {
            self.put("let mut db_context = dever_runtime::database::Context::default(); ");
        }
        let wrap = group && function.failures.is_empty();
        if wrap {
            self.output.text.append_code(format_args!(
                "Ok::<_, {}>(",
                types::task_error(self.program)
            ));
        }
        self.output
            .text
            .append_code(format_args!("{}(", symbol(&function.signature.name)));
        if function.test_trace {
            self.put("&mut None,");
        }
        if function.effects.request {
            self.put("&request_context,");
        }
        if function.effects.identity {
            self.put("&identity,");
        }
        if function.effects.session {
            self.put("&session,");
        }
        if function.effects.entry_namespace {
            self.put("&entry_namespace,");
        }
        if function.effects.scope() {
            self.put("task_scope,");
        }
        if function.effects.database {
            self.put("&database, &mut db_context,");
        }
        if function.uses_settings {
            self.put("&settings,");
        }
        if function.adapter_setting.is_some() {
            self.put("&adapter_setting,");
        }
        for (index, input) in inputs.iter().enumerate() {
            if self.decisions[target].parameters[index] == Storage::Owned {
                self.put(input);
            } else {
                self.borrowed_value(
                    input,
                    &function.signature.inputs[index].kind,
                    Storage::Owned,
                );
            }
            self.put(",");
        }
        self.put(")");
        if !direct {
            if function.effects.suspends {
                self.put(".await");
            }
            if wrap {
                self.put(")");
            }
            self.put(" }");
        }
        self.put(")");
        if worker {
            self.put(".await");
        }
        if !group {
            self.task_fault(span);
        }
        self.put(" }");
    }

    fn task_fault(&mut self, span: Span) {
        self.put(".unwrap_or_else(|error| match error { dever_runtime::task::Error::Capacity => ");
        self.fault(span, "task capacity exhausted");
        self.put(", dever_runtime::task::Error::Cancelled => ");
        self.fault(span, "task cancelled");
        self.put(", dever_runtime::task::Error::InvalidTimeout => ");
        self.fault(
            span,
            "timeout duration must be positive and within clock range",
        );
        self.put(", dever_runtime::task::Error::InvalidGroupLimit => ");
        self.fault(span, "group limit must be within 1..65536");
        self.put(", dever_runtime::task::Error::GroupClosed => ");
        self.fault(span, "task group is closed after failure");
        self.put(" })");
    }
}
