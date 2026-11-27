//! 记录累加保留同一份状态，只更新集合和标量，不逐轮构造并传递整条记录。
use super::{buffer::fold_parameters, *};
use crate::compiler::emit::AppendCode;

fn unavailable(
    value: &Expression,
    state: usize,
    buffer: Option<usize>,
    updated: Option<usize>,
) -> bool {
    let mut invalid = false;
    value.visit(&mut |value| match &value.kind {
        ExpressionKind::Field(base, field) if matches!(base.kind, ExpressionKind::Variable(local) if local == state) => {
            invalid |= buffer == Some(*field);
            false
        }
        ExpressionKind::Variable(local) if *local == state || updated == Some(*local) => {
            invalid = true;
            false
        }
        _ => !invalid,
    });
    invalid
}

// extend 的闭包不能借用正在追加的列表；旧长度可由初始长度和迭代序号精确得到。
fn length_reads(
    value: &Expression,
    state: usize,
    buffer: usize,
    lengths: &mut Vec<*const Expression>,
) -> bool {
    let mut valid = true;
    value.visit(&mut |value| {
        if let ExpressionKind::Builtin(Builtin::Length, arguments) = &value.kind
            && matches!(&arguments[0].kind, ExpressionKind::Field(base, field) if *field == buffer && matches!(base.kind, ExpressionKind::Variable(local) if local == state))
        {
            lengths.push(std::ptr::from_ref(value));
            return false;
        }
        if matches!(&value.kind, ExpressionKind::Field(base, field) if *field == buffer && matches!(base.kind, ExpressionKind::Variable(local) if local == state)) {
            valid = false;
        }
        valid
    });
    valid
}

// 原地累加要求恰好一个 List，其他字段可直接复制。
fn record_buffer<'a>(fields: &'a [Field], program: &Program) -> Option<(usize, &'a Type)> {
    let (buffer, element) =
        fields
            .iter()
            .enumerate()
            .find_map(|(index, field)| match &field.kind {
                Type::List(element) => Some((index, element.as_ref())),
                _ => None,
            })?;
    fields
        .iter()
        .enumerate()
        .all(|(index, field)| index == buffer || ownership::copy(&field.kind, program))
        .then_some((buffer, element))
}

