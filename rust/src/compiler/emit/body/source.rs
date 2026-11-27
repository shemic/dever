//! 来源只初始化一次；walk 在每次拉取时直接调用 next，不分配队列或包装任务。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(in crate::compiler::emit) fn entry_projection(
        &mut self,
        target: usize,
        arguments: &[Expression],
    ) -> bool {
        let [argument] = arguments else { return false };
        let ExpressionKind::Builtin(Builtin::Entries, values) = &argument.kind else {
            return false;
        };
        let ExpressionKind::Variable(local) = values[0].kind else {
            return false;
        };
        if self.decisions[self.index].reads.get(&values[0].span) != Some(&Access::Clone) {
            return false;
        }
        let function = &self.program.functions[target];
        let Body::Loop(iteration) = &function.body else {
            return false;
        };
        let LoopSource::List(source) = &iteration.source else {
            return false;
        };
        let [row] = iteration.rows.as_slice() else {
            return false;
        };
        if function.signature.inputs.len() != 1
            || function.signature.outputs.len() != 1
            || function.test_trace
            || function.adapter_setting.is_some()
            || !function.effects.pure()
            || !function.failures.is_empty()
            || !matches!(source.kind, ExpressionKind::Variable(0))
            || iteration.parallel.is_some()
            || row.aggregate != Aggregate::List
            || !row.filters.is_empty()
            || !row.sort.is_empty()
            || row.take.is_some()
        {
            return false;
        }
        let Some(value) = &row.value else {
            return false;
        };
        let ExpressionKind::Field(base, field) = &value.kind else {
            return false;
        };
        if !matches!(base.kind, ExpressionKind::Variable(item) if item == iteration.item) {
            return false;
        }
        // 只投影条目字段时直接借用 IndexMap；无需先复制哈希表和物化条目列表。
        self.put("(");
        self.local(local, Access::Borrow);
        let field = if *field == 0 { "key" } else { "value" };
        self.output
            .text
            .append_code(format_args!(").iter().map(|(key, value)| "));
        if ownership::copy(&value.value_type, self.program) {
            self.output.text.append_code(format_args!("*{field}"));
        } else {
            self.output
                .text
                .append_code(format_args!("{field}.clone()"));
        }
        self.put(").collect::<Vec<_>>()");
        true
    }

    pub(super) fn loop_source(&mut self, iteration: &Loop, source: &str, iterator: &str) -> bool {
        let item = iteration.item;
        let kind = &self.program.functions[self.index].locals[item].kind;
        let storage = self.decisions[self.index].locals[item];
        match &iteration.source {
            LoopSource::Stream(value) | LoopSource::SyncStream(value) => {
                if value.value_type == Type::Never {
                    self.expression(value, false);
                    self.put(";\n");
                    return false;
                }
                self.output
                    .text
                    .append_code(format_args!("let {source} = "));
                self.expression(value, false);
                self.output.text.append_code(format_args!("; let _{source}_close = {source}.close_on_drop(); let {iterator} = &{source};\n"));
            }
            LoopSource::Bytes(value) => {
                if value.value_type == Type::Never {
                    self.expression(value, false);
                    self.put(";\n");
                    return false;
                }
                self.output
                    .text
                    .append_code(format_args!("let {source} = "));
                self.expression(value, false);
                self.output.text.append_code(format_args!(
                    "; let mut {iterator} = {source}.iter().copied().map(i64::from);\n"
                ));
            }
            LoopSource::List(value) => {
                if let Some(map) = ownership::entry_source(value, self.program) {
                    self.output
                        .text
                        .append_code(format_args!("let {source} = "));
                    self.expression(map, false);
                    self.output.text.append_code(format_args!("; let mut {iterator} = {source}.iter().map(|(key,value)| dever_runtime::collection::MapEntry {{ f0:*key, f1:*value }});\n"));
                    return true;
                }
                if value.value_type == Type::Never {
                    self.expression(value, false);
                    self.put(";\n");
                    return false;
                }
                let owned = storage == Storage::Owned && !ownership::copy(kind, self.program);
                self.output
                    .text
                    .append_code(format_args!("let {source} = "));
                self.expression(value, owned);
                self.output.text.append_code(format_args!(
                    "; let mut {iterator} = {source}.{}()",
                    if owned { "into_iter" } else { "iter" }
                ));
                if !owned && ownership::copy(kind, self.program) {
                    self.put(".copied()");
                }
                self.put(";\n");
            }
            LoopSource::Range(start, end) => {
                if start.value_type == Type::Never {
                    self.expression(start, false);
                    self.put(";\n");
                    return false;
                }
                self.output
                    .text
                    .append_code(format_args!("let {source} = "));
                self.expression(start, false);
                self.put(";\n");
                if end.value_type == Type::Never {
                    self.expression(end, false);
                    self.put(";\n");
                    return false;
                }
                self.output
                    .text
                    .append_code(format_args!("let mut {iterator} = {source}..("));
                self.expression(end, false);
                self.put(");\n");
            }
            LoopSource::Walk { seed, state, .. } => {
                if seed.value_type == Type::Never {
                    self.expression(seed, false);
                    self.put(";\n");
                    return false;
                }
                let slotted = iteration.parallel.is_some()
                    && !ownership::copy(&seed.value_type, self.program);
                if slotted {
                    self.output
                        .text
                        .append_code(format_args!("let mut s{state} = Some("));
                } else {
                    self.output
                        .text
                        .append_code(format_args!("let mut v{state} = "));
                }
                self.expression(seed, true);
                self.put(if slotted { ");\n" } else { ";\n" });
            }
        }
        true
    }

    pub(super) fn loop_pull(&mut self, iteration: &Loop, iterator: &str) {
        let item = iteration.item;
        let kind = &self.program.functions[self.index].locals[item].kind;
        let end = if iteration.parallel.is_some() {
            "return Ok(None)"
        } else {
            "break"
        };
        if let LoopSource::Walk {
            update,
            definition,
            state,
            ..
        } = &iteration.source
        {
            // 具所有权的 walk 状态只在一次拉取期间取出，Next 才把新状态放回；不复制旧状态。
            let slotted = iteration.parallel.is_some()
                && !ownership::copy(
                    &self.program.functions[self.index].locals[*state].kind,
                    self.program,
                );
            if slotted {
                self.output.text.append_code(format_args!(
                    "let v{state} = s{state}.take().expect(\"walk state before next\");\n"
                ));
            }
            if update.value_type == Type::Never {
                self.output.text.append_code(format_args!(
                    "let v{item}: {} = ",
                    types::name(kind, Storage::Owned, self.program)
                ));
                self.expression(update, false);
                self.put(";\n");
            } else {
                self.output
                    .text
                    .append_code(format_args!("let v{item} = match "));
                self.expression(update, true);
                let update_state = if slotted {
                    format!("s{state} = Some(next_state)")
                } else {
                    format!("v{state} = next_state")
                };
                self.output.text.append_code(format_args!(" {{ {}::Next(item, next_state) => {{ {update_state}; item }}, {}::Done => {end} }};\n", symbol(&self.program.definitions[*definition].name), symbol(&self.program.definitions[*definition].name)));
            }
        } else if let LoopSource::Stream(source) = &iteration.source {
            if matches!(kind, Type::Named(index) if self.program.definitions[*index].model.is_some())
            {
                self.output.text.append_code(format_args!("let Some(v{item}) = {iterator}.next().await.map_err(database_failure)? else {{ {end}; }};\n"));
                if iteration.parallel.is_none() {
                    self.loop_item_borrow(iteration);
                }
                return;
            }
            self.output.text.append_code(format_args!("let Some(v{item}) = {iterator}.next().await.unwrap_or_else(|error| match error {{ dever_runtime::stream::Error::Period => "));
            self.fault(
                source.span,
                "tick period must be positive and representable",
            );
            self.put(", dever_runtime::stream::Error::Overflow => ");
            self.fault(source.span, "tick counter overflow");
            self.output
                .text
                .append_code(format_args!(" }}) else {{ {end}; }};\n"));
        } else {
            self.output.text.append_code(format_args!(
                "let Some(v{item}) = {iterator}.next() else {{ {end}; }};\n"
            ));
        }
        if iteration.parallel.is_none()
            || matches!(
                iteration.source,
                LoopSource::List(_) | LoopSource::Bytes(_) | LoopSource::Range(_, _)
            )
        {
            self.loop_item_borrow(iteration);
        }
    }

    pub(super) fn loop_item_borrow(&mut self, iteration: &Loop) {
        let item = iteration.item;
        let kind = &self.program.functions[self.index].locals[item].kind;
        let storage = self.decisions[self.index].locals[item];
        // Text 的只读局部形态统一为 &str；List 为 slice，其余共享借用保持原样。
        if storage == Storage::Borrowed {
            match kind {
                Type::Text => {
                    self.output
                        .text
                        .append_code(format_args!("let v{item} = v{item}.as_str();\n"));
                }
                Type::List(_) => {
                    self.output
                        .text
                        .append_code(format_args!("let v{item} = v{item}.as_slice();\n"));
                }
                Type::Optional(inner) => {
                    self.output.text.append_code(format_args!(
                        "let v{item} = v{item}.{}();\n",
                        if matches!(inner.as_ref(), Type::Text | Type::List(_)) {
                            "as_deref"
                        } else {
                            "as_ref"
                        }
                    ));
                }
                _ if matches!(
                    iteration.source,
                    LoopSource::Walk { .. } | LoopSource::Stream(_) | LoopSource::SyncStream(_)
                ) =>
                {
                    self.output
                        .text
                        .append_code(format_args!("let v{item} = &v{item};\n"));
                }
                _ => {}
            }
        }
    }
}
