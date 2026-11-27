//! 共享的具体表达式检查；结果格和普通语句使用同一调用、类型与范围合同。

mod capture;
mod construct;
mod database;
mod expression;
mod identity;
mod numeric;
mod operators;
mod primitive;
pub(super) mod task;
mod testing;

use super::{calls::Calls, types::Types};
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::collections::{BTreeSet, HashMap};

pub(super) struct Checker<'a> {
    pub test_settings: bool,
    pub setting_references: Vec<(usize, Span)>,
    pub allow_settings: bool,
    pub constants: &'a super::constants::Constants<'a>,
    pub constant_references: Vec<(usize, Span)>,
    pub caller: usize,
    pub unknown_failures: bool,
    pub types: &'a Types<'a>,
    pub calls: &'a Calls<'a>,
    pub functions: &'a [Option<Function>],
    pub locals: Vec<Field>,
    pub names: HashMap<String, usize>,
    pub ranges: HashMap<usize, numeric::Range>,
    pub failures: BTreeSet<Failure>,
    pub bools: HashMap<usize, bool>,
    pub variants: HashMap<usize, BTreeSet<usize>>,
    pub contracts: HashMap<String, Field>,
}

impl Checker<'_> {
    pub(super) fn sensitive(&self, kind: &Type) -> bool {
        sensitive(kind, &self.types.definitions, |index| {
            &self.functions[index]
                .as_ref()
                .expect("checked callee")
                .signature
                .outputs
        })
    }

    pub fn expression(
        &mut self,
        value: &ast::Expression,
        expected: Option<&Type>,
    ) -> Result<Expression, Diagnostic> {
        let expression = self.raw(value, expected)?;
        match expected {
            Some(expected) => Self::coerce(expression, expected),
            None => Ok(expression),
        }
    }

    pub fn field_value(
        &mut self,
        value: &ast::Expression,
        field: &Field,
    ) -> Result<Expression, Diagnostic> {
        let expression = self.expression(value, Some(&field.kind))?;
        if expression.value_type != Type::Never
            && let Some(required) = field.range
            && !expression
                .range
                .is_some_and(|actual| required.contains(actual))
        {
            return Err(Diagnostic::new(
                "C008",
                format!(
                    "cannot prove numeric range for {}; narrow it with check or rule",
                    field.name
                ),
                value.span,
            ));
        }
        Ok(expression)
    }

    pub fn coerce(value: Expression, expected: &Type) -> Result<Expression, Diagnostic> {
        if &value.value_type == expected || value.value_type == Type::Never {
            return Ok(value);
        }
        let span = value.span;
        let range = value.range;
        if value.value_type == Type::Int && *expected == Type::Decimal {
            let range = range.map(|range| {
                let convert = |number| {
                    let numeric::Number::Int(value) = number else {
                        unreachable!()
                    };
                    numeric::Number::Decimal(dec::Decimal128::from(value))
                };
                numeric::Range {
                    minimum: convert(range.minimum),
                    maximum: convert(range.maximum),
                }
            });
            return Ok(Expression {
                kind: ExpressionKind::DecimalFromInt(Box::new(value)),
                value_type: Type::Decimal,
                range,
                known_bool: None,
                span,
            });
        }
        if let Type::Optional(inner) = expected {
            if value.value_type == Type::Null {
                return Ok(Expression {
                    kind: ExpressionKind::Null,
                    value_type: expected.clone(),
                    range: None,
                    known_bool: None,
                    span,
                });
            }
            if !matches!(value.value_type, Type::Optional(_)) {
                let value = Self::coerce(value, inner)?;
                let range = value.range;
                return Ok(Expression {
                    kind: ExpressionKind::Some(Box::new(value)),
                    value_type: expected.clone(),
                    range,
                    known_bool: None,
                    span,
                });
            }
        }
        Err(Diagnostic::new(
            "C005",
            format!("expected {expected:?}, got {:?}", value.value_type),
            span,
        ))
    }

    pub fn error(&mut self, value: Expression) -> Result<Expression, Diagnostic> {
        if let Type::Named(definition) = value.value_type
            && !matches!(value.kind, ExpressionKind::Variant(..))
            && let Shape::Choice(variants) = &self.types.definitions[definition].shape
        {
            let selected = match value.kind {
                ExpressionKind::Variable(local) => self.variants.get(&local).cloned(),
                _ => None,
            }
            .unwrap_or_else(|| (0..variants.len()).collect());
            if !selected.is_empty() && selected.iter().all(|index| variants[*index].error) {
                self.failures.extend(
                    selected
                        .into_iter()
                        .map(|variant| Failure::Choice(definition, variant)),
                );
                return Ok(value);
            }
        }
        let failure = match value.kind {
            ExpressionKind::ApiError(error) => Failure::Api(error),
            ExpressionKind::Variant(definition, variant, _) => {
                let Shape::Choice(variants) = &self.types.definitions[definition].shape else {
                    unreachable!()
                };
                if !variants[variant].error {
                    return Err(Diagnostic::new(
                        "C011",
                        "failure requires an error variant",
                        value.span,
                    ));
                }
                Failure::Choice(definition, variant)
            }
            _ => {
                return Err(Diagnostic::new(
                    "C011",
                    "failure requires a known error value",
                    value.span,
                ));
            }
        };
        self.failures.insert(failure);
        Ok(value)
    }

    pub fn variable(&self, local: usize, span: Span) -> Expression {
        let field = &self.locals[local];
        Expression {
            kind: ExpressionKind::Variable(local),
            value_type: field.kind.clone(),
            range: self
                .ranges
                .get(&local)
                .copied()
                .or_else(|| field.guaranteed_range()),
            known_bool: self.bools.get(&local).copied(),
            span,
        }
    }

    pub fn bind(
        &mut self,
        name: String,
        value_type: Type,
        range: Option<numeric::Range>,
        known_bool: Option<bool>,
        span: Span,
    ) -> usize {
        let local = self.locals.len();
        self.names.insert(name.clone(), local);
        if let Some(value) = known_bool {
            self.bools.insert(local, value);
        }
        self.locals.push(Field {
            model: None,
            name,
            kind: value_type,
            range,
            private: false,
            span,
        });
        local
    }

    fn node(kind: ExpressionKind, value_type: Type, span: Span) -> Expression {
        Expression {
            kind,
            value_type,
            range: None,
            known_bool: None,
            span,
        }
    }
}