impl Writer<'_> {
    pub(super) fn record_fold(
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
        let Type::Named(definition) = fold.seed.value_type else {
            return false;
        };
        let Shape::Record(fields) = &self.program.definitions[definition].shape else {
            return false;
        };
        if !function.effects.pure()
            || function.adapter_setting.is_some()
            || !ownership::copy(&function.signature.inputs[item].kind, self.program)
            || self.decisions[target].parameters[state] != Storage::Owned
        {
            return false;
        }
        let Some((buffer, element)) = record_buffer(fields, self.program) else {
            return false;
        };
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
        let ExpressionKind::Record(returned, values) = &value.kind else {
            return false;
        };
        if *returned != definition || outputs != &[*local] {
            return false;
        }
        let returned_buffer = &values
            .iter()
            .find(|(field, _)| *field == buffer)
            .expect("checked record field")
            .1;
        let (append, updated, position) = match &returned_buffer.kind {
            ExpressionKind::Builtin(Builtin::Append, _) => (returned_buffer, None, prefix.len()),
            ExpressionKind::Variable(local) => {
                let Some(position) = prefix.iter().position(|step| matches!(step, Statement::Assign { local: assigned, .. } if assigned == local)) else { return false };
                (prefix[position].value(), Some(*local), position)
            }
            _ => return false,
        };
        let ExpressionKind::Builtin(Builtin::Append, operands) = &append.kind else {
            return false;
        };
        if !matches!(&operands[0].kind, ExpressionKind::Field(base, field) if *field == buffer && matches!(base.kind, ExpressionKind::Variable(local) if local == state))
            || unavailable(&operands[1], state, None, updated)
        {
            return false;
        }
        for (index, step) in prefix.iter().enumerate() {
            if index == position {
                continue;
            }
            let Statement::Assign { local, value } = step else {
                return false;
            };
            if !ownership::copy(&function.locals[*local].kind, self.program)
                || unavailable(value, state, (index > position).then_some(buffer), updated)
            {
                return false;
            }
        }
        if values.iter().any(|(field, value)| {
            *field != buffer && unavailable(value, state, Some(buffer), updated)
        }) {
            return false;
        }
        let mut lengths = Vec::new();
        let extend = matches!(iteration.source, LoopSource::List(_) | LoopSource::Bytes(_))
            && ownership::copy(element, self.program)
            && prefix.iter().enumerate().all(|(index, step)| {
                index == position || length_reads(step.value(), state, buffer, &mut lengths)
            })
            && length_reads(&operands[1], state, buffer, &mut lengths);
        // 标量先按源码顺序求出，再一起替换，字段交换仍读取旧值；追加后的旧列表不可再读。
        // 字段各自留在局部变量中，Vec 扩容不迫使计数写回记录内存。
        let names = fields.iter().map(|_| self.temp()).collect::<Vec<_>>();
        let record = types::name(&fold.seed.value_type, Storage::Owned, self.program);
        self.output
            .text
            .append_code(format_args!("let {record} {{"));
        for (index, name) in names.iter().enumerate() {
            self.output.text.append_code(format_args!(
                "{}: mut {name},",
                types::field(&fold.seed.value_type, index, self.program)
            ));
        }
        self.put("} = ");
        self.record_seed(iteration, fold, buffer, iterator);
        let prepared = std::mem::take(&mut self.prepared);
        for step in statements {
            step.value().visit(&mut |value| {
                if let ExpressionKind::Field(base, field) = &value.kind
                    && matches!(base.kind, ExpressionKind::Variable(local) if local == state)
                {
                    let name = &names[*field];
                    let name = match self.decisions[target].reads[&value.span] {
                        Access::Borrow => format!("&{name}"),
                        Access::Clone => format!("{name}.clone()"),
                        Access::Copy | Access::Move => name.clone(),
                    };
                    self.prepared.insert(std::ptr::from_ref(value), name);
                }
                true
            });
        }
        if extend {
            let buffer = &names[buffer];
            if lengths.is_empty() {
                self.output.text.append_code(format_args!(
                    "{buffer}.extend({iterator}.map(|v{item}| {{\n"
                ));
            } else {
                let base = self.temp();
                let index = self.temp();
                let length = self.temp();
                self.output.text.append_code(format_args!("let {base} = {buffer}.len(); {buffer}.extend({iterator}.enumerate().map(|({index}, v{item})| {{ let {length} = ({base} + {index}) as i64;\n"));
                for pointer in lengths {
                    self.prepared.insert(pointer, length.clone());
                }
            }
        } else {
            self.output
                .text
                .append_code(format_args!("for v{item} in {iterator} {{\n"));
        }
        let caller = self.index;
        self.index = target;
        let mut appended = String::new();
        for (index, step) in prefix.iter().enumerate() {
            if index == position {
                appended = self.record_append(&names[buffer], &operands[1], !extend);
            } else {
                self.statement(step);
            }
        }
        let mut scalars = Vec::new();
        for (index, value) in values {
            if *index == buffer {
                if position == prefix.len() {
                    appended = self.record_append(&names[buffer], &operands[1], !extend);
                }
            } else {
                let scalar = self.temp();
                self.output
                    .text
                    .append_code(format_args!("let {scalar} = "));
                self.expression(value, true);
                self.output.text.append_code(format_args!(";\n"));
                scalars.push((*index, scalar));
            }
        }
        for (index, scalar) in scalars {
            self.output
                .text
                .append_code(format_args!("{} = {scalar};\n", names[index]));
        }
        if extend {
            self.output
                .text
                .append_code(format_args!("{appended} }}));\n"));
        } else {
            self.put("}");
        }
        self.output.text.append_code(format_args!(" {record} {{"));
        for (index, name) in names.iter().enumerate() {
            self.output.text.append_code(format_args!(
                "{}: {name},\n",
                types::field(&fold.seed.value_type, index, self.program)
            ));
        }
        self.put("}\n");
        self.prepared = prepared;
        self.index = caller;
        true
    }

    fn record_seed(&mut self, iteration: &Loop, fold: &Fold, buffer: usize, iterator: &str) {
        let capacity = match &fold.seed.kind {
            ExpressionKind::Record(_, fields)
                if matches!(iteration.source, LoopSource::List(_) | LoopSource::Bytes(_)) =>
            {
                fields.iter().find_map(|(index, value)| {
                    (*index == buffer
                        && matches!(&value.kind, ExpressionKind::List(values) if values.is_empty()))
                    .then_some(std::ptr::from_ref(value))
                })
            }
            _ => None,
        };
        if let Some(pointer) = capacity {
            self.prepared.insert(
                pointer,
                format!("Vec::with_capacity({iterator}.size_hint().0)"),
            );
        }
        self.expression(&fold.seed, true);
        if let Some(pointer) = capacity {
            self.prepared.remove(&pointer);
        }
        self.put(";\n");
    }

    fn record_append(&mut self, buffer: &str, value: &Expression, push: bool) -> String {
        let item = self.temp();
        self.output.text.append_code(format_args!("let {item} = "));
        self.expression(value, true);
        self.put(";\n");
        if push {
            self.output
                .text
                .append_code(format_args!("{buffer}.push({item});\n"));
        }
        item
    }
}
