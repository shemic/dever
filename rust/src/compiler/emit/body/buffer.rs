//! 简单累加直接更新同一个容器；连续字节追加在结束时才冻结 Vec。
use super::*;
use crate::compiler::emit::AppendCode;

pub(super) fn fold_parameters(
    iteration: &Loop,
    fold: &Fold,
    arguments: &[Expression],
) -> Option<(usize, usize)> {
    let [left, right] = arguments else {
        return None;
    };
    match (&left.kind, &right.kind) {
        (ExpressionKind::Variable(a), ExpressionKind::Variable(b))
            if *a == fold.accumulator && *b == iteration.item =>
        {
            Some((0, 1))
        }
        (ExpressionKind::Variable(a), ExpressionKind::Variable(b))
            if *b == fold.accumulator && *a == iteration.item =>
        {
            Some((1, 0))
        }
        _ => None,
    }
}

pub(super) fn concat_parameters(program: &Program, mut target: usize) -> Option<(usize, usize)> {
    let mut parameters = [0, 1];
    loop {
        let function = &program.functions[target];
        if function.signature.inputs.len() != 2 || !function.effects.pure() {
            return None;
        }
        let Body::Statements {
            statements,
            outputs,
            ..
        } = &function.body
        else {
            return None;
        };
        let [Statement::Assign { local, value }] = statements.as_slice() else {
            return None;
        };
        if outputs != &[*local] {
            return None;
        }
        let (left, right, next) = match &value.kind {
            ExpressionKind::Builtin(Builtin::BytesConcat, values) => (&values[0], &values[1], None),
            ExpressionKind::Binary(Binary::Add, left, right) if value.value_type == Type::Text => {
                (left.as_ref(), right.as_ref(), None)
            }
            ExpressionKind::Call(target, values) => {
                let [left, right] = values.as_slice() else {
                    return None;
                };
                (left, right, Some(*target))
            }
            _ => return None,
        };
        let ExpressionKind::Variable(left) = left.kind else {
            return None;
        };
        let ExpressionKind::Variable(right) = right.kind else {
            return None;
        };
        if !matches!((left, right), (0, 1) | (1, 0)) {
            return None;
        }
        parameters = [parameters[left], parameters[right]];
        match next {
            Some(next) => target = next,
            None => return Some((parameters[0], parameters[1])),
        }
    }
}

impl Writer<'_> {
    pub(super) fn buffer_fold(&mut self, iteration: &Loop, iterator: &str) -> bool {
        let function = &self.program.functions[self.index];
        let [row] = iteration.rows.as_slice() else {
            return false;
        };
        if row.aggregate != Aggregate::Fold
            || !row.filters.is_empty()
            || iteration.parallel.is_some()
            || !matches!(
                iteration.source,
                LoopSource::List(_) | LoopSource::Bytes(_) | LoopSource::Range(_, _)
            )
            || !function.failures.is_empty()
            || function.effects.suspends
        {
            return false;
        }
        let fold = row.fold.as_ref().expect("checked fold");
        let value = row.value.as_ref().expect("checked fold value");
        let ExpressionKind::Call(target, values) = &value.kind else {
            return false;
        };
        let start = self.output.text.len();
        if self.collection_fold(iteration, iterator, fold, *target, values)
            || self.record_fold(iteration, iterator, fold, *target, values)
        {
            self.output.mappings.push(Mapping {
                start,
                end: self.output.text.len(),
                source: row.span,
            });
            return true;
        }
        if !matches!(iteration.source, LoopSource::List(_)) {
            return false;
        }
        let Some((left, right)) = concat_parameters(self.program, *target) else {
            return false;
        };
        if !matches!(values[left].kind, ExpressionKind::Variable(local) if local == fold.accumulator)
            || !matches!(values[right].kind, ExpressionKind::Variable(local) if local == iteration.item)
        {
            return false;
        }
        let start = self.output.text.len();
        if fold.seed.value_type == Type::Text
            && matches!(&fold.seed.kind, ExpressionKind::Text(value) if value.is_empty())
            && self.decisions[self.index].locals[iteration.item] == Storage::Borrowed
        {
            // 标准库直接收集文本片段，沿用同一个 String，不重写追加循环。
            self.output.text.append_code(format_args!(
                "{iterator}.map(String::as_str).collect::<String>()"
            ));
        } else if fold.seed.value_type == Type::Text {
            // 只追加的文本保持同一个 String，不逐轮移交 String 的三个字段。
            self.put("let mut joined = ");
            self.expression(&fold.seed, true);
            self.output.text.append_code(format_args!(
                "; for chunk in {iterator} {{ joined.push_str(chunk.as_str()); }} joined\n"
            ));
        } else {
            self.put("let mut joined=Vec::<u8>::from(");
            self.expression(&fold.seed, true);
            self.output.text.append_code(format_args!(");for chunk in {iterator} {{joined.extend_from_slice(chunk.as_ref());}} dever_runtime::Bytes::from(joined)\n"));
        }
        self.output.mappings.push(Mapping {
            start,
            end: self.output.text.len(),
            source: row.span,
        });
        true
    }

    fn collection_fold(
        &mut self,
        iteration: &Loop,
        iterator: &str,
        fold: &Fold,
        target: usize,
        arguments: &[Expression],
    ) -> bool {
        let Some((state, item)) = fold_parameters(iteration, fold, arguments) else {
            return false;
        };
        let function = &self.program.functions[target];
        if !function.effects.pure()
            || function.adapter_setting.is_some()
            || !ownership::copy(&function.signature.inputs[item].kind, self.program)
            || self.decisions[target].parameters[state] != Storage::Owned
        {
            return false;
        }
        let Body::Statements {
            statements,
            outputs,
            ..
        } = &function.body
        else {
            return false;
        };
        let Some((Statement::Assign { local, value }, prefix)) = statements.split_last() else {
            return false;
        };
        let ExpressionKind::Builtin(operation @ (Builtin::Append | Builtin::Put), values) =
            &value.kind
        else {
            return false;
        };
        if outputs != &[*local]
            || !matches!(values[0].kind, ExpressionKind::Variable(local) if local == state)
            || !prefix
                .iter()
                .all(|step| matches!(step, Statement::Assign { .. }))
        {
            return false;
        }
        // 只移除无效果的状态移交；局部计算、键和值仍按原顺序求值。
        self.output
            .text
            .append_code(format_args!("let mut v{state} = "));
        if *operation == Builtin::Put
            && matches!(&fold.seed.kind, ExpressionKind::Map { entries, .. } if entries.is_empty())
            && matches!(iteration.source, LoopSource::List(_) | LoopSource::Bytes(_))
        {
            // 已有有限输入给出最大条目数，直接复用 IndexMap 的容量预留。
            self.output
                .text
                .append_code(format_args!("Map::with_capacity({iterator}.size_hint().0)"));
        } else {
            self.expression(&fold.seed, true);
        }
        self.output
            .text
            .append_code(format_args!("; for v{item} in {iterator} {{\n"));
        let caller = self.index;
        self.index = target;
        for step in prefix {
            self.statement(step);
        }
        let mut operands = Vec::new();
        for value in &values[1..] {
            let operand = self.temp();
            self.output
                .text
                .append_code(format_args!("let {operand} = "));
            self.expression(value, true);
            self.put(";\n");
            operands.push(operand);
        }
        let method = if *operation == Builtin::Append {
            "push"
        } else {
            "put"
        };
        self.output.text.append_code(format_args!(
            "v{state}.{method}({}); }} v{state}\n",
            operands.join(",")
        ));
        self.index = caller;
        true
    }
}
