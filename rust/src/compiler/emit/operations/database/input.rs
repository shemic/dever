//! 写入合同集中在这里；普通内部调用不再检查 Model 已保证的字段。
use super::*;
use crate::compiler::emit::AppendCode;
use std::borrow::Cow;
impl Writer<'_> {
    pub(super) fn prepare_model(&mut self, values: &[Expression]) -> Vec<*const Expression> {
        let mut prepared = Vec::new();
        for value in values {
            let value = if let ExpressionKind::Builtin(Builtin::ModelInput { .. }, arguments) =
                &value.kind
            {
                &arguments[0]
            } else {
                value
            };
            let pointer = std::ptr::from_ref(value);
            // 生成字段属于存储操作；业务实参先求值，其失败不归 result(model...) 捕获。
            if !matches!(
                value.kind,
                ExpressionKind::Builtin(Builtin::ModelNow | Builtin::ModelUuid, _)
            ) && !self.prepared.contains_key(&pointer)
            {
                self.prepare(value, Storage::Owned, &value.value_type);
                prepared.push(pointer);
            }
        }
        prepared
    }

    pub(super) fn model_parameter(&mut self, value: &Expression) {
        if matches!(value.kind, ExpressionKind::Null) {
            self.put("dever_runtime::database::Parameter::Null");
            return;
        }
        self.output.text.append_code(format_args!(
            "{{ let value: {} = ",
            types::name(&value.value_type, Storage::Owned, self.program)
        ));
        let input = if let ExpressionKind::Builtin(
            Builtin::ModelInput {
                record,
                field,
                write,
            },
            arguments,
        ) = &value.kind
        {
            Some((*record, *field, *write, &arguments[0]))
        } else {
            None
        };
        self.expression(input.map_or(value, |(_, _, _, v)| v), true);
        self.put("; ");
        if let Some((record, field, write, input)) = input {
            let Shape::Record(fields) = &self.program.definitions[record].shape else {
                unreachable!()
            };
            if matches!(value.value_type, Type::List(_)) {
                self.put("if value.len()>100 { return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"in accepts at most 100 values\")); }");
                if let Some(mode) = fields[field].text_normalization() {
                    self.output.text.append_code(format_args!("let value=value.into_iter().map(|v| dever_runtime::value::text::normalize(v,dever_runtime::value::text::TextMode::{mode:?})).collect::<Vec<_>>();"));
                }
                self.put("dever_runtime::database::Parameter::Text(dever_runtime::wire::json::Json::encode(&value).map_err(|e|dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,e))?.into_text()) }");
                return;
            }
            if write {
                self.model_input(record, field, true, input.range);
            } else if let Some(mode) = fields[field].text_normalization() {
                self.normalize_text(mode, matches!(value.value_type, Type::Optional(_)));
            }
            if let Some((precision, scale)) = fields[field].model.as_ref().and_then(|m| m.decimal) {
                let optional = matches!(value.value_type, Type::Optional(_));
                if optional {
                    self.put("match value { None=>dever_runtime::database::Parameter::Null, Some(value)=>");
                }
                self.output.text.append_code(format_args!("dever_runtime::database::Parameter::Text(dever_runtime::database::scalar::decimal::parameter(value,{precision},{scale},storage.is_postgres())?)"));
                if optional {
                    self.put(" }");
                }
                self.put(" }");
                return;
            }
        }
        self.parameter(&value.value_type, "value");
        self.put(" }");
    }
    pub(super) fn model_column(&mut self, field: &Field, index: usize) {
        if let Type::Named(definition) = field.kind
            && self.program.definitions[definition].related
        {
            self.put(&types::variant(self.program, definition, 0));
            return;
        }
        if let Some((precision, scale)) = field.model.as_ref().and_then(|m| m.decimal) {
            let optional = matches!(field.kind, Type::Optional(_));
            if optional {
                self.output.text.append_code(format_args!("row.get::<Option<String>>({index})?.map(|value| row.decimal(&value,{precision},{scale})).transpose()?"));
            } else {
                self.output.text.append_code(format_args!(
                    "row.decimal(&row.get::<String>({index})?,{precision},{scale})?"
                ));
            }
        } else {
            self.column(&field.kind, index);
        }
    }

    fn normalize_text(&mut self, mode: TextMode, optional: bool) {
        self.put("let value = ");
        if optional {
            self.put("value.map(|value| ");
        }
        self.output.text.append_code(format_args!("dever_runtime::value::text::normalize(value,dever_runtime::value::text::TextMode::{mode:?})"));
        if optional {
            self.put(")");
        }
        self.put(";");
    }

    pub(super) fn model_input(
        &mut self,
        record: usize,
        index: usize,
        normalize: bool,
        actual: Option<numeric::Range>,
    ) {
        let Shape::Record(fields) = &self.program.definitions[record].shape else {
            unreachable!()
        };
        let field = &fields[index];
        let (kind, optional) = match &field.kind {
            Type::Optional(inner) => (inner.as_ref(), true),
            kind => (kind, false),
        };
        let model = field.model.as_deref();
        let mode = field.text_normalization().filter(|_| normalize);
        let range = field
            .range
            .filter(|range| !actual.is_some_and(|actual| range.contains(actual)));
        // 无转换或校验时直接传值，不为可空标量生成恒等 map/transpose。
        if mode.is_none()
            && model.and_then(|m| m.length).is_none()
            && range.is_none()
            && *kind != Type::Float
        {
            return;
        }
        if optional {
            self.put(
                "let value = value.map(|value| -> Result<_,dever_runtime::database::Error> { ",
            );
        }
        if let Some(mode) = mode {
            self.normalize_text(mode, false);
        }
        if let Some((min, max)) = model.and_then(|m| m.length) {
            let length = if *kind == Type::Text {
                "value.chars().count()"
            } else {
                "value.len()"
            };
            self.output.text.append_code(format_args!("if !({min}..={max}).contains(&({length})) {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,{:?})); }}",format!("Model field {} length is out of range",field.name)));
        }
        // 参数、check/rule 和字段读取已有的范围证明直接用于写入，不重复检查。
        if let Some(range) = range {
            self.put("if value < ");
            self.number(range.minimum);
            self.put(" || value > ");
            self.number(range.maximum);
            self.output.text.append_code(format_args!(" {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,{:?})); }}",format!("Model field {} is out of range",field.name)));
        }
        if *kind == Type::Float {
            self.put("if !value.is_finite() { return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"Model Float must be finite\")); }");
        }
        if optional {
            self.put("Ok(value) }).transpose()?;");
        }
    }
}

