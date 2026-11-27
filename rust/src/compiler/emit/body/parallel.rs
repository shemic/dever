//! 先计算实参，再组合直接 future；只读借用与必要复制由所有权分析确定。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn parallel(&mut self, statements: &[Statement]) {
        let mut suspends = false;
        for statement in statements {
            match &statement.value().operation().kind {
                ExpressionKind::Call(target, arguments) => {
                    suspends |= self.program.functions[*target].effects.suspends;
                    for (index, argument) in arguments.iter().enumerate() {
                        self.prepare(
                            argument,
                            self.decisions[*target].parameters[index],
                            &self.program.functions[*target].signature.inputs[index].kind,
                        );
                    }
                }
                ExpressionKind::Builtin(operation, arguments) => {
                    suspends |= matches!(operation, Builtin::Clock(ClockOp::Sleep) | Builtin::Database { .. } | Builtin::Enqueue{..} | Builtin::JobStates { .. } | Builtin::Authorization(_))
                        || matches!(operation, Builtin::Task(op) if !matches!(op, TaskOp::Run(_) | TaskOp::Group));
                    // 静态 SQL 由生成器直接写成字面量，不作为业务实参分配 String。
                    let static_sql = match operation {
                        Builtin::Database { operation: DatabaseOp::Page { .. } | DatabaseOp::PageItems, .. } => 2,
                        Builtin::Database { .. } => 1,
                        _ => 0,
                    };
                    for (index, argument) in arguments.iter().enumerate().skip(static_sql) {
                        let argument=if let ExpressionKind::Builtin(Builtin::ModelInput { .. },values)=&argument.kind { &values[0] } else {argument};
                        if matches!(operation, Builtin::Database { .. }) && matches!(argument.kind, ExpressionKind::Builtin(Builtin::ModelNow | Builtin::ModelUuid, _)) { continue; }
                        if matches!(operation, Builtin::Task(TaskOp::GroupRun(_))) && index == 0 {
                            let ExpressionKind::Variable(local) = argument.kind else { unreachable!() };
                            let name = self.temp();
                            self.output.text.append_code(format_args!("let {name} = &mut v{local};\n"));
                            self.prepared.insert(std::ptr::from_ref(argument), name);
                            continue;
                        }
                        self.prepare(
                            argument,
                            if operation.owns(index) {
                                Storage::Owned
                            } else {
                                Storage::Borrowed
                            },
                            &argument.value_type,
                        );
                    }
                }
                _ => statement.value().visit(&mut |value| {
                    let input = matches!(value.kind, ExpressionKind::Variable(_))
                        || matches!(&value.kind, ExpressionKind::Field(base, _) if matches!(base.kind, ExpressionKind::Variable(_)));
                    if input {
                        let storage = if self.decisions[self.index].reads[&value.span] == Access::Borrow { Storage::Borrowed } else { Storage::Owned };
                        self.prepare(value, storage, &value.value_type);
                    }
                    !input
                }),
            }
        }
        // 没有挂起的组保持直接调用，不为同步计算启动运行时或制造 future。
        if !suspends {
            for statement in statements {
                self.statement(statement);
            }
            self.prepared.clear();
            return;
        }
        self.put("let (");
        for statement in statements {
            if let Statement::Assign { local, .. } = statement
                && self.decisions[self.index].locals[*local] != Storage::Unused
            {
                self.output.text.append_code(format_args!(
                    "{}v{local},",
                    if matches!(
                        self.program.functions[self.index].locals[*local].kind,
                        Type::Group(_)
                    ) {
                        "mut "
                    } else {
                        ""
                    }
                ));
            } else {
                self.put("_,");
            }
        }
        let fallible = !self.program.functions[self.index].failures.is_empty();
        self.put(if fallible {
            ") = dever_runtime::task::try_join!(biased;"
        } else {
            ") = dever_runtime::task::join!(biased;"
        });
        let outer_decimal = self.decimal;
        for statement in statements {
            // 结果无需转换时直接交给 join，避免 async { call().await?; Ok(value) }。
            let keeps_result = matches!(statement, Statement::Assign { local, .. } if self.decisions[self.index].locals[*local] == Storage::Owned)
                || statement.value().value_type == Type::Unit;
            if let ExpressionKind::Call(target, arguments) = &statement.value().kind
                && keeps_result
                && statement.value().value_type != Type::Never
                && self.program.functions[*target].effects.suspends
                && !self.program.functions[*target].effects.database
                && fallible != self.program.functions[*target].failures.is_empty()
            {
                let start = self.output.text.len();
                self.invocation(*target, arguments);
                self.output.mappings.push(Mapping {
                    start,
                    end: self.output.text.len(),
                    source: statement.value().span,
                });
                self.put(",\n");
                continue;
            }
            self.put("async {\n");
            let database = match &statement.value().operation().kind {
                ExpressionKind::Builtin(
                    Builtin::Database { .. } | Builtin::Authorization(_),
                    _,
                ) => true,
                ExpressionKind::Call(target, _) => self.program.functions[*target].effects.database,
                _ => false,
            };
            if database {
                self.put("let mut local_context=dever_runtime::database::Context::default(); let db_context=&mut local_context;\n");
            }
            let body = self.output.text.len();
            let mappings = self.output.mappings.len();
            self.decimal = false;
            self.statement(statement);
            if fallible {
                self.put("Ok::<_, Failure>(");
            }
            if let Statement::Assign { local, .. } = statement
                && self.decisions[self.index].locals[*local] != Storage::Unused
            {
                self.output.text.append_code(format_args!("v{local}"));
            } else {
                self.put("()");
            }
            if fallible {
                self.put(")");
            }
            self.put("},\n");
            self.decimal_scope(body, mappings);
        }
        self.decimal = outer_decimal;
        self.put(if fallible { ")?;\n" } else { ");\n" });
        self.prepared.clear();
        if statements
            .iter()
            .any(|statement| statement.value().value_type == Type::Never)
        {
            self.put("unreachable!(\"checked non-returning parallel group\");\n");
        }
    }

    pub(in crate::compiler::emit) fn prepare(
        &mut self,
        argument: &Expression,
        storage: Storage,
        kind: &Type,
    ) {
        let owner = if self.decisions[self.index]
            .temporaries
            .contains(&std::ptr::from_ref(argument))
        {
            let owner = self.temp();
            self.output.text.append_code(format_args!("let {owner} = "));
            self.expression(argument, true);
            self.put(";\n");
            Some(owner)
        } else {
            None
        };
        let name = self.temp();
        self.output.text.append_code(format_args!(
            "let {name}: {} = ",
            types::name(kind, storage, self.program)
        ));
        if let Some(owner) = owner {
            self.borrowed_value(&owner, kind, Storage::Owned);
        } else {
            self.expression(argument, storage == Storage::Owned);
        }
        self.put(";\n");
        self.prepared.insert(std::ptr::from_ref(argument), name);
    }
}
