//! 默认值和存储修饰只定义一次；写入端使用已解析的字段合同。
use super::*;
use crate::compiler::model::{Expression, ExpressionKind, ModelField, TextMode};
impl Types<'_> {
    pub(crate) fn model_options(
        &self,
        field: &ast::Field,
        kind: &Type,
    ) -> Result<Option<Box<ModelField>>, Diagnostic> {
        let options = !field.modifiers.is_empty() || !field.kind.parameters.is_empty();
        if self.modules[field.span.source].role != Role::Model {
            if options {
                return Err(Diagnostic::new(
                    "C005",
                    "storage constraints belong to Model fields",
                    field.span,
                ));
            }
            return Ok(None);
        }
        let scalar = match kind {
            Type::Optional(inner) => inner.as_ref(),
            kind => kind,
        };
        let mut model = ModelField::default();
        if !field.kind.parameters.is_empty() {
            let bounds = field
                .kind
                .parameters
                .iter()
                .map(|s| s.parse::<usize>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    Diagnostic::new(
                        "C005",
                        "storage bounds must be nonnegative integers",
                        field.span,
                    )
                })?;
            match (scalar, bounds.as_slice()) {
                (Type::Text | Type::Bytes, &[min, max]) if min <= max => {
                    model.length = Some((min, max))
                }
                (Type::Decimal, &[precision, scale])
                    if (1..=34).contains(&precision) && scale <= precision =>
                {
                    model.decimal = Some((precision as u32, scale as u32))
                }
                _ => {
                    return Err(Diagnostic::new(
                        "C005",
                        "expected Text/Bytes(min,max) or Decimal(precision,scale) storage bounds",
                        field.span,
                    ));
                }
            }
        }
        if *scalar == Type::Decimal && model.decimal.is_none() {
            return Err(Diagnostic::new(
                "C005",
                "Model Decimal requires explicit precision and scale",
                field.span,
            ));
        }
        let mut seen = HashSet::new();
        for (name, value) in &field.modifiers {
            if !seen.insert(name.as_str()) {
                return Err(Diagnostic::new(
                    "C005",
                    "duplicate field modifier",
                    field.span,
                ));
            }
            match name.as_str() {
                "name" | "description" => {
                    let ast::ExpressionKind::Literal(ast::Literal::Text(text)) =
                        &value.as_ref().unwrap().kind
                    else {
                        unreachable!()
                    };
                    if name == "name" {
                        model.display_name = Some(text.clone());
                    } else {
                        model.description = Some(text.clone());
                    }
                }
                "create" => model.create = value.clone(),
                "replace" => model.replace = value.clone(),
                "search" => model.search = value.clone(),
                "owner" => {
                    let ast::ExpressionKind::Call(target, arguments) =
                        &value.as_ref().unwrap().kind
                    else {
                        return Err(Diagnostic::new(
                            "C014",
                            "owner requires a direct trusted identity read",
                            field.span,
                        ));
                    };
                    model.owner = match target.path().as_deref() {
                        Some("dever.auth.userId") => Some(true),
                        Some("dever.auth.tenantId") => Some(false),
                        _ => {
                            return Err(Diagnostic::new(
                                "C014",
                                "owner requires userId() or tenantId()",
                                field.span,
                            ));
                        }
                    };
                    if !arguments.is_empty()
                        || !matches!(kind, Type::ModelId(_))
                        || field
                            .modifiers
                            .iter()
                            .any(|(n, _)| !matches!(n.as_str(), "owner" | "name" | "description"))
                    {
                        return Err(Diagnostic::new(
                            "C014",
                            "owner requires a non-null Model ID without storage modifiers",
                            field.span,
                        ));
                    }
                }
                "from" => {
                    let ast::ExpressionKind::Name(name) = &value.as_ref().unwrap().kind else {
                        unreachable!()
                    };
                    names::validate(name, Style::Value, field.span)?;
                    if name == &field.name || matches!(name.as_str(), "id" | "created_at") {
                        return Err(Diagnostic::new(
                            "C005",
                            "from must name a different, nongenerated column",
                            field.span,
                        ));
                    }
                    model.previous = Some(name.clone());
                }
                "default" => {
                    model.default = Some(self.model_default(value.as_ref().unwrap(), kind)?)
                }
                "external" if matches!(scalar, Type::ModelId(_)) => model.external = true,
                "external" => {
                    return Err(Diagnostic::new(
                        "C005",
                        "external requires a data ID",
                        field.span,
                    ));
                }
                "index" => model.index = true,
                "unique" => model.unique = true,
                "generated" => model.generated = true,
                "raw" | "lower" | "upper" => {
                    if *scalar != Type::Text || model.text != TextMode::Trim {
                        return Err(Diagnostic::new(
                            "C005",
                            "Text normalization modifiers are mutually exclusive",
                            field.span,
                        ));
                    }
                    model.text = match name.as_str() {
                        "raw" => TextMode::Raw,
                        "lower" => TextMode::Lower,
                        _ => TextMode::Upper,
                    };
                }
                _ => unreachable!("parsed field modifier"),
            }
        }
        if model.generated && (*kind != Type::Uuid || model.default.is_some()) {
            return Err(Diagnostic::new(
                "C005",
                "generated requires non-null Uuid without a default",
                field.span,
            ));
        }
        Ok(Some(Box::new(model)))
    }
    pub(super) fn validate_model_value(
        &self,
        value: &Expression,
        field: &Field,
    ) -> Result<(), Diagnostic> {
        let scalar = match &value.kind {
            ExpressionKind::Some(inner) => &inner.kind,
            value => value,
        };
        let model = field.model.as_ref().unwrap();
        if let ExpressionKind::Text(text) = scalar {
            let normalized = match model.text {
                TextMode::Trim => text.trim().to_owned(),
                TextMode::Raw => text.clone(),
                TextMode::Lower => text.trim().to_lowercase(),
                TextMode::Upper => text.trim().to_uppercase(),
            };
            if model
                .length
                .is_some_and(|(min, max)| !(min..=max).contains(&normalized.chars().count()))
            {
                return Err(Diagnostic::new(
                    "C005",
                    "Model literal length is outside its field bounds",
                    value.span,
                ));
            }
        }
        if let (Some(range), ExpressionKind::Number(number)) = (field.range, scalar)
            && (*number < range.minimum || *number > range.maximum)
        {
            return Err(Diagnostic::new(
                "C005",
                "Model literal is outside its field range",
                value.span,
            ));
        }
        Ok(())
    }
    pub(super) fn model_default(
        &self,
        value: &ast::Expression,
        kind: &Type,
    ) -> Result<Expression, Diagnostic> {
        let scalar = match kind {
            Type::Optional(inner) => inner.as_ref(),
            kind => kind,
        };
        let invalid = || {
            Diagnostic::new(
                "C005",
                "Model default must be a literal of its field type",
                value.span,
            )
        };
        let node = match &value.kind {
            ast::ExpressionKind::Literal(ast::Literal::Text(raw)) if *scalar == Type::Json => {
                let json = dever_runtime::wire::json::Json::from_text(raw.clone())
                    .map_err(|error| Diagnostic::new("C005", error, value.span))?;
                let (values, depth) = json.literal_shape();
                ExpressionKind::JsonLiteral {
                    raw: json.into_text(),
                    values,
                    depth,
                }
            }
            ast::ExpressionKind::Literal(ast::Literal::Text(text)) if *scalar == Type::Text => {
                ExpressionKind::Text(text.clone())
            }
            ast::ExpressionKind::Literal(ast::Literal::Bool(value)) if *scalar == Type::Bool => {
                ExpressionKind::Bool(*value)
            }
            ast::ExpressionKind::Literal(ast::Literal::Null)
                if matches!(kind, Type::Optional(_)) =>
            {
                return Ok(Expression {
                    kind: ExpressionKind::Null,
                    value_type: kind.clone(),
                    range: None,
                    known_bool: None,
                    span: value.span,
                });
            }
            ast::ExpressionKind::Literal(ast::Literal::Number(text))
                if matches!(
                    scalar,
                    Type::Int | Type::Float | Type::Decimal | Type::ModelId(_)
                ) =>
            {
                let parse_type = if matches!(scalar, Type::ModelId(_)) {
                    &Type::Int
                } else {
                    scalar
                };
                let number = numeric::Number::parse(text, parse_type).map_err(|_| invalid())?;
                if matches!(scalar, Type::ModelId(_)) && number <= numeric::Number::Int(0) {
                    return Err(invalid());
                }
                ExpressionKind::Number(number)
            }
            ast::ExpressionKind::Unary(op, inner)
                if op == "-" && matches!(scalar, Type::Int | Type::Float | Type::Decimal) =>
            {
                let ast::ExpressionKind::Literal(ast::Literal::Number(number)) = &inner.kind else {
                    return Err(invalid());
                };
                ExpressionKind::Number(
                    numeric::Number::parse(&format!("-{number}"), scalar).map_err(|_| invalid())?,
                )
            }
            _ => {
                let path = value.path().ok_or_else(invalid)?;
                let (definition, variant) = self
                    .variant(&path, value.span.source, Some(scalar))
                    .ok_or_else(invalid)?;
                let Shape::Choice(variants) = &self.definitions[definition].shape else {
                    unreachable!()
                };
                if !variants[variant].fields.is_empty() || variants[variant].error {
                    return Err(invalid());
                }
                ExpressionKind::Variant(definition, variant, Vec::new())
            }
        };
        let range = match &node {
            ExpressionKind::Number(value) => Some(numeric::Range::point(*value)),
            _ => None,
        };
        let expression = Expression {
            kind: node,
            value_type: scalar.clone(),
            range,
            known_bool: None,
            span: value.span,
        };
        if kind != scalar {
            Ok(Expression {
                kind: ExpressionKind::Some(Box::new(expression)),
                value_type: kind.clone(),
                range,
                known_bool: None,
                span: value.span,
            })
        } else {
            Ok(expression)
        }
    }
}
