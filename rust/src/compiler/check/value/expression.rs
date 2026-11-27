//! 先绑定调用和具体值类型，错误集合向调用方传播；没有动态值或备用解析。

use super::Checker;
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic};

impl Checker<'_> {
    pub(super) fn raw(
        &mut self,
        expression: &ast::Expression,
        expected: Option<&Type>,
    ) -> Result<Expression, Diagnostic> {
        let span = expression.span;
        let declared = expected;
        let expected = match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        match &expression.kind {
            ast::ExpressionKind::Rule(rule) => {
                super::super::program::rule::inline(self, rule, declared, span)
            }
            ast::ExpressionKind::Loop(l) => {
                let kind = declared.ok_or_else(|| {
                    Diagnostic::new("C005", "inline loop needs a result type here", span)
                })?;
                let field = Field {
                    name: String::new(),
                    kind: kind.clone(),
                    span,
                    model: None,
                    private: false,
                    range: None,
                };
                let scope = (
                    self.names.clone(),
                    self.ranges.clone(),
                    self.bools.clone(),
                    self.variants.clone(),
                );
                let checked = super::super::program::iteration::check(self, &[field], l)?;
                (self.names, self.ranges, self.bools, self.variants) = scope;
                Ok(Self::node(
                    ExpressionKind::Loop(Box::new(checked)),
                    kind.clone(),
                    span,
                ))
            }
            ast::ExpressionKind::Channel(element, capacity) => {
                self.channel_new(element, capacity, span)
            }
            ast::ExpressionKind::Literal(ast::Literal::Number(text)) => {
                let context = match expected {
                    Some(Type::Optional(inner)) => Some(inner.as_ref()),
                    other => other,
                };
                let kind = match context {
                    Some(Type::Decimal) => Type::Decimal,
                    Some(Type::Float) => Type::Float,
                    _ => numeric::Number::literal_type(text),
                };
                let value = numeric::Number::parse(text, &kind)
                    .map_err(|message| Diagnostic::new("C008", message, span))?;
                Ok(Expression {
                    kind: ExpressionKind::Number(value),
                    value_type: kind,
                    range: Some(numeric::Range::point(value)),
                    known_bool: None,
                    span,
                })
            }
            ast::ExpressionKind::Literal(ast::Literal::Text(value)) => Ok(Self::node(
                ExpressionKind::Text(value.clone()),
                Type::Text,
                span,
            )),
            ast::ExpressionKind::Literal(ast::Literal::Bool(value)) => {
                let mut expression = Self::node(ExpressionKind::Bool(*value), Type::Bool, span);
                expression.known_bool = Some(*value);
                Ok(expression)
            }
            ast::ExpressionKind::Literal(ast::Literal::Null) => {
                Ok(Self::node(ExpressionKind::Null, Type::Null, span))
            }
            ast::ExpressionKind::Name(name) => {
                if let Some(&local) = self.names.get(name) {
                    return Ok(self.variable(local, span));
                }
                if let Some(value) = self.setting(name, span)? {
                    return Ok(value);
                }
                if let Some(value) = self.constant(name, span)? {
                    return Ok(value);
                }
                if let Some(error) = ApiError::parse(name) {
                    return Ok(Self::node(
                        ExpressionKind::ApiError(error),
                        Type::ApiError,
                        span,
                    ));
                }
                self.variant(name, &[], expected, span)?.ok_or_else(|| {
                    Diagnostic::new("C004", format!("unknown or unassigned value {name}"), span)
                })
            }
            ast::ExpressionKind::Field(base, field) => {
                if let Some(path) = expression.path()
                    && !self.names.contains_key(path.split('.').next().unwrap())
                    && let Some(value) = self.setting(&path, span)?
                {
                    return Ok(value);
                }
                if let Some(path) = expression.path()
                    && !self.names.contains_key(path.split('.').next().unwrap())
                    && let Some(value) = self.constant(&path, span)?
                {
                    return Ok(value);
                }
                if let Some(path) = expression.path()
                    && let Some(variant) = self.variant(&path, &[], expected, span)?
                {
                    return Ok(variant);
                }
                let base = self.expression(base, None)?;
                self.select(base, field, span)
            }
            ast::ExpressionKind::Call(target, arguments) => {
                self.call_value(target, arguments, declared, span)
            }
            ast::ExpressionKind::Unary(operator, value) => {
                self.unary(operator, value, expected, span)
            }
            ast::ExpressionKind::Binary(operator, left, right) => {
                self.binary(operator, left, right, expected, span)
            }
            ast::ExpressionKind::Record(name, values) => self.record(name, values, span),
            ast::ExpressionKind::List(values) => {
                let mut element = match expected {
                    Some(Type::List(element)) => Some(element.as_ref().clone()),
                    _ => None,
                };
                let mut checked = Vec::new();
                for value in values {
                    let value = self.expression(value, element.as_ref())?;
                    if element.is_none() {
                        element = Some(value.value_type.clone());
                    }
                    checked.push(value);
                }
                let element = element.ok_or_else(|| {
                    Diagnostic::new("C005", "empty list requires a declared element type", span)
                })?;
                self.types.validate(&element, span)?;
                Ok(Self::node(
                    ExpressionKind::List(checked),
                    Type::List(Box::new(element)),
                    span,
                ))
            }
            ast::ExpressionKind::Map(values) => {
                let (mut key, mut value_type) = match expected {
                    Some(Type::Map(key, value)) => {
                        (Some(key.as_ref().clone()), Some(value.as_ref().clone()))
                    }
                    _ => (None, None),
                };
                let mut checked = Vec::new();
                for (name, value) in values {
                    let name = self.expression(name, key.as_ref())?;
                    let value = self.expression(value, value_type.as_ref())?;
                    if key.is_none() {
                        key = Some(name.value_type.clone());
                        value_type = Some(value.value_type.clone());
                    }
                    checked.push((name, value));
                }
                let (Some(key), Some(value)) = (key, value_type) else {
                    return Err(Diagnostic::new(
                        "C005",
                        "empty map requires declared key and value types",
                        span,
                    ));
                };
                let kind = Type::Map(Box::new(key), Box::new(value));
                self.types.validate(&kind, span)?;
                let unique_keys = map_keys(&checked)?;
                Ok(Self::node(
                    ExpressionKind::Map {
                        entries: checked,
                        unique_keys,
                    },
                    kind,
                    span,
                ))
            }
        }
    }
    fn call_value(
        &mut self,
        target: &ast::Expression,
        arguments: &[ast::Expression],
        declared: Option<&Type>,
        span: crate::syntax::source::Span,
    ) -> Result<Expression, Diagnostic> {
        let expected = match declared {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        if let Some(&edge) = self.calls.by_span.get(&(self.caller, span)) {
            let target = self.calls.edges[edge].target;
            let mut expression = self.call(target, arguments, span)?;
            let function = self.functions[target].as_ref().expect("checked callee");
            if function.failure_summary.output.is_none() {
                expression.value_type = Type::Never;
            }
            self.failures.extend(&function.failures);
            self.unknown_failures |= function.unknown_failures;
            return Ok(expression);
        }
        let name = target.path().ok_or_else(|| {
            Diagnostic::new(
                "C004",
                "calls require a statically named target",
                target.span,
            )
        })?;
        if matches!(
            name.as_str(),
            "run" | "parallel" | "blocking" | "wait" | "stop" | "timeout" | "race" | "group"
        ) {
            return self.task(&name, arguments, span, true);
        }
        if name == "result" {
            let [call] = arguments else {
                return Err(Diagnostic::new("C005", "result requires one call", span));
            };
            return self.capture(call, expected, span);
        }
        if matches!(name.as_str(), "send" | "receive" | "close") {
            return self.channel_operation(&name, arguments, span);
        }
        if name == "stream" {
            return self.stream(arguments, expected, span);
        }
        if name == "dever.system.taskTicks" {
            return self.ticks(arguments, span);
        }
        if name == "fail" {
            if arguments.len() != 1 {
                return Err(Diagnostic::new("C005", "fail requires one error", span));
            }
            let value = self.expression(&arguments[0], None)?;
            let error = self.error(value)?;
            return Ok(Self::node(
                ExpressionKind::Fail(Box::new(error)),
                Type::Never,
                span,
            ));
        }
        if let Some(value) = self.database(&name, arguments, span, true)? {
            return Ok(value);
        }
        if let Some(value) = self.test_operation(&name, arguments, span)? {
            return Ok(value);
        }
        if let Some(value) = self.request(&name, arguments, span)? {
            return Ok(value);
        }
        if let Some(value) = self.identity(&name, arguments, declared, span)? {
            return Ok(value);
        }
        if let Some(value) = self.authorization(&name, arguments, span)? {
            return Ok(value);
        }
        if let Some(value) = self.session(&name, arguments, span)? {
            return Ok(value);
        }
        if let Some(variant) = self.variant(&name, arguments, expected, span)? {
            return Ok(variant);
        }
        if name == "dever.json.decode" {
            self.decode_json(arguments, declared, span, true)
        } else {
            self.builtin(&name, arguments, expected, span)
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
enum ConstantKey<'a> {
    Bool(bool),
    Int(i64),
    Text(&'a str),
    Variant(usize, usize),
}

fn map_keys(entries: &[(Expression, Expression)]) -> Result<bool, Diagnostic> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = true;
    for (key, _) in entries {
        let constant = match &key.kind {
            ExpressionKind::Text(value) => Some(ConstantKey::Text(value)),
            ExpressionKind::Variant(definition, variant, fields) if fields.is_empty() => {
                Some(ConstantKey::Variant(*definition, *variant))
            }
            _ if key.known_bool.is_some() => Some(ConstantKey::Bool(key.known_bool.unwrap())),
            _ => key
                .range
                .and_then(|range| match (range.minimum, range.maximum) {
                    (numeric::Number::Int(a), numeric::Number::Int(b)) if a == b => {
                        Some(ConstantKey::Int(a))
                    }
                    _ => None,
                }),
        };
        if let Some(constant) = constant {
            if !seen.insert(constant) {
                return Err(Diagnostic::new("C005", "duplicate Map key", key.span));
            }
        } else {
            unique = false;
        }
    }
    Ok(unique)
}
