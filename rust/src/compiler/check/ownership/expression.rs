//! 表达式保持左到右求值；逆序活跃分析决定每次读取是否需要拥有。

use super::*;

impl State<'_> {
    pub(super) fn expression(&mut self, expression: &Expression, owned: bool) {
        let owned = owned
            || self
                .result
                .temporaries
                .contains(&std::ptr::from_ref(expression));
        use ExpressionKind::*;
        match &expression.kind {
            Rule { selectors, rows } => {
                self.rules(rows, true);
                for value in selectors {
                    self.expression(value, false);
                }
            }
            Loop(l) => self.iteration(l),
            Variable(local) => {
                let access = self.read(*local, owned);
                self.result.reads.insert(expression.span, access);
            }
            Field(base, field) => {
                let scalar = copy(&expression.value_type, self.program);
                let keep_base = matches!(base.kind, Variable(local) if self.live[local].is_some()
                    && self.fields.get(&local).is_none_or(|fields| fields.contains(field)));
                let access = if scalar {
                    Access::Copy
                } else if !owned {
                    Access::Borrow
                } else if keep_base || loans::setting_value(base, &self.settings) {
                    Access::Clone
                } else {
                    Access::Move
                };
                self.result.reads.insert(expression.span, access);
                if let Variable(local) = base.kind {
                    if self.live[local].is_none() {
                        self.fields.insert(local, [*field].into());
                    } else if let std::option::Option::Some(fields) = self.fields.get_mut(&local) {
                        fields.insert(*field);
                    }
                    self.live[local] = std::option::Option::Some(
                        access == Access::Move || self.live[local].unwrap_or(false),
                    );
                    if let std::option::Option::Some(owner) = self.origins[local] {
                        self.live[owner].get_or_insert(false);
                        self.fields.remove(&owner);
                    }
                    self.result.reads.insert(
                        base.span,
                        if access == Access::Move {
                            Access::Move
                        } else {
                            Access::Borrow
                        },
                    );
                } else {
                    self.expression(base, access == Access::Move);
                }
            }
            Call(target, arguments) => {
                let parameters = &self.callees[*target]
                    .as_ref()
                    .expect("callee analyzed")
                    .parameters;
                for (argument, parameter) in arguments.iter().zip(parameters).rev() {
                    self.expression(argument, *parameter == Storage::Owned);
                }
            }
            Capture(capture) => self.expression(&capture.call, true),
            Some(value) => self.expression(value, owned),
            Fail(value) => self.expression(value, true),
            Unary(_, value) | DecimalFromInt(value) => self.expression(value, false),
            Binary(operation, left, right) => {
                self.expression(right, false);
                self.expression(
                    left,
                    *operation == super::Binary::Add && left.value_type == Type::Text,
                );
            }
            Record(_, fields) => {
                for (_, value) in fields.iter().rev() {
                    self.expression(value, true);
                }
            }
            Variant(_, _, fields) | List(fields) => {
                for value in fields.iter().rev() {
                    self.expression(value, true);
                }
            }
            Map {
                entries: values, ..
            } => {
                for (key, value) in values.iter().rev() {
                    self.expression(value, true);
                    self.expression(key, true);
                }
            }
            UpdateField(base, _, value) => {
                // base 已验证是局部变量，先算右侧再移动原记录，避免为 x.f = x.f + 1 复制整个 x。
                self.expression(base, true);
                self.expression(value, true);
            }
            Builtin(operation, values) => {
                if operation.receiver_last(values) {
                    self.expression(&values[0], true);
                    for value in values[1..].iter().rev() {
                        self.expression(value, true);
                    }
                    return;
                }
                for (index, value) in values.iter().enumerate().rev() {
                    let owned = operation.owns(index);
                    self.expression(value, owned);
                }
            }
            Number(_)
            | Text(_)
            | QuerySql { .. }
            | JsonLiteral { .. }
            | Bool(_)
            | Null
            | ApiError(_)
            | Setting(_) => {}
        }
    }
}
