//! 表达式逐个写出并记录范围，避免拼接整棵子树产生反复复制。

use super::*;
use crate::compiler::emit::AppendCode;
use crate::compiler::model::numeric::Number;

impl Writer<'_> {
    fn access(&self, span: Span) -> Access {
        let decision = &self.decisions[self.index];
        match self.filter {
            Some(filter) => decision.filters[&filter][&span],
            None => decision.reads[&span],
        }
    }

    pub(super) fn expression(&mut self, expression: &Expression, owned: bool) {
        let start = self.output.text.len();
        if let Some(name) = self.prepared.get(&std::ptr::from_ref(expression)) {
            self.output.text.push_str(name);
        } else {
            self.value(expression, owned);
        }
        self.output.mappings.push(Mapping {
            start,
            end: self.output.text.len(),
            source: expression.span,
        });
    }

    fn value(&mut self, expression: &Expression, owned: bool) {
        use ExpressionKind::*;
        let direct_view = matches!(
            expression.kind,
            Variable(_) | Setting(_) | Field(..) | Some(_) | Null | Text(_)
        );
        let direct_view = direct_view
            || matches!(&expression.kind, Builtin(super::Builtin::Get, values) if ownership::borrowable(&values[0]));
        if !owned && !ownership::copy(&expression.value_type, self.program) && !direct_view {
            if let Type::Optional(inner) = &expression.value_type {
                self.put("(");
                self.expression(expression, true);
                self.put(if matches!(inner.as_ref(), Type::Text | Type::List(_)) {
                    ").as_deref()"
                } else {
                    ").as_ref()"
                });
            } else {
                self.put("&(");
                self.expression(expression, true);
                self.put(")");
            }
            return;
        }
        match &expression.kind {
            Rule { selectors, rows } => {
                self.put("{");
                self.rules(rows, std::option::Option::Some(selectors));
                self.put("}");
            }
            Loop(l) => {
                self.put("{\n");
                self.iteration(l, std::option::Option::Some(&expression.value_type));
                self.put("}");
            }
            Number(value) => {
                if let Type::ModelId(source) = expression.value_type {
                    self.output
                        .text
                        .append_code(format_args!("dever_runtime::database::Id::<{source}>("));
                    self.number(*value);
                    self.put(")");
                } else {
                    self.number(*value);
                }
            }
            JsonLiteral { raw, values, depth } => {
                self.output.text.append_code(format_args!(
                    "dever_runtime::wire::json::Json::compiled_literal({raw:?},{values},{depth})"
                ));
            }
            QuerySql { .. } => unreachable!("Model SQL is emitted by the database operation"),
            Text(value) => {
                if owned {
                    self.put("String::from(");
                }
                self.output.text.append_code(format_args!("{value:?}"));
                if owned {
                    self.put(")");
                }
            }
            Bool(value) => self.output.text.append_code(format_args!("{value}")),
            Null => self.put("None"),
            ApiError(error) => self
                .output
                .text
                .append_code(format_args!("ApiError::{error:?}")),
            Variable(local) => self.local(*local, self.access(expression.span)),
            Setting(index) => self.setting_value(*index, &expression.value_type, owned),
            Field(base, field) => self.field_value(expression, base, *field),
            Call(target, arguments) => {
                if expression.value_type == Type::Never {
                    self.put("{ let _ = ");
                }
                self.call(*target, arguments, true);
                if expression.value_type == Type::Never {
                    self.put("; unreachable!(\"checked non-returning call\") }");
                }
            }
            Capture(capture) => self.capture(capture),
            Unary(operation, value) => match operation {
                super::Unary::Not => {
                    self.put("!(");
                    self.expression(value, false);
                    self.put(")");
                }
                super::Unary::Negate if value.value_type == Type::Int => {
                    self.put("int::neg(");
                    self.expression(value, false);
                    self.put(", ");
                    self.fault_info(expression.span, "integer overflow");
                    self.put(")");
                }
                super::Unary::Negate => {
                    self.put("-(");
                    self.expression(value, false);
                    self.put(")");
                }
            },
            Binary(operation, left, right) => self.binary(*operation, left, right, expression.span),
            Record(definition, fields) => {
                self.output.text.append_code(format_args!(
                    "{} {{",
                    symbol(&self.program.definitions[*definition].name)
                ));
                for (field, value) in fields {
                    self.output.text.append_code(format_args!(
                        "{}: ",
                        types::field(&expression.value_type, *field, self.program)
                    ));
                    self.expression(value, true);
                    self.put(",");
                }
                self.put("}");
            }
            Variant(definition, variant, values) => {
                let related = self.program.definitions[*definition].related;
                self.put(&types::variant(self.program, *definition, *variant));
                if !values.is_empty() {
                    self.put("(");
                    for value in values {
                        if related {
                            self.put("Box::new(");
                        }
                        self.expression(value, true);
                        if related {
                            self.put(")");
                        }
                        self.put(",");
                    }
                    self.put(")");
                }
            }
            List(values) => {
                self.put("vec![");
                for value in values {
                    self.expression(value, true);
                    self.put(",");
                }
                self.put("]");
            }
            Map {
                entries: values,
                unique_keys,
            } => {
                let name = self.temp();
                self.output.text.append_code(format_args!(
                    "{{ let mut {name} = Map::with_capacity({});",
                    values.len()
                ));
                for (key, value) in values {
                    if *unique_keys {
                        self.output.text.append_code(format_args!("{name}.put("));
                    } else {
                        self.output
                            .text
                            .append_code(format_args!("if !{name}.insert_unique("));
                    }
                    self.expression(key, true);
                    self.put(",");
                    self.expression(value, true);
                    if *unique_keys {
                        self.put(");");
                    } else {
                        self.put(") { ");
                        self.fault(key.span, "duplicate Map key");
                        self.put("; }");
                    }
                }
                self.output.text.append_code(format_args!("{name} }}"));
            }
            Some(value) => {
                self.put("Some(");
                self.expression(value, owned);
                self.put(")");
            }
            DecimalFromInt(value) => {
                self.put("Decimal::from_int(");
                self.expression(value, false);
                self.put(")");
            }
            UpdateField(base, field, value) => {
                let next = self.temp();
                let record = self.temp();
                self.output
                    .text
                    .append_code(format_args!("{{ let {next} = "));
                self.expression(value, true);
                self.output
                    .text
                    .append_code(format_args!("; let mut {record} = "));
                self.expression(base, true);
                self.output.text.append_code(format_args!(
                    "; {record}.{} = {next}; {record} }}",
                    types::field(&base.value_type, *field, self.program)
                ));
            }
            Fail(error) => {
                self.put("{ return Err(");
                self.error(error);
                self.put("); }");
            }
            Builtin(operation, values) => self.builtin(
                operation.clone(),
                values,
                owned,
                &expression.value_type,
                expression.span,
            ),
        }
    }

    fn setting_value(&mut self, index: usize, kind: &Type, owned: bool) {
        let name = if self.program.functions[self.index].adapter_setting
            == std::option::Option::Some(index)
        {
            if self
                .program
                .shared_settings(std::option::Option::Some(index))
            {
                "**adapter_setting".into()
            } else {
                "*adapter_setting".into()
            }
        } else {
            format!("settings.f{index}")
        };
        if owned && !ownership::copy(kind, self.program) {
            self.output
                .text
                .append_code(format_args!("({name}).clone()"));
        } else {
            self.borrowed_value(&name, kind, Storage::Owned);
        }
    }

    fn field_value(&mut self, expression: &Expression, base: &Expression, field: usize) {
        let access = self.access(expression.span);
        let optional = matches!(expression.value_type, Type::Optional(_));
        if access == Access::Borrow && !optional {
            self.put("&");
        }
        self.put("(");
        // 直接投影只借用字段；先借用整条记录会阻止其他字段分别移动。
        if let ExpressionKind::Variable(local) = base.kind {
            self.output.text.append_code(format_args!("v{local}"));
        } else {
            self.expression(base, access == Access::Move);
        }
        self.output.text.append_code(format_args!(
            ").{}",
            types::field(&base.value_type, field, self.program)
        ));
        if access == Access::Clone {
            self.put(".clone()");
        }
        if access == Access::Borrow
            && let Type::Optional(inner) = &expression.value_type
        {
            self.put(if matches!(inner.as_ref(), Type::Text | Type::List(_)) {
                ".as_deref()"
            } else {
                ".as_ref()"
            });
        }
    }

    pub(super) fn number(&mut self, value: Number) {
        types::number(value, &mut self.output.text);
    }

    pub(super) fn call(&mut self, target: usize, values: &[Expression], propagate: bool) {
        if self.entry_projection(target, values) {
            return;
        }
        self.invocation(target, values);
        if self.program.functions[target].effects.suspends {
            self.put(".await");
        }
        if propagate && !self.program.functions[target].failures.is_empty() {
            self.put("?");
        }
    }

    pub(super) fn invocation(&mut self, target: usize, values: &[Expression]) {
        self.invocation_trace(target, values, "&mut None");
    }
    pub(super) fn invocation_trace(&mut self, target: usize, values: &[Expression], trace: &str) {
        self.output.text.append_code(format_args!(
            "{}(",
            symbol(&self.program.functions[target].signature.name)
        ));
        if self.program.functions[target].test_trace {
            self.put(trace);
            self.put(",");
        }
        if self.program.functions[target].effects.request {
            self.put("request_context,");
        }
        if self.program.functions[target].effects.identity {
            self.put("identity,");
        }
        if self.program.functions[target].effects.session {
            self.put("session,");
        }
        if self.program.functions[target].effects.entry_namespace {
            self.put("entry_namespace,");
        }
        if self.program.functions[target].effects.scope() {
            self.put("task_scope,");
        }
        if self.program.functions[target].effects.database {
            self.put("database, db_context,");
        }
        if self.program.functions[target].uses_settings {
            self.put("settings,");
        }
        if self.program.functions[target].adapter_setting.is_some() {
            self.put("adapter_setting,");
        }
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                self.put(",");
            }
            self.expression(
                value,
                self.decisions[target].parameters[index] == Storage::Owned,
            );
        }
        self.put(")");
    }
}