// PostgreSQL 接收文本参数后由自身 NUMERIC 转换；SQLite 保留精确排序键。
pub(super) fn postgres_sql<'s>(sql: &'s str, values: &[Expression]) -> Cow<'s, str> {
    postgres_parameters(sql, values.iter().map(|v| &v.value_type))
}

pub(super) fn postgres_parameters<'s, 'a>(
    sql: &'s str,
    kinds: impl Iterator<Item = &'a Type>,
) -> Cow<'s, str> {
    let mut decimals = Vec::new();
    for (i, kind) in kinds.enumerate() {
        if matches!(kind, Type::Decimal)
            || matches!(kind, Type::Optional(inner) if **inner == Type::Decimal)
        {
            decimals.resize(i + 1, false);
            decimals[i] = true;
        }
    }
    if decimals.is_empty() {
        return Cow::Borrowed(sql);
    }
    let mut result = String::with_capacity(sql.len());
    let mut parts = sql.split('$');
    result.push_str(parts.next().unwrap());
    for part in parts {
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        let (index, rest) = part.split_at(digits);
        let position = index.parse::<usize>().expect("compiled SQL parameter");
        if decimals.get(position - 1) == Some(&true) {
            result.append_code(format_args!("CAST(CAST(${index} AS TEXT) AS NUMERIC)"));
        } else {
            result.append_code(format_args!("${index}"));
        }
        result.push_str(rest);
    }
    Cow::Owned(result)
}
