//! result 只匹配已证明的业务失败；运行故障沿 Rust unwind 到入口。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn capture(&mut self, capture: &Capture) {
        let saved = self.prepared.clone();
        let boundary = matches!(&capture.call.kind, ExpressionKind::Call(target, _) if self.program.functions[*target].effects.tasks);
        if boundary {
            self.put("{ ");
            let ExpressionKind::Call(target, arguments) = &capture.call.kind else {
                unreachable!()
            };
            for (index, argument) in arguments.iter().enumerate() {
                if !self.prepared.contains_key(&std::ptr::from_ref(argument)) {
                    self.prepare(
                        argument,
                        self.decisions[*target].parameters[index],
                        &self.program.functions[*target].signature.inputs[index].kind,
                    );
                }
            }
        }
        self.put("match ");
        if boundary {
            self.put("task_scope.within(async |task_scope| { ");
        }
        let outputs = match &capture.call.kind {
            ExpressionKind::Call(target, arguments) => {
                self.call(*target, arguments, false);
                self.program.functions[*target].signature.outputs.len()
            }
            ExpressionKind::Builtin(Builtin::Task(op), arguments) => {
                self.task(*op, arguments, capture.call.span, false);
                op.output_target().map_or(0, |target| {
                    self.program.functions[target].signature.outputs.len()
                })
            }
            ExpressionKind::Builtin(
                Builtin::Database {
                    record,
                    error,
                    operation,
                    relations,
                },
                arguments,
            ) => {
                self.database(
                    *record,
                    *error,
                    operation.clone(),
                    relations,
                    arguments,
                    false,
                );
                1
            }
            ExpressionKind::Builtin(Builtin::JobStates { system, .. }, arguments) => {
                self.job_states(arguments, *system, false);
                1
            }
            ExpressionKind::Builtin(Builtin::Enqueue { job, mode, .. }, arguments) => {
                self.enqueue(*job, *mode, arguments, false);
                1
            }
            ExpressionKind::Builtin(Builtin::Json(JsonOp::Decode(error)), arguments) => {
                self.json_decode(arguments, &capture.call.value_type, *error);
                1
            }
            _ => unreachable!("checked captured call"),
        };
        if boundary {
            self.put(" }).await");
        }
        self.put(" { Ok(value) => ");
        self.put(&types::variant(
            self.program,
            capture.definition,
            capture.success,
        ));
        if outputs != 0 {
            self.put("(");
            for index in 0..outputs {
                if outputs == 1 {
                    self.put("value");
                } else {
                    self.output.text.append_code(format_args!("value.f{index}"));
                }
                self.put(",");
            }
            self.put(")");
        }
        self.put(",");
        for (failure, destination, wrapped) in &capture.errors {
            if let Failure::Api(error) = failure {
                let dest = types::variant(self.program, capture.definition, *destination);
                let error_type = symbol("dever.api.app.Error");
                self.output.text.append_code(format_args!(
                    "Err(Failure::Api(ApiError::{error:?})) => {dest}({error_type}::{error:?}),"
                ));
                continue;
            }
            let Failure::Choice(definition, variant) = failure else {
                unreachable!("checked nominal capture")
            };
            let Shape::Choice(variants) = &self.program.definitions[*definition].shape else {
                unreachable!()
            };
            self.output.text.append_code(format_args!(
                "Err(Failure::{}(",
                symbol(&self.program.definitions[*definition].name)
            ));
            self.put(&types::variant(self.program, *definition, *variant));
            if !variants[*variant].fields.is_empty() {
                self.put("(");
                for index in 0..variants[*variant].fields.len() {
                    self.output.text.append_code(format_args!("e{index},"));
                }
                self.put(")");
            }
            self.put(")) => ");
            self.put(&types::variant(
                self.program,
                capture.definition,
                *destination,
            ));
            if *wrapped {
                self.put("(");
                self.put(&types::variant(self.program, *definition, *variant));
            }
            if !variants[*variant].fields.is_empty() {
                self.put("(");
                for index in 0..variants[*variant].fields.len() {
                    self.output.text.append_code(format_args!("e{index},"));
                }
                self.put(")");
            }
            if *wrapped {
                self.put(")");
            }
            self.put(",");
        }
        // 共享错误枚举包含其他函数的分支；被捕获调用的失败集合已经静态核对。
        self.put("_ => unreachable!(\"checked failure set\") }");
        if boundary {
            self.put(" }");
        }
        self.prepared = saved;
    }
}
