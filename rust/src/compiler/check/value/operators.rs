//! 运算符在这里决定具体输入和输出类型，生成器不重新推断数值提升。

use super::{Checker, numeric};
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};

impl Checker<'_> {
    pub(super) fn unary(
        &mut self,
        operator: &str,
        value: &ast::Expression,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if operator == "-"
            && let ast::ExpressionKind::Literal(ast::Literal::Number(text)) = &value.kind
        {
            let kind = match expected {
                Some(Type::Decimal) => Type::Decimal,
                Some(Type::Float) => Type::Float,
                _ => numeric::Number::literal_type(text),
            };
            let value = numeric::Number::parse(&format!("-{text}"), &kind)
                .map_err(|message| Diagnostic::new("C008", message, span))?;
            return Ok(Expression {
                kind: ExpressionKind::Number(value),
                value_type: kind,
                range: Some(numeric::Range::point(value)),
                known_bool: None,
                span,
            });
        }
        let value = self.expression(
            value,
            if operator == "not" {
                Some(&Type::Bool)
            } else {
                expected
            },
        )?;
        let (operation, range, known_bool) = match (operator, &value.value_type) {
            ("not", Type::Bool) => (Unary::Not, None, value.known_bool.map(|value| !value)),
            ("-", Type::Int | Type::Decimal | Type::Float) => {
                (Unary::Negate, numeric::negate(value.range, span)?, None)
            }
            _ => return Err(Diagnostic::new("C005", "invalid unary operand type", span)),
        };
        let kind = value.value_type.clone();
        Ok(Expression {
            kind: ExpressionKind::Unary(operation, Box::new(value)),
            value_type: kind,
            range,
            known_bool,
            span,
        })
    }

    pub(super) fn binary(
        &mut self,
        operator: &str,
        left: &ast::Expression,
        right: &ast::Expression,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let operation = match operator {
            "+" => Binary::Add,
            "-" => Binary::Subtract,
            "*" => Binary::Multiply,
            "/" => Binary::Divide,
            "//" => Binary::Quotient,
            "%" => Binary::Remainder,
            "==" => Binary::Equal,
            "!=" => Binary::NotEqual,
            "<" => Binary::Less,
            "<=" => Binary::LessEqual,
            ">" => Binary::Greater,
            ">=" => Binary::GreaterEqual,
            "and" => Binary::And,
            "or" => Binary::Or,
            _ => unreachable!("parsed operator"),
        };
        let logical = matches!(operation, Binary::And | Binary::Or);
        let comparison = matches!(
            operation,
            Binary::Equal
                | Binary::NotEqual
                | Binary::Less
                | Binary::LessEqual
                | Binary::Greater
                | Binary::GreaterEqual
        );
        let context = if logical {
            Some(&Type::Bool)
        } else if matches!(operation, Binary::Quotient | Binary::Remainder) {
            Some(&Type::Int)
        } else if comparison {
            None
        } else {
            expected.filter(|kind| matches!(kind, Type::Int | Type::Decimal | Type::Float))
        };
        let (mut left, mut right) = self.binary_values(comparison, context, left, right)?;
        let null_comparison =
            matches!(left.kind, ExpressionKind::Null) || matches!(right.kind, ExpressionKind::Null);
        if comparison
            && !null_comparison
            && (self.sensitive(&left.value_type) || self.sensitive(&right.value_type))
        {
            return Err(Diagnostic::new("C005", "Secret cannot be compared", span));
        }
        if comparison
            && !null_comparison
            && resource(&left.value_type, &self.types.definitions, |index| {
                &self.functions[index].as_ref().unwrap().signature.outputs
            })
        {
            return Err(Diagnostic::new(
                "C005",
                "resource handles cannot be compared",
                span,
            ));
        }
        let mut known = None;
        if matches!(operation, Binary::Equal | Binary::NotEqual) {
            if left.value_type == Type::Null && right.value_type == Type::Null {
                let mut value = Self::node(
                    ExpressionKind::Bool(operation == Binary::Equal),
                    Type::Bool,
                    span,
                );
                value.known_bool = Some(operation == Binary::Equal);
                return Ok(value);
            }
            let null =
                matches!(left.value_type, Type::Null) || matches!(right.value_type, Type::Null);
            let optional = matches!(left.value_type, Type::Optional(_))
                || matches!(right.value_type, Type::Optional(_));
            if null && !optional {
                known = Some(
                    (left.value_type == Type::Null && right.value_type == Type::Null)
                        == (operation == Binary::Equal),
                );
            }
            let common = match (&left.value_type, &right.value_type) {
                (Type::Optional(inner), kind) | (kind, Type::Optional(inner))
                    if **inner == *kind || *kind == Type::Null =>
                {
                    Some(Type::Optional(inner.clone()))
                }
                (Type::Null, kind) | (kind, Type::Null) if *kind != Type::Null => {
                    Some(Type::Optional(Box::new(kind.clone())))
                }
                _ => None,
            };
            if let Some(kind) = common {
                left = Self::coerce(left, &kind)?;
                right = Self::coerce(right, &kind)?;
            }
        }
        if matches!(
            (&left.value_type, &right.value_type),
            (Type::Int, Type::Decimal) | (Type::Decimal, Type::Int)
        ) || (operation == Binary::Divide
            && left.value_type == Type::Int
            && right.value_type == Type::Int)
        {
            left = Self::coerce(left, &Type::Decimal)?;
            right = Self::coerce(right, &Type::Decimal)?;
        }
        if left.value_type != right.value_type {
            return Err(Diagnostic::new(
                "C005",
                "binary operands have different types",
                span,
            ));
        }
        let kind = &left.value_type;
        let numeric = matches!(kind, Type::Int | Type::Decimal | Type::Float);
        let valid = match operation {
            Binary::And | Binary::Or => *kind == Type::Bool,
            Binary::Equal | Binary::NotEqual => {
                !matches!(kind, Type::Unit | Type::Never | Type::ApiError)
            }
            Binary::Less | Binary::LessEqual | Binary::Greater | Binary::GreaterEqual => {
                numeric
                    || matches!(
                        kind,
                        Type::Text
                            | Type::Bool
                            | Type::ModelId(_)
                            | Type::DateTime
                            | Type::Date
                            | Type::Time
                            | Type::Duration
                    )
            }
            Binary::Quotient | Binary::Remainder => *kind == Type::Int,
            Binary::Add => numeric || *kind == Type::Text,
            _ => numeric,
        };
        if !valid {
            return Err(Diagnostic::new(
                "C005",
                "operator is not defined for these operands",
                span,
            ));
        }
        let value_type = if comparison || logical {
            Type::Bool
        } else {
            kind.clone()
        };
        let range = if !comparison && !logical && numeric {
            numeric::calculate(operation, left.range, right.range, span)?
        } else {
            None
        };
        if logical {
            known = match (operation, left.known_bool, right.known_bool) {
                (Binary::And, Some(false), _) | (Binary::And, _, Some(false)) => Some(false),
                (Binary::Or, Some(true), _) | (Binary::Or, _, Some(true)) => Some(true),
                (_, Some(left), Some(right)) => Some(if operation == Binary::And {
                    left && right
                } else {
                    left || right
                }),
                _ => None,
            };
        } else if comparison && known.is_none() {
            known = numeric::compare(operation, &left, &right);
        }
        Ok(Expression {
            kind: ExpressionKind::Binary(operation, Box::new(left), Box::new(right)),
            value_type,
            range,
            known_bool: known,
            span,
        })
    }

    fn binary_values(
        &mut self,
        comparison: bool,
        context: Option<&Type>,
        left: &ast::Expression,
        right: &ast::Expression,
    ) -> Result<(Expression, Expression), Diagnostic> {
        // 短分支名在左侧时从右侧类型取得上下文；只改变检查顺序，不改变 IR 求值顺序。
        let short_left = comparison
            && matches!(&left.kind, ast::ExpressionKind::Name(name)
                if name.chars().next().is_some_and(char::is_uppercase)
                    && !self.names.contains_key(name));
        let checked_right = if short_left {
            Some(self.expression(right, None)?)
        } else {
            None
        };
        let left = self.expression(
            left,
            checked_right
                .as_ref()
                .map(|value| &value.value_type)
                .or(context),
        )?;
        // 已知类型提供 choice 短名的上下文；不同数值类型的提升仍在下方统一决定。
        let hint = if comparison
            && !matches!(right.kind, ast::ExpressionKind::Literal(ast::Literal::Null))
            && matches!(left.value_type, Type::Named(_) | Type::Optional(_))
        {
            Some(&left.value_type)
        } else {
            context
        };
        let right = match checked_right {
            Some(value) => value,
            None => self.expression(right, hint)?,
        };
        Ok((left, right))
    }

    pub(super) fn builtin(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if matches!(
            name,
            "dever.system.timeNow"
                | "dever.system.timeSleep"
                | "dever.system.timeUnixMillis"
                | "dever.system.timeMonotonicNanos"
        ) {
            return self.clock(name, arguments, span);
        }
        if name.starts_with("dever.system.time") {
            return self.calendar(name, arguments, span);
        }
        if name.starts_with("dever.system.json") {
            return self.json(name, arguments, span);
        }
        if name.starts_with("dever.system.bytes") {
            return self.bytes(name, arguments, span);
        }
        if name.starts_with("dever.system.") {
            return self.standard(name, arguments, span);
        }
        let (operation, count) = match name {
            "length" => (Builtin::Length, 1),
            "append" => (Builtin::Append, 2),
            "get" => (Builtin::Get, 2),
            "contains" => (Builtin::Contains, 2),
            "put" => (Builtin::Put, 3),
            "remove" => (Builtin::Remove, 2),
            "entries" => (Builtin::Entries, 1),
            _ => {
                return Err(Diagnostic::new(
                    "C004",
                    format!("unknown call {name}"),
                    span,
                ));
            }
        };
        if arguments.len() != count {
            return Err(Diagnostic::new(
                "C005",
                "builtin argument count differs",
                span,
            ));
        }
        // 返回同种集合的操作沿用调用处合同，空集合无需额外局部标注或包装函数。
        let context = expected.filter(|kind| {
            matches!(
                (&operation, kind),
                (Builtin::Append, Type::List(_))
                    | (Builtin::Put | Builtin::Remove, Type::Map(_, _))
            )
        });
        let collection = self.expression(&arguments[0], context)?;
        if operation == Builtin::Contains
            && resource(&collection.value_type, &self.types.definitions, |index| {
                &self.functions[index].as_ref().unwrap().signature.outputs
            })
        {
            return Err(Diagnostic::new(
                "C005",
                "resource handles cannot be compared by contains",
                span,
            ));
        }
        if operation == Builtin::Contains && self.sensitive(&collection.value_type) {
            return Err(Diagnostic::new(
                "C005",
                "Secret cannot be compared by contains",
                span,
            ));
        }
        let (kind, argument) = match (&operation, &collection.value_type) {
            (Builtin::Length, Type::Text | Type::Bytes | Type::List(_) | Type::Map(_, _)) => {
                (Type::Int, None)
            }
            (Builtin::Append, Type::List(item)) => {
                (collection.value_type.clone(), Some(item.as_ref().clone()))
            }
            (Builtin::Contains, Type::List(item)) => (Type::Bool, Some(item.as_ref().clone())),
            (Builtin::Get, Type::List(item)) => (Type::Optional(item.clone()), Some(Type::Int)),
            (Builtin::Get, Type::Map(key, value)) => {
                (Type::Optional(value.clone()), Some(key.as_ref().clone()))
            }
            (Builtin::Entries, Type::Map(key, value)) => (
                Type::List(Box::new(Type::MapEntry(key.clone(), value.clone()))),
                None,
            ),
            (Builtin::Put | Builtin::Remove, Type::Map(key, _)) => {
                (collection.value_type.clone(), Some(key.as_ref().clone()))
            }
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "builtin does not accept this type",
                    span,
                ));
            }
        };
        let kind = match kind {
            Type::Optional(inner) if matches!(inner.as_ref(), Type::Optional(_)) => *inner,
            other => other,
        };
        let mut values = vec![collection];
        if let Some(kind) = argument {
            values.push(self.expression(&arguments[1], Some(&kind))?);
        }
        if operation == Builtin::Put {
            let Type::Map(_, value) = &kind else {
                unreachable!()
            };
            values.push(self.expression(&arguments[2], Some(value))?);
        }
        let length = operation == Builtin::Length;
        let mut expression = Self::node(ExpressionKind::Builtin(operation, values), kind, span);
        if length {
            expression.range = Some(crate::compiler::model::numeric::Range {
                minimum: crate::compiler::model::numeric::Number::Int(0),
                maximum: crate::compiler::model::numeric::Number::Int(i64::MAX),
            });
        }
        Ok(expression)
    }
}
