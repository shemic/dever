//! 普通语句与分支输出直接展开；仅有业务失败的函数返回 Result。

use super::*;
use crate::compiler::emit::AppendCode;

mod buffer;
mod bytes;
mod concurrent;
mod dispatch;
mod iteration;
mod parallel;
mod record;
mod source;

impl Writer<'_> {
    pub(super) fn function(&mut self, function: &Function) {
        self.output.text.append_code(format_args!(
            "pub {}fn {}(",
            if function.effects.suspends {
                "async "
            } else {
                ""
            },
            symbol(&function.signature.name)
        ));
        if function.test_trace {
            self.put("rule_trace:&mut Option<usize>,");
        }
        if function.effects.request {
            self.put("request_context: &std::sync::Arc<dever_runtime::api::RequestContext>,");
        }
        if function.effects.identity {
            self.put("identity: &std::sync::Arc<dever_runtime::auth::Verified>,");
        }
        if function.effects.session {
            self.put("session: &std::sync::Arc<dever_runtime::api::Session>,");
        }
        if function.effects.entry_namespace {
            self.put("entry_namespace: &dever_runtime::auth::Namespace,");
        }
        if function.effects.scope() {
            self.put("task_scope: &dever_runtime::task::Scope,");
        }
        if function.effects.database {
            self.put("database: &Databases, db_context: &mut dever_runtime::database::Context,");
        }
        if function.uses_settings {
            self.put("settings: &Settings,");
        }
        if let Some(index) = function.adapter_setting {
            let kind = types::name(
                &self.program.settings[index].field.kind,
                Storage::Owned,
                self.program,
            );
            let kind = if self.program.shared_settings(Some(index)) {
                format!("std::sync::Arc<{kind}>")
            } else {
                kind
            };
            self.output
                .text
                .append_code(format_args!("adapter_setting: &{kind},"));
        }
        for (index, field) in function.signature.inputs.iter().enumerate() {
            if index > 0 {
                self.put(", ");
            }
            self.output.text.append_code(format_args!(
                "v{index}: {}",
                types::name(
                    &field.kind,
                    self.decisions[self.index].parameters[index],
                    self.program
                )
            ));
        }
        self.put(") -> ");
        let output = types::output(function, self.program);
        if function.failures.is_empty() {
            self.put(&output);
        } else {
            self.output
                .text
                .append_code(format_args!("Result<{output}, Failure>"));
        }
        self.put(" {\n");
        for (i, field) in function.signature.inputs.iter().enumerate() {
            if let Some(contract) = field.input_contract() {
                if contract.text != TextMode::Raw {
                    self.output.text.append_code(format_args!("let v{i} = dever_runtime::value::text::normalize(v{i},dever_runtime::value::text::TextMode::{:?});\n",contract.text));
                }
                if let Some((min, max)) = contract.length {
                    self.output.text.append_code(format_args!("if !({min}..={max}).contains(&v{i}.chars().count()) {{ return Err(Failure::Api(ApiError::Invalid)); }}\n"));
                }
            }
        }
        if function.transaction && function.effects.database {
            self.put(
                "let transaction_owner = db_context.enter(); let transaction_result = async {\n",
            );
        }
        let body = self.output.text.len();
        let maps = self.output.mappings.len();
        match &function.body {
            Body::Contract => unreachable!("handler contracts are not emitted"),
            Body::Statements {
                statements,
                outputs,
                flow,
            } => {
                let byte_steps = self.byte_steps(statements, outputs, flow.as_deref());
                let mut start = 0;
                while start < statements.len() {
                    let end = flow
                        .as_ref()
                        .map_or(start + 1, |steps| FlowStep::end(steps, start));
                    if end > start + 1 {
                        self.parallel(&statements[start..end]);
                    } else if let Some(step) = byte_steps.get(&start) {
                        self.byte_statement(&statements[start], step);
                    } else {
                        self.statement(&statements[start]);
                    }
                    start = end;
                }
                if function.failure_summary.output.is_some() {
                    if !function.failures.is_empty() {
                        self.put("Ok(");
                    }
                    if outputs.len() > 1 {
                        self.output.text.append_code(format_args!(
                            "Out_{} {{",
                            symbol(&function.signature.name)
                        ));
                    }
                    if outputs.is_empty() {
                        self.put("()");
                    }
                    for (index, local) in outputs.iter().enumerate() {
                        if outputs.len() > 1 {
                            self.output.text.append_code(format_args!("f{index}: "));
                        }
                        self.local(*local, self.decisions[self.index].outputs[index]);
                        if outputs.len() > 1 {
                            self.put(",");
                        }
                    }
                    if outputs.len() > 1 {
                        self.put("}");
                    }
                    if !function.failures.is_empty() {
                        self.put(")");
                    }
                }
            }
            Body::Dispatch(dispatch) => self.dispatch(dispatch),
            Body::Rule(rows) => self.rules(rows, None),
            Body::Loop(iteration) => self.iteration(iteration, None),
        }
        if function.transaction && function.effects.database {
            self.put("\n}.await; finish_database(db_context,task_scope,transaction_owner,transaction_result).await\n");
        }
        self.put("\n}\n");
        self.decimal_scope(body, maps);
    }

    fn decimal_scope(&mut self, body: usize, maps: usize) {
        if self.decimal {
            let context = "let mut decimal_context = Decimal::context();\n";
            self.output.text.insert_str(body, context);
            for mapping in &mut self.output.mappings[maps..] {
                mapping.start += context.len();
                mapping.end += context.len();
            }
        }
    }

    fn statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Assign { local, value } => {
                let storage = self.decisions[self.index].locals[*local];
                if storage == Storage::Unused {
                    self.put("let _ = ");
                } else {
                    self.output.text.append_code(format_args!(
                        "let {}v{local}: {} = ",
                        if matches!(
                            self.program.functions[self.index].locals[*local].kind,
                            Type::Group(_)
                        ) {
                            "mut "
                        } else {
                            ""
                        },
                        types::name(
                            &self.program.functions[self.index].locals[*local].kind,
                            storage,
                            self.program
                        )
                    ));
                }
                self.expression(value, storage == Storage::Owned);
                self.put(";\n");
            }
            Statement::Action(value) => {
                self.expression(value, false);
                self.put(";\n");
            }
            Statement::Check { condition, error } => {
                self.put("if !(");
                self.expression(condition, false);
                self.put(") { return Err(");
                self.error(error);
                self.put("); }\n");
            }
            Statement::NonNull {
                value,
                local,
                error,
            } => {
                if self.decisions[self.index].locals[*local] == Storage::Unused {
                    self.put("if (");
                    self.expression(value, false);
                    self.put(").is_none() { return Err(");
                    self.error(error);
                    self.put("); }\n");
                    return;
                }
                let access = self.decisions[self.index].projections[local];
                let inner = &self.program.functions[self.index].locals[*local].kind;
                self.output.text.append_code(format_args!(
                    "let v{local}: {} = match ",
                    types::name(
                        inner,
                        self.decisions[self.index].locals[*local],
                        self.program
                    )
                ));
                self.expression(value, access == Access::Move || access == Access::Copy);
                self.put(" { Some(value) => ");
                if access == Access::Clone {
                    self.clone_borrow("value", inner);
                } else {
                    self.put("value");
                }
                self.put(", None => return Err(");
                self.error(error);
                self.put(") };\n");
            }
        }
    }

    pub(super) fn local(&mut self, local: usize, access: Access) {
        let text = format!("v{local}");
        let kind = &self.program.functions[self.index].locals[local].kind;
        let storage = self.decisions[self.index].locals[local];
        match access {
            Access::Copy | Access::Move => self.put(&text),
            Access::Borrow => self.borrowed_value(&text, kind, storage),
            Access::Clone if storage == Storage::Borrowed => self.clone_borrow(&text, kind),
            Access::Clone => self.output.text.append_code(format_args!("{text}.clone()")),
        }
    }

    pub(super) fn error(&mut self, value: &Expression) {
        match value.value_type {
            Type::ApiError => self.put("Failure::Api("),
            Type::Named(index) => self.output.text.append_code(format_args!(
                "Failure::{}(",
                symbol(&self.program.definitions[index].name)
            )),
            _ => unreachable!("checked failure type"),
        }
        self.expression(value, true);
        self.put(")");
    }
}
