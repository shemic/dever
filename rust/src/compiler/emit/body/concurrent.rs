//! 每个元素仍执行同一套行生成；异步闭包借用输入，不复制捕获值或派生来源任务。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn concurrent_loop(&mut self, iteration: &Loop, iterator: &str) {
        let function = &self.program.functions[self.index];
        let fallible = !function.failures.is_empty();
        let error = if fallible {
            "Failure"
        } else {
            "std::convert::Infallible"
        };
        self.output.text.append_code(format_args!(
            "dever_runtime::ordered_loop!({error}, parallel_limit as usize, async || {{\n"
        ));
        let outer_decimal = self.decimal;
        self.decimal = false;
        let body = self.output.text.len();
        let maps = self.output.mappings.len();
        self.loop_pull(iteration, iterator);
        let item_storage = if matches!(
            iteration.source,
            LoopSource::Walk { .. } | LoopSource::Stream(_)
        ) {
            Storage::Owned
        } else {
            self.decisions[self.index].locals[iteration.item]
        };
        self.output.text.append_code(format_args!(
            "Ok::<_, {error}>(Some(v{}))\n}}, async |v{}: {}| {{\n",
            iteration.item,
            iteration.item,
            types::name(
                &function.locals[iteration.item].kind,
                item_storage,
                self.program
            )
        ));
        self.decimal_scope(body, maps);
        if function.effects.database {
            self.put("let mut local_context=dever_runtime::database::Context::default(); let db_context=&mut local_context;\n");
        }
        self.decimal = false;
        let body = self.output.text.len();
        let maps = self.output.mappings.len();
        if matches!(
            iteration.source,
            LoopSource::Walk { .. } | LoopSource::Stream(_)
        ) {
            self.loop_item_borrow(iteration);
        }
        for (index, row) in iteration.rows.iter().enumerate() {
            if let Some(output) = row.output {
                if row.aggregate == Aggregate::List {
                    let Type::List(item) = &function.signature.outputs[output].kind else {
                        unreachable!()
                    };
                    let kind = types::name(item, Storage::Owned, self.program);
                    if row.filters.is_empty() {
                        self.output
                            .text
                            .append_code(format_args!("let a{index}: {kind};\n"));
                    } else {
                        self.output.text.append_code(format_args!(
                            "let mut a{index}: Option<{kind}> = None;\n"
                        ));
                    }
                } else {
                    self.output
                        .text
                        .append_code(format_args!("let mut a{index}: i64 = 0;\n"));
                }
            }
        }
        self.loop_rows(iteration, true);
        self.output
            .text
            .append_code(format_args!("Ok::<_, {error}>(("));
        for (index, row) in iteration.rows.iter().enumerate() {
            if row.output.is_some() {
                self.output.text.append_code(format_args!("a{index},"));
            }
        }
        self.put("))\n}, |(");
        self.decimal_scope(body, maps);
        self.decimal = outer_decimal;
        for (index, row) in iteration.rows.iter().enumerate() {
            if row.output.is_some() {
                self.output.text.append_code(format_args!("r{index},"));
            }
        }
        self.put(")| {\n");
        for (index, row) in iteration.rows.iter().enumerate() {
            if row.output.is_none() {
                continue;
            }
            if row.aggregate == Aggregate::List {
                if row.filters.is_empty() {
                    self.output
                        .text
                        .append_code(format_args!("a{index}.push(r{index});\n"));
                } else {
                    self.output.text.append_code(format_args!(
                        "if let Some(value) = r{index} {{ a{index}.push(value); }}\n"
                    ));
                }
            } else {
                self.output.text.append_code(format_args!(
                    "a{index} = a{index}.checked_add(r{index}).unwrap_or_else(|| "
                ));
                self.fault(row.span, "loop aggregate overflow");
                self.put(");\n");
            }
        }
        self.put(if fallible {
            "}).await?;\n"
        } else {
            "}).await.unwrap_or_else(|never| match never {});\n"
        });
    }
}
