//! 只拆开再原样拼回的 UTF-8 字节片段使用原文本视图，不物化中间列表。
use super::*;
use crate::compiler::emit::AppendCode;

pub(super) enum ByteStep<'a> {
    Source(&'a Expression),
    Join { source: usize, target: usize },
}

// 只识别参数按原顺序直接转发的内建操作，不能跳过自定义计算或 Adapter。
fn forwards(program: &Program, target: usize, builtin: Builtin) -> bool {
    let function = &program.functions[target];
    let Body::Statements {
        statements,
        outputs,
        ..
    } = &function.body
    else {
        return false;
    };
    let [Statement::Assign { local, value }] = statements.as_slice() else {
        return false;
    };
    let ExpressionKind::Builtin(operation, arguments) = &value.kind else {
        return false;
    };
    function.effects.pure() && function.adapter_setting.is_none()
        && outputs == &[*local] && *operation == builtin
        && arguments.len() == function.signature.inputs.len()
        && arguments.iter().enumerate().all(|(index, value)| matches!(value.kind, ExpressionKind::Variable(local) if local == index))
}

fn plain_loop(program: &Program, target: usize, aggregate: Aggregate) -> Option<&Loop> {
    let function = &program.functions[target];
    let Body::Loop(iteration) = &function.body else {
        return None;
    };
    let [row] = iteration.rows.as_slice() else {
        return None;
    };
    (function.effects.pure() && function.failures.is_empty() && function.adapter_setting.is_none()
        && function.signature.outputs.len() == 1 && row.aggregate == aggregate
        && row.filters.is_empty() && row.sort.is_empty() && row.take.is_none()
        && iteration.parallel.is_none()
        && matches!(&iteration.source, LoopSource::List(value) if matches!(value.kind, ExpressionKind::Variable(0))))
        .then_some(iteration)
}

impl Writer<'_> {
    pub(super) fn byte_steps<'a>(
        &self,
        statements: &'a [Statement],
        outputs: &[usize],
        flow: Option<&[FlowStep]>,
    ) -> BTreeMap<usize, ByteStep<'a>> {
        let mut result = BTreeMap::new();
        if flow.is_some_and(|steps| steps.iter().any(|step| step.parallel.is_some()))
            || !statements.iter().any(|step| matches!(&step.value().value_type, Type::List(item) if **item == Type::Bytes)) {
            return result;
        }
        let mut reads = BTreeMap::<usize, Vec<usize>>::new();
        for (index, step) in statements.iter().enumerate() {
            let mut read = |expression: &Expression| {
                expression.visit(&mut |value| {
                    if let ExpressionKind::Variable(local) = value.kind {
                        reads.entry(local).or_default().push(index);
                    }
                    true
                });
            };
            read(step.value());
            // 失败分支也可能读取中间列表；不能把片段数误当成字节数。
            if let Statement::Check { error, .. } | Statement::NonNull { error, .. } = step {
                read(error);
            }
        }
        for (index, step) in statements.iter().enumerate() {
            let Statement::Assign { local, value } = step else {
                continue;
            };
            let Some([consumer]) = reads.get(local).map(Vec::as_slice) else {
                continue;
            };
            if outputs.contains(local) || *consumer <= index {
                continue;
            }
            let ExpressionKind::Call(mapping, arguments) = &value.kind else {
                continue;
            };
            let Some(mapping_loop) = plain_loop(self.program, *mapping, Aggregate::List) else {
                continue;
            };
            let Some(mapped) = mapping_loop.rows[0].value.as_ref() else {
                continue;
            };
            let ExpressionKind::Call(conversion, mapped_arguments) = &mapped.kind else {
                continue;
            };
            if !forwards(self.program, *conversion, Builtin::BytesFromText)
                || !matches!(mapped_arguments.as_slice(), [value] if matches!(value.kind, ExpressionKind::Variable(local) if local == mapping_loop.item))
            {
                continue;
            }
            let [split] = arguments.as_slice() else {
                continue;
            };
            let ExpressionKind::Call(split, arguments) = &split.kind else {
                continue;
            };
            let [source, separator] = arguments.as_slice() else {
                continue;
            };
            if !forwards(
                self.program,
                *split,
                Builtin::Standard(StandardOp::TextSplit),
            ) || !matches!(&separator.kind, ExpressionKind::Text(value) if value.is_empty())
            {
                continue;
            }
            let ExpressionKind::Variable(owner) = source.kind else {
                continue;
            };
            // 参数始终存活；局部借用别名的实际所有者可能在连接前移动。
            if owner >= self.program.functions[self.index].signature.inputs.len()
                || self.decisions[self.index].locals[owner] != Storage::Borrowed
            {
                continue;
            }
            let Statement::Assign { value, .. } = &statements[*consumer] else {
                continue;
            };
            let ExpressionKind::Call(join, arguments) = &value.kind else {
                continue;
            };
            if !matches!(arguments.as_slice(), [value] if matches!(value.kind, ExpressionKind::Variable(source) if source == *local))
            {
                continue;
            }
            let Some(join_loop) = plain_loop(self.program, *join, Aggregate::Fold) else {
                continue;
            };
            let fold = join_loop.rows[0].fold.as_ref().expect("checked fold");
            let ExpressionKind::Call(append, arguments) =
                &join_loop.rows[0].value.as_ref().unwrap().kind
            else {
                continue;
            };
            let Some((left, right)) = buffer::concat_parameters(self.program, *append) else {
                continue;
            };
            if !matches!(arguments[left].kind, ExpressionKind::Variable(local) if local == fold.accumulator)
                || !matches!(arguments[right].kind, ExpressionKind::Variable(local) if local == join_loop.item)
            {
                continue;
            }
            let ExpressionKind::Call(conversion, arguments) = &fold.seed.kind else {
                continue;
            };
            if !forwards(self.program, *conversion, Builtin::BytesFromText)
                || !matches!(arguments.as_slice(), [value] if matches!(value.kind, ExpressionKind::Text(_)))
            {
                continue;
            }
            result.insert(index, ByteStep::Source(source));
            result.insert(
                *consumer,
                ByteStep::Join {
                    source: *local,
                    target: *join,
                },
            );
        }
        result
    }

    pub(super) fn byte_statement(&mut self, statement: &Statement, step: &ByteStep<'_>) {
        let start = self.output.text.len();
        let Statement::Assign { local, .. } = statement else {
            unreachable!("checked byte pipeline")
        };
        match step {
            ByteStep::Source(source) => {
                self.output
                    .text
                    .append_code(format_args!("let v{local}: &[u8] = ("));
                self.expression(source, false);
                self.put(").as_bytes();\n");
            }
            ByteStep::Join { source, target } => {
                let Body::Loop(iteration) = &self.program.functions[*target].body else {
                    unreachable!("checked concat loop")
                };
                let seed = &iteration.rows[0].fold.as_ref().unwrap().seed;
                self.output.text.append_code(format_args!(
                    "let v{local}: dever_runtime::Bytes = dever_runtime::value::bytes::concat("
                ));
                self.expression(seed, true);
                self.output
                    .text
                    .append_code(format_args!(", v{source});\n"));
            }
        }
        self.output.mappings.push(Mapping {
            start,
            end: self.output.text.len(),
            source: statement.value().span,
        });
    }
}
