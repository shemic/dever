//! 记录和 choice 按声明字段一次构造；不补缺字段、不推测失败分支。

use super::Checker;
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};

impl Checker<'_> {
    pub(super) fn variant(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let Some((definition, variant)) = self.types.variant(name, span.source, expected) else {
            return Ok(None);
        };
        self.types.access(definition, span)?;
        let types = self.types;
        let Shape::Choice(variants) = &types.definitions[definition].shape else {
            unreachable!()
        };
        let fields = &variants[variant].fields;
        if fields.len() != arguments.len() {
            return Err(Diagnostic::new(
                "C005",
                "choice payload argument count differs",
                span,
            ));
        }
        let values = arguments
            .iter()
            .zip(fields)
            .map(|(value, field)| self.field_value(value, field))
            .collect::<Result<_, _>>()?;
        Ok(Some(Self::node(
            ExpressionKind::Variant(definition, variant, values),
            Type::Named(definition),
            span,
        )))
    }

    pub(super) fn record(
        &mut self,
        name: &str,
        values: &[(String, ast::Expression)],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let types = self.types;
        let definition = types
            .named(name, span.source)
            .ok_or_else(|| Diagnostic::new("C004", "unknown record type", span))?;
        types.access(definition, span)?;
        let Shape::Record(fields) = &types.definitions[definition].shape else {
            return Err(Diagnostic::new(
                "C005",
                "record construction requires a record type",
                span,
            ));
        };
        for field in fields {
            types.field_access(definition, field, span)?;
        }
        if fields.len() != values.len() {
            return Err(Diagnostic::new(
                "C005",
                "record construction must provide every declared field once",
                span,
            ));
        }
        let mut seen = vec![false; fields.len()];
        let mut checked = Vec::new();
        for (name, value) in values {
            let field = fields
                .iter()
                .position(|field| field.name == *name)
                .ok_or_else(|| {
                    Diagnostic::new("C004", format!("unknown field {name}"), value.span)
                })?;
            if seen[field] {
                return Err(Diagnostic::new(
                    "C005",
                    "duplicate record field",
                    value.span,
                ));
            }
            seen[field] = true;
            checked.push((field, self.field_value(value, &fields[field])?));
        }
        // 保存源码求值顺序与目标字段位置，不为字段排序改变失败顺序。
        Ok(Self::node(
            ExpressionKind::Record(definition, checked),
            Type::Named(definition),
            span,
        ))
    }

    pub(super) fn select(
        &self,
        mut base: Expression,
        name: &str,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let (index, field) = self.member(&base.value_type, name, span)?;
        if name == "items"
            && let ExpressionKind::Builtin(Builtin::Database { operation, .. }, _) = &mut base.kind
            && matches!(operation, DatabaseOp::Page { .. })
        {
            *operation = DatabaseOp::PageItems;
            base.value_type = field.kind;
            base.span = span;
            return Ok(base);
        }
        let range = field.guaranteed_range();
        Ok(Expression {
            kind: ExpressionKind::Field(Box::new(base), index),
            value_type: field.kind,
            range,
            known_bool: None,
            span,
        })
    }

    // 读取与更新共用字段身份和私有访问检查，内建 MapEntry 只提供 key/value。
    pub fn member(
        &self,
        kind: &Type,
        name: &str,
        span: Span,
    ) -> Result<(usize, Field), Diagnostic> {
        let fields = match kind {
            Type::Named(index) => {
                let Shape::Record(fields) = &self.types.definitions[*index].shape else {
                    return Err(Diagnostic::new(
                        "C005",
                        "choice payload must be selected by rule",
                        span,
                    ));
                };
                fields
            }
            Type::Outputs(index) => {
                &self.functions[*index]
                    .as_ref()
                    .expect("checked callee")
                    .signature
                    .outputs
            }
            Type::Upload => {
                let (index, kind) = match name {
                    "filename" => (0, Type::Text),
                    "content_type" => (1, Type::Text),
                    "size" => (2, Type::Int),
                    _ => return Err(Diagnostic::new("C004", "unknown Upload field", span)),
                };
                return Ok((
                    index,
                    Field {
                        model: None,
                        name: name.into(),
                        kind,
                        range: None,
                        private: false,
                        span,
                    },
                ));
            }
            Type::MapEntry(key, value) => {
                let (index, kind) = match name {
                    "key" => (0, key),
                    "value" => (1, value),
                    _ => return Err(Diagnostic::new("C004", "unknown MapEntry field", span)),
                };
                return Ok((
                    index,
                    Field {
                        model: None,
                        name: name.into(),
                        kind: kind.as_ref().clone(),
                        range: None,
                        private: false,
                        span,
                    },
                ));
            }
            Type::Optional(_) => {
                return Err(Diagnostic::new(
                    "C005",
                    "nullable value must be narrowed before field access",
                    span,
                ));
            }
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "field access requires a record",
                    span,
                ));
            }
        };
        let index = fields
            .iter()
            .position(|field| field.name == name)
            .ok_or_else(|| Diagnostic::new("C004", format!("unknown field {name}"), span))?;
        let field = &fields[index];
        if let Type::Named(definition) = kind {
            self.types.field_access(*definition, field, span)?;
        }
        Ok((index, field.clone()))
    }
}
