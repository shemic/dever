//! Model 同名记录提供生成字段、名义 ID 和分页类型。
use super::*;
mod constraints;
mod fields;
mod initialization;
mod migration;
mod native;
mod relation;
mod sql;
use crate::compiler::{
    model::{Definition, Field, Shape},
    project::Role,
};

pub(super) fn models(
    declarations: &[&ast::TypeDeclaration],
    modules: &[Module],
) -> HashMap<String, (usize, String)> {
    declarations
        .iter()
        .filter_map(|declaration| {
            let module = &modules[declaration.span.source];
            if module.role != Role::Model {
                return None;
            }
            let name = module
                .topic
                .as_deref()
                .unwrap_or(&module.domain)
                .split('_')
                .flat_map(|part| {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .into_iter()
                        .flat_map(char::to_uppercase)
                        .chain(chars)
                })
                .collect::<String>();
            (declaration.name == name && matches!(declaration.body, ast::TypeBody::Record(_))).then(
                || {
                    (
                        module.identity(),
                        (declaration.span.source, module.qualify(&name)),
                    )
                },
            )
        })
        .collect()
}

impl Types<'_> {
    pub(super) fn model_bindings(
        &mut self,
        declarations: &[ast::Declaration],
        modules: &[Module],
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let mut bindings = HashMap::new();
        for declaration in declarations {
            if let ast::Declaration::Database { name, span } = declaration {
                if name == "create" {
                    diagnostics.push(Diagnostic::new(
                        "C001",
                        "database name create is reserved by database.create",
                        *span,
                    ));
                    continue;
                }
                if modules[span.source].role == Role::Api {
                    continue;
                }
                if modules[span.source].role != Role::Model {
                    diagnostics.push(Diagnostic::new(
                        "C003",
                        "database binding belongs in Model",
                        *span,
                    ));
                } else if let Err(error) = names::validate(name, Style::Value, *span) {
                    diagnostics.push(error);
                } else if bindings.insert(span.source, name).is_some() {
                    diagnostics.push(Diagnostic::new("C001", "duplicate database binding", *span));
                }
            }
        }
        let mut tables = HashMap::new();
        for declaration in declarations {
            let ast::Declaration::Type(declaration) = declaration else {
                continue;
            };
            let module = &modules[declaration.span.source];
            let name = module.qualify(&declaration.name);
            let primary = self
                .models
                .get(&module.identity())
                .is_some_and(|(_, record)| *record == name);
            if declaration.display_name.is_some() && !primary {
                diagnostics.push(Diagnostic::new(
                    "C003",
                    "table name requires a persistent record",
                    declaration.span,
                ));
            }
            if declaration.global && !primary {
                diagnostics.push(Diagnostic::new(
                    "C003",
                    "global requires the primary Model record",
                    declaration.span,
                ));
            }
            if primary {
                let index = self.names[&name];
                let database = bindings
                    .get(&declaration.span.source)
                    .map_or("default", |name| name.as_str());
                let table = self.definitions[index].table();
                let first = tables
                    .entry((database, table.clone()))
                    .or_insert(declaration.span);
                if first.source != declaration.span.source {
                    let mut error = Diagnostic::new(
                        "C001",
                        format!("duplicate physical table {table} in database {database}"),
                        declaration.span,
                    );
                    error
                        .related
                        .push((*first, "first Model using this table".into()));
                    diagnostics.push(error);
                }
                self.definitions[index].model = Some(model::Model {
                    display_name: declaration.display_name.clone(),
                    columns: match &self.definitions[index].shape {
                        Shape::Record(fields) => fields.len(),
                        _ => unreachable!(),
                    },
                    relations: Vec::new(),
                    migrations: Vec::new(),
                    sql: Vec::new(),
                    seeds: Vec::new(),
                    indexes: Vec::new(),
                    order: 0,
                    database: database.into(),
                    global: declaration.global,
                });
            }
        }
        for declaration in declarations {
            if let ast::Declaration::Database { span, .. } = declaration
                && modules[span.source].role != Role::Api
                && !self
                    .models
                    .values()
                    .any(|(source, _)| *source == span.source)
            {
                diagnostics.push(Diagnostic::new(
                    "C005",
                    "database binding requires a primary Model in the same file",
                    *span,
                ));
            }
        }
        diagnostics
    }

    pub(super) fn input_column(&self, arg: &ast::Field) -> Result<Option<Field>, Diagnostic> {
        let mut parts = arg.kind.name.split('.');
        if parts.next() != Some("data") && parts.nth(1) != Some("data") {
            return Ok(None);
        }
        let identity = self.modules[arg.span.source].reference(&arg.kind.name);
        let Some((owner, name)) = identity.rsplit_once('.') else {
            return Ok(None);
        };
        let Some((_, record)) = self.models.get(owner) else {
            return Ok(None);
        };
        if name == "id" {
            return Ok(None);
        }
        let record = self.names[record];
        let Some(column) = self.definitions[record]
            .columns()
            .iter()
            .find(|f| f.name == name)
        else {
            return Ok(None);
        };
        self.access(record, arg.span)?;
        self.field_access(record, column, arg.span)?;
        if column.kind != Type::Text
            || arg.kind.nullable
            || !arg.kind.arguments.is_empty()
            || !arg.kind.parameters.is_empty()
            || !arg.kind.bounds.is_empty()
            || !arg.modifiers.is_empty()
        {
            return Err(Diagnostic::new(
                "C005",
                "input field references require a non-null Text column without new constraints",
                arg.span,
            ));
        }
        let mut options = model::ModelField {
            input_contract: true,
            ..Default::default()
        };
        if let Some(source) = &column.model {
            options.text = source.text;
            options.length = source.length;
        }
        Ok(Some(Field {
            name: arg.name.clone(),
            span: arg.span,
            private: arg.private,
            kind: Type::Text,
            range: None,
            model: Some(Box::new(options)),
        }))
    }

    pub(super) fn model_reference(
        &self,
        reference: &ast::TypeRef,
    ) -> Result<Option<Type>, Diagnostic> {
        let identity = self.modules[reference.span.source].reference(&reference.name);
        let Some((owner, field)) = identity.rsplit_once('.') else {
            return Ok(None);
        };
        if field != "id" {
            return Ok(None);
        }
        let Some((source, _)) = self.models.get(owner) else {
            return Ok(None);
        };
        if !self.modules[reference.span.source].can_use_type(&self.modules[*source]) {
            return Err(Diagnostic::new(
                "C006",
                "application role cannot access this Model ID",
                reference.span,
            ));
        }
        Ok(Some(Type::ModelId(*source)))
    }

    pub(super) fn model_fields(
        &self,
        declaration: &ast::TypeDeclaration,
        fields: &[ast::Field],
    ) -> Result<Vec<Field>, Diagnostic> {
        let module = &self.modules[declaration.span.source];
        let mut result = self.fields(fields)?;
        if self
            .models
            .get(&module.identity())
            .is_none_or(|(_, name)| *name != module.qualify(&declaration.name))
        {
            return Ok(result);
        }
        if let Some(field) = fields
            .iter()
            .find(|field| matches!(field.name.as_str(), "id" | "created_at"))
        {
            return Err(Diagnostic::new(
                "C014",
                "id and created_at are generated Model fields",
                field.span,
            ));
        }
        for field in &result {
            self.model_storage(&field.kind, field.span)?;
            if let Some(default) = field.model.as_ref().and_then(|m| m.default.as_ref()) {
                self.validate_model_value(default, field)?;
            }
        }
        result.splice(
            0..0,
            [
                ("id", Type::ModelId(declaration.span.source)),
                ("created_at", Type::DateTime),
            ]
            .into_iter()
            .map(|(name, kind)| Field {
                model: None,
                name: name.into(),
                kind,
                range: None,
                private: false,
                span: declaration.span,
            }),
        );
        Ok(result)
    }

    fn model_storage(&self, kind: &Type, span: Span) -> Result<(), Diagnostic> {
        match kind {
            Type::Json
            | Type::Decimal
            | Type::Bool
            | Type::Int
            | Type::Float
            | Type::Text
            | Type::Bytes
            | Type::ModelId(_)
            | Type::DateTime
            | Type::Date
            | Type::Time
            | Type::Uuid
            | Type::Id => Ok(()),
            Type::Optional(inner) => self.model_storage(inner, span),
            Type::Named(index) if matches!(&self.definitions[*index].shape, Shape::Choice(v) if v.iter().all(|v| v.fields.is_empty() && !v.error)) => {
                Ok(())
            }
            _ => Err(Diagnostic::new(
                "C005",
                "unsupported Model storage field",
                span,
            )),
        }
    }

    pub(super) fn model_pages(&mut self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        // 固定声明顺序，避免 HashMap 迭代改变生成类型身份。
        let mut models = self.models.iter().collect::<Vec<_>>();
        models.sort_by_key(|(_, (source, _))| *source);
        for (owner, (_, record)) in models {
            let Some(&definition) = self.names.get(record) else {
                continue;
            };
            let span = self.definitions[definition].span.unwrap();
            for (suffix, fields) in [
                (
                    "Page",
                    vec![
                        ("items", Type::List(Box::new(Type::Named(definition)))),
                        ("page", Type::Int),
                        ("size", Type::Int),
                        ("total", Type::Int),
                        ("pages", Type::Int),
                    ],
                ),
                (
                    "Cursor",
                    vec![
                        ("items", Type::List(Box::new(Type::Named(definition)))),
                        ("next", Type::Optional(Box::new(Type::Named(definition)))),
                        ("has_more", Type::Bool),
                    ],
                ),
            ] {
                let name = format!("{owner}.{suffix}");
                if self.names.contains_key(&name) {
                    diagnostics.push(Diagnostic::new(
                        "C001",
                        format!("{suffix} is generated for this Model"),
                        span,
                    ));
                    continue;
                }
                let fields = fields
                    .into_iter()
                    .map(|(name, kind)| Field {
                        model: None,
                        name: name.into(),
                        kind,
                        range: None,
                        private: false,
                        span,
                    })
                    .collect();
                self.names.insert(name.clone(), self.definitions.len());
                self.definitions.push(Definition {
                    related: false,
                    model: None,
                    name,
                    shape: Shape::Record(fields),
                    span: Some(span),
                });
                self.error_types.push(false);
            }
        }
        diagnostics
    }
}
