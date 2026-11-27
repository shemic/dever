//! 一个直接迭代器和具名累加器；先判断各行是否完成，再拉取下一个元素。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(in crate::compiler::emit) fn iteration(&mut self, iteration: &Loop, inline: Option<&Type>) {
        let function = &self.program.functions[self.index];
        let source = self.temp();
        let iterator = self.temp();
        if !self.loop_source(iteration, &source, &iterator) {
            return;
        }
        if inline.is_none() && self.buffer_fold(iteration, &iterator) {
            return;
        }
        // 纯映射和 Text/Map 累加使用标准迭代器；直接字节求和按已证明的范围分块。
        if let [row] = iteration.rows.as_slice()
            && (row.aggregate == Aggregate::List
                || (row.aggregate == Aggregate::Sum
                    && matches!(iteration.source, LoopSource::Bytes(_))
                    && row.value.as_ref().is_some_and(|value| matches!(value.kind, ExpressionKind::Variable(local) if local == iteration.item)))
                || (row.aggregate == Aggregate::Fold
                    && row.fold.as_ref().is_some_and(|fold| {
                        matches!(fold.seed.value_type, Type::Text | Type::Map(_, _))
                    })))
            && row.filters.is_empty()
            && row.sort.is_empty()
            && row.take.is_none()
            && iteration.parallel.is_none()
            && matches!(
                iteration.source,
                LoopSource::List(_) | LoopSource::Bytes(_) | LoopSource::Range(_, _)
            )
            && function.failures.is_empty()
            && !function.effects.suspends
        {
            let start = self.output.text.len();
            if row.aggregate == Aggregate::Sum {
                self.output.text.append_code(format_args!("dever_runtime::value::bytes::checked_sum({source}).unwrap_or_else(|| "));
                self.fault(row.span, "loop aggregate overflow");
                self.put(")\n");
                self.output.mappings.push(Mapping {
                    start,
                    end: self.output.text.len(),
                    source: row.span,
                });
                return;
            }
            if let Some(fold) = &row.fold {
                self.output.text.append_code(format_args!("{iterator}.fold("));
                self.expression(&fold.seed, true);
                self.output.text.append_code(format_args!(", |v{}, v{}| {{",
                    fold.accumulator, iteration.item));
            } else {
                self.output.text.append_code(format_args!("{iterator}.map(|v{}| {{", iteration.item));
            }
            self.loop_item_borrow(iteration);
            self.expression(row.value.as_ref().expect("checked loop value"), true);
            self.put(if row.fold.is_some() { "})\n" } else { "}).collect()\n" });
            self.output.mappings.push(Mapping {
                start,
                end: self.output.text.len(),
                source: row.span,
            });
            return;
        }
        if let Some(limit) = &iteration.parallel {
            self.put("let parallel_limit = ");
            self.expression(limit, false);
            self.put(";\n");
        }
        for (row_index, row) in iteration.rows.iter().enumerate() {
            if let Some(limit) = &row.take {
                self.output
                    .text
                    .append_code(format_args!("let limit{row_index} = "));
                self.expression(limit, false);
                self.put(";\n");
            }
            if let Some(output) = row.output {
                if let Some(fold) = &row.fold
                    && fold.seed.value_type == Type::Never
                {
                    self.expression(&fold.seed, false);
                    self.put(";\n");
                    return;
                }
                let kind = inline.unwrap_or_else(|| &function.signature.outputs[output].kind);
                let accumulator = if !row.sort.is_empty() && !row.takes_none() {
                    let Type::List(item) = kind else {
                        unreachable!("checked sorted list")
                    };
                    let keys = row
                        .sort
                        .iter()
                        .map(|key| {
                            format!(
                                "{},",
                                types::name(&key.value.value_type, Storage::Owned, self.program)
                            )
                        })
                        .collect::<String>();
                    format!(
                        "Vec<(({keys}), {})>",
                        types::name(item, Storage::Owned, self.program)
                    )
                } else {
                    types::name(kind, Storage::Owned, self.program)
                };
                self.output
                    .text
                    .append_code(format_args!("let mut a{row_index}: {} = ", accumulator));
                if let Some(fold) = &row.fold {
                    self.expression(&fold.seed, true);
                } else if row.aggregate == Aggregate::List
                    && row.filters.is_empty()
                    && !matches!(
                        iteration.source,
                        LoopSource::Walk { .. } | LoopSource::Stream(_) | LoopSource::SyncStream(_)
                    )
                {
                    // 无过滤时直接使用迭代器已知容量，避免收集时反复扩容。
                    let capacity = match (&row.take, row.sort.is_empty()) {
                        (Some(_), true) => {
                            format!("{iterator}.size_hint().0.min(limit{row_index} as usize)")
                        }
                        (Some(_), false) => format!(
                            "if limit{row_index} == 0 {{ 0 }} else {{ {iterator}.size_hint().0 }}"
                        ),
                        (None, _) => format!("{iterator}.size_hint().0"),
                    };
                    self.output
                        .text
                        .append_code(format_args!("Vec::with_capacity({capacity})"));
                } else {
                    self.put(match row.aggregate {
                        Aggregate::List => "Vec::new()",
                        Aggregate::Group | Aggregate::Index => "Map::with_capacity(0)",
                        Aggregate::Sum if *kind == Type::Decimal => "Decimal::ZERO",
                        Aggregate::Sum if *kind == Type::Float => "0.0",
                        Aggregate::Sum | Aggregate::Count | Aggregate::Do => "0",
                        Aggregate::First | Aggregate::Min | Aggregate::Max => "None",
                        Aggregate::Any => "false",
                        Aggregate::All => "true",
                        Aggregate::Fold | Aggregate::FoldUntil => unreachable!("fold has a seed"),
                    });
                }
                self.put(";\n");
                if row.aggregate == Aggregate::FoldUntil {
                    self.output
                        .text
                        .append_code(format_args!("let mut done{row_index} = false;\n"));
                }
            }
        }
        if iteration.parallel.is_some() {
            self.concurrent_loop(iteration, &iterator);
        } else {
            self.put("loop {\n");
            if iteration.rows.iter().all(|row| row.short_circuit()) {
                self.put("if ");
                for (index, row) in iteration.rows.iter().enumerate() {
                    if index > 0 {
                        self.put(" && ");
                    }
                    self.put(&complete(row, index));
                }
                self.put(" { break; }\n");
            }
            self.loop_pull(iteration, &iterator);
            self.loop_rows(iteration, false);
            self.put("}\n");
        }
        if inline.is_some() {
            self.put("a0\n");
        } else {
            self.loop_outputs(iteration);
        }
    }

    fn loop_outputs(&mut self, iteration: &Loop) {
        let function = &self.program.functions[self.index];
        for (index, row) in iteration
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !row.sort.is_empty() && !row.takes_none())
        {
            self.output
                .text
                .append_code(format_args!("a{index}.sort_by(|a, b| "));
            for (key, sort) in row.sort.iter().enumerate() {
                if key > 0 {
                    self.put(".then_with(|| ");
                }
                if sort.value.value_type == Type::Decimal {
                    self.output.text.append_code(format_args!(
                        "a.0.{key}.partial_cmp(&b.0.{key}).expect(\"finite Decimal\")"
                    ));
                } else {
                    self.output
                        .text
                        .append_code(format_args!("a.0.{key}.cmp(&b.0.{key})"));
                }
                if sort.descending {
                    self.put(".reverse()");
                }
                if key > 0 {
                    self.put(")");
                }
            }
            self.put(");\n");
            if row.take.is_some() {
                self.output
                    .text
                    .append_code(format_args!("a{index}.truncate(limit{index} as usize);\n"));
            }
            self.output.text.append_code(format_args!(
                "let a{index}: {} = a{index}.into_iter().map(|(_, value)| value).collect();\n",
                types::name(
                    &function.signature.outputs[row.output.unwrap()].kind,
                    Storage::Owned,
                    self.program
                )
            ));
        }
        if !function.failures.is_empty() {
            self.put("Ok(");
        }
        if function.signature.outputs.len() > 1 {
            self.output
                .text
                .append_code(format_args!("Out_{} {{", symbol(&function.signature.name)));
        }
        if function.signature.outputs.is_empty() {
            self.put("()");
        }
        for (output, _) in function.signature.outputs.iter().enumerate() {
            let index = iteration
                .rows
                .iter()
                .position(|row| row.output == Some(output))
                .unwrap();
            if function.signature.outputs.len() > 1 {
                self.output.text.append_code(format_args!("f{output}: "));
            }
            self.output.text.append_code(format_args!("a{index}"));
            if function.signature.outputs.len() > 1 {
                self.put(",");
            }
        }
        if function.signature.outputs.len() > 1 {
            self.put("}");
        }
        if !function.failures.is_empty() {
            self.put(")");
        }
    }

    pub(super) fn loop_rows(&mut self, iteration: &Loop, concurrent: bool) {
        for (index, row) in iteration.rows.iter().enumerate() {
            if row.takes_none() {
                continue;
            }
            let start = self.output.text.len();
            // 单输出已在拉取前检查完成状态，不重复判断同一条件。
            let guarded = row.short_circuit() && iteration.rows.len() > 1;
            if guarded {
                self.output
                    .text
                    .append_code(format_args!("if !({}) {{\n", complete(row, index)));
            }
            if !row.filters.is_empty() {
                self.output
                    .text
                    .append_code(format_args!("'row{index}: {{\n"));
                for filter in &row.filters {
                    let tested = if filter.temporary {
                        format!("v{}", filter.binding_source.unwrap())
                    } else {
                        self.temp()
                    };
                    self.output
                        .text
                        .append_code(format_args!("let {tested} = "));
                    let owned = filter.temporary
                        && self.decisions[self.index].locals[filter.binding_source.unwrap()]
                            == Storage::Owned;
                    self.filter = Some(filter.condition.span);
                    self.expression(&filter.value, owned);
                    self.filter = None;
                    self.put(";\nif !(");
                    for (alternative, pattern) in filter.condition.alternatives.iter().enumerate() {
                        if alternative > 0 {
                            self.put(" || ");
                        }
                        if matches!(pattern, Pattern::Null) {
                            self.output
                                .text
                                .append_code(format_args!("{tested}.is_none()"));
                        } else if let Type::Optional(inner) = &filter.value.value_type {
                            self.output.text.append_code(format_args!(
                                "{tested}{}.is_some_and(|value| ",
                                if owned { ".as_ref()" } else { "" }
                            ));
                            self.pattern_value(pattern, "value", inner);
                            self.put(")");
                        } else {
                            self.pattern_value(pattern, &tested, &filter.value.value_type);
                        }
                    }
                    self.output
                        .text
                        .append_code(format_args!(") {{ break 'row{index}; }}\n"));
                    if let Some(source) = filter.binding_source {
                        self.payloads(source, &filter.condition, &filter.bindings);
                    }
                    if let Some(present) = &filter.present {
                        self.present(present);
                    }
                }
            }
            for (key, sort) in row.sort.iter().enumerate() {
                self.output
                    .text
                    .append_code(format_args!("let key{index}_{key} = "));
                self.expression(&sort.value, true);
                self.put(";\n");
            }
            if let Some(fold) = &row.fold
                && self.decisions[self.index].locals[fold.accumulator] != Storage::Unused
            {
                self.output
                    .text
                    .append_code(format_args!("let v{} = a{index};\n", fold.accumulator));
            }
            let candidate = self.temp();
            let terminates = row
                .value
                .as_ref()
                .is_some_and(|value| value.value_type == Type::Never);
            if let Some(value) = &row.value {
                if !terminates {
                    self.output
                        .text
                        .append_code(format_args!("let {candidate} = "));
                }
                self.expression(
                    value,
                    matches!(
                        row.aggregate,
                        Aggregate::List
                            | Aggregate::Group
                            | Aggregate::Index
                            | Aggregate::First
                            | Aggregate::Min
                            | Aggregate::Max
                            | Aggregate::Fold
                            | Aggregate::FoldUntil
                    ),
                );
                self.put(";\n");
            }
            match row.aggregate {
                _ if terminates => {}
                Aggregate::Fold => {
                    self.output
                        .text
                        .append_code(format_args!("a{index} = {candidate};\n"));
                }
                Aggregate::FoldUntil => {
                    self.output.text.append_code(format_args!(
                        "a{index} = {candidate}.f0; done{index} = {candidate}.f1;\n"
                    ));
                }
                Aggregate::Index => {
                    self.output
                        .text
                        .append_code(format_args!("if !a{index}.insert_unique({candidate}, "));
                    self.expression(row.element.as_ref().expect("checked index element"), true);
                    self.output.text.append_code(format_args!(
                        ") {{ return Err(Failure::{}({})); }}\n",
                        symbol(COLLECTION_ERROR_NAME),
                        types::variant(self.program, COLLECTION_ERROR, 0)
                    ));
                }
                Aggregate::Group => {
                    self.output
                        .text
                        .append_code(format_args!("a{index}.push_group({candidate}, "));
                    self.expression(row.element.as_ref().expect("checked group element"), true);
                    self.put(");\n");
                }
                Aggregate::List => {
                    let value = if row.sort.is_empty() {
                        candidate.clone()
                    } else {
                        let keys = (0..row.sort.len())
                            .map(|key| format!("key{index}_{key},"))
                            .collect::<String>();
                        format!("(({keys}), {candidate})")
                    };
                    if concurrent && row.filters.is_empty() {
                        self.output
                            .text
                            .append_code(format_args!("a{index} = {value};\n"));
                    } else if concurrent {
                        self.output
                            .text
                            .append_code(format_args!("a{index} = Some({value});\n"));
                    } else {
                        self.output
                            .text
                            .append_code(format_args!("a{index}.push({value});\n"));
                    }
                }
                Aggregate::First => {
                    self.output
                        .text
                        .append_code(format_args!("a{index} = Some({candidate});\n"));
                }
                Aggregate::Any | Aggregate::All => {
                    self.output
                        .text
                        .append_code(format_args!("a{index} = {candidate};\n"));
                }
                Aggregate::Min | Aggregate::Max => {
                    self.output.text.append_code(format_args!("a{index} = Some(match a{index} {{ None => {candidate}, Some(previous) => if {candidate} {} previous {{ {candidate} }} else {{ previous }} }});\n", if row.aggregate == Aggregate::Min { "<" } else { ">" }));
                }
                Aggregate::Sum if row.value.as_ref().unwrap().value_type == Type::Float => {
                    self.output
                        .text
                        .append_code(format_args!("a{index} += {candidate};\n"));
                }
                Aggregate::Sum | Aggregate::Count | Aggregate::Do if row.output.is_some() => {
                    let operand = if row.aggregate == Aggregate::Sum {
                        candidate.as_str()
                    } else {
                        "1"
                    };
                    self.output
                        .text
                        .append_code(format_args!("a{index} = a{index}.checked_add({operand}"));
                    if row.aggregate == Aggregate::Sum
                        && row.value.as_ref().unwrap().value_type == Type::Decimal
                    {
                        self.decimal = true;
                        self.put(", &mut decimal_context");
                    }
                    self.put(").unwrap_or_else(|| ");
                    self.fault(row.span, "loop aggregate overflow");
                    self.put(");\n");
                }
                Aggregate::Do => {}
                _ => unreachable!("aggregate with a checked output"),
            }
            if !row.filters.is_empty() {
                self.put("}\n");
            }
            if guarded {
                self.put("}\n");
            }
            self.output.mappings.push(Mapping {
                start,
                end: self.output.text.len(),
                source: row.span,
            });
        }
    }
}

fn complete(row: &LoopRow, index: usize) -> String {
    if row.take.is_some() {
        if !row.sort.is_empty() {
            return format!("limit{index} == 0");
        }
        return format!("a{index}.len() as i64 >= limit{index}");
    }
    match row.aggregate {
        Aggregate::FoldUntil => format!("done{index}"),
        Aggregate::First => format!("a{index}.is_some()"),
        Aggregate::Any => format!("a{index}"),
        Aggregate::All => format!("!a{index}"),
        _ => unreachable!("short-circuit aggregate"),
    }
}
