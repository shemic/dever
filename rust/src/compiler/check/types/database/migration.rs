//! 迁移声明只检查静态合同，数据库变换由现有事务迁移器执行。
use super::*;
use crate::compiler::model::{ModelMigration, ModelStatement, SqlValue};

impl Types<'_> {
    pub(super) fn model_migration(
        &mut self,
        name: &str,
        steps: &[ast::MigrationStep],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let invalid = |message| Diagnostic::new("C014", message, span);
        let (_, record) = self
            .models
            .get(&self.modules[span.source].identity())
            .ok_or_else(|| invalid("migration requires a primary Model in the same file"))?;
        names::validate(name, Style::Value, span)?;
        let definition = &mut self.definitions[self.names[record]];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        let model = definition.model.as_mut().unwrap();
        if steps.is_empty() || model.migrations.iter().any(|m| m.name == name) {
            return Err(invalid(
                "migration requires a unique name and nonempty steps",
            ));
        }
        let mut migration = ModelMigration {
            name: name.into(),
            drops: Vec::new(),
            before: Vec::new(),
            after: Vec::new(),
        };
        for step in steps {
            match step {
                ast::MigrationStep::Drop(name) => {
                    names::validate(name, Style::Value, span)?;
                    if migration.drops.contains(name)
                        || fields.iter().any(|f| {
                            f.name == *name
                                || f.model.as_ref().and_then(|m| m.previous.as_ref()) == Some(name)
                        })
                    {
                        return Err(invalid(
                            "drop conflicts with a current column, rename or another drop",
                        ));
                    }
                    migration.drops.push(name.clone());
                }
                ast::MigrationStep::Data { before, value } => {
                    let statement = statement(value)?;
                    if *before {
                        migration.before.push(statement);
                    } else {
                        migration.after.push(statement);
                    }
                }
            }
        }
        model.migrations.push(migration);
        Ok(())
    }
}

fn statement(value: &ast::Expression) -> Result<ModelStatement, Diagnostic> {
    let invalid = |message| Diagnostic::new("C014", message, value.span);
    let ast::ExpressionKind::Map(entries) = &value.kind else {
        return Err(invalid(
            "migration data step requires sqlite, postgres and parameters fields",
        ));
    };
    let mut sqlite = None;
    let mut postgres = None;
    let mut parameters = None;
    for (key, value) in entries {
        let ast::ExpressionKind::Name(name) = &key.kind else {
            return Err(invalid("migration data fields must be static names"));
        };
        match (name.as_str(), &value.kind) {
            ("sqlite", ast::ExpressionKind::Literal(ast::Literal::Text(text)))
                if sqlite.is_none() =>
            {
                sqlite = Some(text.clone())
            }
            ("postgres", ast::ExpressionKind::Literal(ast::Literal::Text(text)))
                if postgres.is_none() =>
            {
                postgres = Some(text.clone())
            }
            ("parameters", ast::ExpressionKind::List(values)) if parameters.is_none() => {
                parameters = Some(
                    values
                        .iter()
                        .map(parameter)
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
            _ => {
                return Err(invalid(
                    "unknown, duplicate or invalid migration data field",
                ));
            }
        }
    }
    let (Some(sqlite), Some(postgres), Some(parameters)) = (sqlite, postgres, parameters) else {
        return Err(invalid(
            "migration data requires both dialects and an explicit parameters list",
        ));
    };
    for (text, postgres) in [(&sqlite, false), (&postgres, true)] {
        let statement = sql::parse(text, postgres, parameters.len(), value.span)?;
        if !matches!(
            statement,
            sqlparser::ast::Statement::Insert(_)
                | sqlparser::ast::Statement::Update(_)
                | sqlparser::ast::Statement::Delete(_)
        ) {
            return Err(invalid(
                "migration requires one INSERT, UPDATE or DELETE statement",
            ));
        }
    }
    Ok(ModelStatement {
        sqlite,
        postgres,
        parameters,
    })
}

fn parameter(value: &ast::Expression) -> Result<SqlValue, Diagnostic> {
    let invalid = || {
        Diagnostic::new(
            "C014",
            "migration parameters require Bool, Int, Text, null or exponent Float literals",
            value.span,
        )
    };
    let number = |text: &str| -> Result<SqlValue, Diagnostic> {
        let kind = if text.contains(['e', 'E']) {
            Type::Float
        } else {
            Type::Int
        };
        match numeric::Number::parse(text, &kind).map_err(|_| invalid())? {
            numeric::Number::Int(value) => Ok(SqlValue::Integer(value)),
            numeric::Number::Float(value) => Ok(SqlValue::Real(value)),
            numeric::Number::Decimal(_) => unreachable!("migration scalar kind"),
        }
    };
    match &value.kind {
        ast::ExpressionKind::Literal(literal) => match literal {
            ast::Literal::Null => Ok(SqlValue::Null),
            ast::Literal::Bool(value) => Ok(SqlValue::Bool(*value)),
            ast::Literal::Text(value) => Ok(SqlValue::Text(value.clone())),
            ast::Literal::Number(value) => number(value),
        },
        ast::ExpressionKind::Unary(op, value) if op == "-" => match &value.kind {
            ast::ExpressionKind::Literal(ast::Literal::Number(value)) => {
                number(&format!("-{value}"))
            }
            _ => Err(invalid()),
        },
        _ => Err(invalid()),
    }
}
