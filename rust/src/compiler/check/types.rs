//! 把类型引用解析为具体身份，数值范围只在这一层解析一次。

use crate::compiler::model::{self, Type, numeric};
use crate::compiler::project::Module;
use crate::syntax::names::{self, Style};
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::collections::{HashMap, HashSet};

mod access;
mod database;
mod declarations;
mod job;
mod structure;
mod walk;

pub struct Types<'a> {
    pub jobs: Vec<model::Job>,
    pub definitions: Vec<model::Definition>,
    pub error_types: Vec<bool>,
    names: HashMap<String, usize>,
    walks: HashMap<(Type, Type), usize>,
    related: HashMap<Type, usize>,
    pub(crate) models: HashMap<String, (usize, String)>,
    modules: &'a [Module],
}

impl<'a> Types<'a> {
    pub(super) fn module(&self, source: usize) -> &Module {
        &self.modules[source]
    }
    pub fn resolve(
        declarations: &[ast::Declaration],
        modules: &'a [Module],
    ) -> Result<Self, Diagnostic> {
        let (types, diagnostics) = Self::analyze(declarations, modules);
        if let Some(error) = diagnostics.into_iter().next() {
            return Err(error);
        }
        Ok(types)
    }

    pub fn analyze(
        declarations: &[ast::Declaration],
        modules: &'a [Module],
    ) -> (Self, Vec<Diagnostic>) {
        declarations::analyze(declarations, modules)
    }

    pub fn named(&self, name: &str, source: usize) -> Option<usize> {
        self.names
            .get(&self.modules[source].reference(name))
            .copied()
    }

    pub fn variant(
        &self,
        name: &str,
        source: usize,
        expected: Option<&Type>,
    ) -> Option<(usize, usize)> {
        let (definition, variant) = if let Some((type_name, variant)) = name.rsplit_once('.') {
            let definition = if type_name == "Walk" {
                let Type::Named(index) = expected? else {
                    return None;
                };
                self.walks
                    .values()
                    .any(|value| value == index)
                    .then_some(*index)?
            } else {
                self.named(type_name, source)?
            };
            (definition, variant)
        } else {
            let Type::Named(definition) = expected? else {
                return None;
            };
            (*definition, name)
        };
        let model::Shape::Choice(variants) = &self.definitions[definition].shape else {
            return None;
        };
        variants
            .iter()
            .position(|value| value.name == variant)
            .map(|variant| (definition, variant))
    }

    pub fn reference(&self, reference: &ast::TypeRef) -> Result<Type, Diagnostic> {
        if reference.handler.is_some() {
            return Err(Diagnostic::new(
                "C005",
                "handler is only allowed as a static input parameter",
                reference.span,
            ));
        }
        if let Some(argument) = reference
            .arguments
            .iter()
            .find(|argument| !argument.bounds.is_empty() || !argument.parameters.is_empty())
        {
            return Err(Diagnostic::new(
                "C005",
                "numeric constraints belong to a field or parameter",
                argument.span,
            ));
        }
        let arguments = reference
            .arguments
            .iter()
            .map(|value| self.reference(value))
            .collect::<Result<Vec<_>, _>>()?;
        let kind =
            match (reference.name.as_str(), arguments.as_slice()) {
                ("Upload", []) => Type::Upload,
                ("Bool", []) => Type::Bool,
                ("Int", []) => Type::Int,
                ("Float", []) => Type::Float,
                ("Decimal", []) => Type::Decimal,
                ("Text", []) => Type::Text,
                ("Bytes", []) => Type::Bytes,
                ("Json", []) => Type::Json,
                ("Secret", []) => Type::Secret,
                ("dever.system.File", []) => Type::File,
                ("dever.system.Socket", []) => Type::Socket,
                ("dever.system.Listener", []) => Type::Listener,
                ("dever.system.ClientTls", []) => Type::ClientTls,
                ("dever.system.ServerTls", []) => Type::ServerTls,
                ("dever.system.HttpClient", []) => Type::HttpClient,
                ("dever.system.HttpReply", []) => Type::HttpReply,
                ("dever.system.WebSocket", []) => Type::WebSocket,
                ("Uuid", []) => Type::Uuid,
                ("Id", []) => Type::Id,
                ("Duration", []) => Type::Duration,
                ("Time", []) => Type::Time,
                ("Date", []) => Type::Date,
                ("DateTime", []) => Type::DateTime,
                ("List", [item]) => Type::List(Box::new(item.clone())),
                ("Channel", [item]) => Type::Channel(Box::new(item.clone())),
                ("AsyncStream", [item]) => Type::AsyncStream(Box::new(item.clone())),
                ("Stream", [item]) => Type::Stream(Box::new(item.clone())),
                ("Map", [key, value]) => Type::Map(Box::new(key.clone()), Box::new(value.clone())),
                ("MapEntry", [key, value]) => {
                    Type::MapEntry(Box::new(key.clone()), Box::new(value.clone()))
                }
                ("Walk", [item, state]) => {
                    Type::Named(*self.walks.get(&(item.clone(), state.clone())).ok_or_else(
                        || Diagnostic::new("C004", "invalid Walk type arguments", reference.span),
                    )?)
                }
                ("Related", [item]) => Type::Named(*self.related.get(item).ok_or_else(|| {
                    Diagnostic::new("C004", "invalid Related type argument", reference.span)
                })?),
                (name, []) => {
                    if let Some(kind) = self.model_reference(reference)? {
                        return Ok(if reference.nullable {
                            Type::Optional(Box::new(kind))
                        } else {
                            kind
                        });
                    }
                    let identity = self.modules[reference.span.source].reference(name);
                    let index = self.names.get(&identity).copied().ok_or_else(|| {
                        Diagnostic::new("C004", format!("unknown type: {name}"), reference.span)
                    })?;
                    self.access(index, reference.span)?;
                    Type::Named(index)
                }
                _ => {
                    return Err(Diagnostic::new(
                        "C004",
                        format!("unknown type or invalid type arguments: {}", reference.name),
                        reference.span,
                    ));
                }
            };
        if reference.nullable {
            Ok(Type::Optional(Box::new(kind)))
        } else {
            Ok(kind)
        }
    }

    pub fn fields(&self, fields: &[ast::Field]) -> Result<Vec<model::Field>, Diagnostic> {
        self.resolve_fields(fields, false)
    }

    pub fn inputs(&self, fields: &[ast::Field]) -> Result<Vec<model::Field>, Diagnostic> {
        self.resolve_fields(fields, true)
    }

    fn resolve_fields(
        &self,
        fields: &[ast::Field],
        inputs: bool,
    ) -> Result<Vec<model::Field>, Diagnostic> {
        let mut names = HashSet::new();
        fields
            .iter()
            .map(|field| {
                names::validate(&field.name, Style::Value, field.span)?;
                if !names.insert(&field.name) {
                    return Err(Diagnostic::new(
                        "C001",
                        "duplicate field or parameter",
                        field.span,
                    ));
                }
                if inputs && let Some(column) = self.input_column(field)? {
                    return Ok(column);
                }
                let kind = self.reference(&field.kind)?;
                self.validate(&kind, field.span)?;
                let range = if field.kind.bounds.is_empty() {
                    None
                } else {
                    Some(range(&kind, &field.kind.bounds, field.span)?)
                };
                Ok(model::Field {
                    model: self.model_options(field, &kind)?,
                    name: field.name.clone(),
                    kind,
                    range,
                    private: field.private,
                    span: field.span,
                })
            })
            .collect()
    }
}

pub(super) fn range(
    kind: &Type,
    bounds: &[ast::Bound],
    span: Span,
) -> Result<numeric::Range, Diagnostic> {
    if !matches!(kind, Type::Int | Type::Decimal) {
        return Err(Diagnostic::new(
            "C005",
            "numeric ranges require Int or Decimal",
            span,
        ));
    }
    let bounds = bounds
        .iter()
        .map(|bound| {
            let value = numeric::Number::parse(&bound.value, kind)
                .map_err(|message| Diagnostic::new("C008", message, bound.span))?;
            Ok(numeric::Bound {
                operator: bound.operator.clone(),
                value,
            })
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    numeric::Range::bounds(kind, &bounds)
        .ok_or_else(|| Diagnostic::new("C008", "numeric range is empty", span))
}
