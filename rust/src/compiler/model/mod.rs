//! 具体类型、已绑定调用与来源；语法文本不会成为运行时规则对象。

mod control;
mod port;
pub use port::*;
mod standard;
pub use standard::StandardOp;
mod effects;
pub use effects::*;
mod builtin;
pub mod numeric;
pub mod program;
pub use program::*;
mod failure;
pub use failure::*;
mod ownership;
pub use ownership::*;

use crate::syntax::source::Span;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Unit,
    Never,
    Null,
    ApiError,
    Outputs(usize),
    Task(usize),
    Group(Vec<usize>),
    Channel(Box<Type>),
    AsyncStream(Box<Type>),
    Stream(Box<Type>),
    Upload,
    File,
    Socket,
    Listener,
    ClientTls,
    ServerTls,
    HttpClient,
    HttpReply,
    WebSocket,
    Bool,
    Int,
    Float,
    Decimal,
    Text,
    Bytes,
    Json,
    Secret,
    Uuid,
    Id,
    ModelId(usize),
    DateTime,
    Date,
    Time,
    Duration,
    Optional(Box<Type>),
    List(Box<Type>),
    Map(Box<Type>, Box<Type>),
    MapEntry(Box<Type>, Box<Type>),
    Named(usize),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub model: Option<Box<ModelField>>,
    pub name: String,
    pub kind: Type,
    pub range: Option<numeric::Range>,
    pub private: bool,
    pub span: Span,
}

impl Field {
    pub fn text_normalization(&self) -> Option<TextMode> {
        let kind = match &self.kind {
            Type::Optional(inner) => inner.as_ref(),
            kind => kind,
        };
        let mode = self.model.as_ref().map_or(TextMode::Trim, |m| m.text);
        (*kind == Type::Text && mode != TextMode::Raw).then_some(mode)
    }

    pub fn has_local_reference(&self) -> bool {
        self.model
            .as_ref()
            .is_none_or(|m| m.owner.is_none() && !m.external)
    }

    pub fn input_contract(&self) -> Option<&ModelField> {
        self.model.as_deref().filter(|column| column.input_contract)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ModelField {
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub input_contract: bool,
    pub create: Option<crate::syntax::ast::Expression>,
    pub replace: Option<crate::syntax::ast::Expression>,
    pub search: Option<crate::syntax::ast::Expression>,
    pub owner: Option<bool>,
    pub external: bool,
    pub previous: Option<String>,
    pub decimal: Option<(u32, u32)>,
    pub default: Option<Expression>,
    pub length: Option<(usize, usize)>,
    pub index: bool,
    pub unique: bool,
    pub generated: bool,
    pub text: TextMode,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextMode {
    #[default]
    Trim,
    Raw,
    Lower,
    Upper,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub display_name: Option<String>,
    pub name: String,
    pub fields: Vec<Field>,
    pub error: bool,
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Shape {
    Record(Vec<Field>),
    Choice(Vec<Variant>),
}

#[derive(Clone, Debug)]
pub struct Model {
    pub display_name: Option<String>,
    pub columns: usize,
    pub relations: Vec<Relation>,
    pub sql: Vec<ModelSql>,
    pub migrations: Vec<ModelMigration>,
    pub seeds: Vec<Seed>,
    pub database: String,
    pub global: bool,
    pub indexes: Vec<ModelIndex>,
    pub order: usize,
}

#[derive(Clone, Debug)]
pub struct Relation {
    pub field: usize,
    pub target: usize,
    pub key: usize,
    pub many: bool,
}

#[derive(Clone, Debug)]
pub struct ModelMigration {
    pub name: String,
    pub drops: Vec<String>,
    pub before: Vec<ModelStatement>,
    pub after: Vec<ModelStatement>,
}

#[derive(Clone, Debug)]
pub struct ModelStatement {
    pub sqlite: String,
    pub postgres: String,
    pub parameters: Vec<SqlValue>,
}

#[derive(Clone, Debug)]
pub enum SqlValue {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    Text(String),
}

#[derive(Clone, Debug)]
pub struct Seed {
    pub values: Vec<(usize, Expression)>,
    pub key: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct ModelIndex {
    pub unique: bool,
    pub fields: Vec<usize>,
}

pub(crate) fn projection(fields: &[Field]) -> String {
    use std::fmt::Write;
    let mut columns = String::new();
    for field in fields {
        if !columns.is_empty() {
            columns.push(',');
        }
        let name = &field.name;
        if field.model.as_ref().is_some_and(|m| m.decimal.is_some()) {
            write!(columns, r#"CAST("{name}" AS TEXT)"#)
        } else {
            write!(columns, r#""{name}""#)
        }
        .expect("writing SQL to String");
    }
    columns
}

impl Definition {
    pub fn columns(&self) -> &[Field] {
        let Shape::Record(fields) = &self.shape else {
            unreachable!()
        };
        &fields[..self.model.as_ref().map_or(fields.len(), |m| m.columns)]
    }
    pub fn table(&self) -> String {
        let namespace = self.name.rsplit_once('.').unwrap().0;
        namespace
            .split('.')
            .enumerate()
            .filter_map(|(index, part)| (index != 2).then_some(part))
            .collect::<Vec<_>>()
            .join("_")
    }
}

#[derive(Clone, Debug)]
pub struct Definition {
    pub related: bool,
    pub model: Option<Model>,
    pub name: String,
    pub shape: Shape,
    /// 内建类型没有用户源码位置。
    pub span: Option<Span>,
}

pub const COLLECTION_ERROR: usize = 0;
pub const COLLECTION_ERROR_NAME: &str = "dever.collection.app.Error";

#[derive(Clone, Debug)]
pub struct Condition {
    pub alternatives: Vec<Pattern>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Any,
    Other,
    Null,
    Bool(bool),
    Text(String),
    Number(numeric::Number),
    Range(numeric::Range),
    Variant(usize, Vec<String>),
}

impl Field {
    pub fn guaranteed_range(&self) -> Option<numeric::Range> {
        self.range.or_else(|| {
            matches!(self.kind, Type::Int | Type::Decimal).then(|| numeric::Range::full(&self.kind))
        })
    }
}

/// 敏感性随容器和名义类型传递；不能用包一层 record/choice 绕过比较与输出限制。
pub fn sensitive<'a>(
    kind: &'a Type,
    definitions: &'a [Definition],
    outputs: impl Fn(usize) -> &'a [Field],
) -> bool {
    contains_type(kind, definitions, outputs, |kind| *kind == Type::Secret)
}

pub fn resource<'a>(
    kind: &'a Type,
    definitions: &'a [Definition],
    outputs: impl Fn(usize) -> &'a [Field],
) -> bool {
    contains_type(kind, definitions, outputs, |kind| {
        matches!(
            kind,
            Type::Channel(_)
                | Type::AsyncStream(_)
                | Type::Stream(_)
                | Type::Upload
                | Type::File
                | Type::Socket
                | Type::Listener
                | Type::ClientTls
                | Type::ServerTls
                | Type::HttpClient
                | Type::HttpReply
                | Type::WebSocket
        )
    })
}

pub fn transferable<'a>(
    kind: &'a Type,
    definitions: &'a [Definition],
    outputs: impl Fn(usize) -> &'a [Field],
) -> bool {
    !contains_type(kind, definitions, outputs, |kind| {
        matches!(kind, Type::Stream(_))
    })
}

fn contains_type<'a>(
    kind: &'a Type,
    definitions: &'a [Definition],
    outputs: impl Fn(usize) -> &'a [Field],
    matches: impl Fn(&Type) -> bool,
) -> bool {
    let mut pending = vec![kind];
    let mut seen = std::collections::HashSet::new();
    while let Some(kind) = pending.pop() {
        if matches(kind) {
            return true;
        }
        match kind {
            Type::List(inner)
            | Type::Optional(inner)
            | Type::Channel(inner)
            | Type::AsyncStream(inner)
            | Type::Stream(inner) => pending.push(inner),
            Type::Map(key, value) | Type::MapEntry(key, value) => {
                pending.extend([key.as_ref(), value.as_ref()])
            }
            Type::Named(index) if seen.insert(*index) => match &definitions[*index].shape {
                Shape::Record(fields) => pending.extend(fields.iter().map(|field| &field.kind)),
                Shape::Choice(variants) => pending.extend(
                    variants
                        .iter()
                        .flat_map(|variant| variant.fields.iter().map(|field| &field.kind)),
                ),
            },
            Type::Outputs(index) => pending.extend(outputs(*index).iter().map(|field| &field.kind)),
            _ => {}
        }
    }
    false
}

impl Program {
    pub fn databases(&self) -> Vec<&str> {
        self.definitions
            .iter()
            .filter_map(|definition| {
                definition
                    .model
                    .as_ref()
                    .map(|model| model.database.as_str())
            })
            .chain(self.jobs.iter().map(|job| job.database.as_str()))
            .chain((self.authorization() || self.stages_files()).then_some("default"))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn protected_http(&self) -> bool {
        self.http
            .iter()
            .any(|entry| entry.access == HttpAccess::Protected)
    }
    pub fn authorization(&self) -> bool {
        self.protected_http() || self.functions.iter().any(|f| f.effects.authorization)
    }
    pub fn database_operations(&self) -> bool {
        self.protected_http()
            || !self.jobs.is_empty()
            || self.functions.iter().any(|f| f.effects.database)
    }
    pub fn database_setup(&self, web: bool) -> bool {
        self.database_operations()
            || ((web || !self.http.is_empty())
                && self.definitions.iter().any(|d| d.model.is_some()))
    }

    pub fn has_config(&self) -> bool {
        !self.http.is_empty()
            || !self.settings.is_empty()
            || self.database_operations()
            || self
                .functions
                .iter()
                .any(|f| matches!(f.body, Body::Dispatch(_)))
    }
    pub fn uses_database(&self) -> bool {
        self.uses_type(|kind| matches!(kind, Type::ModelId(_)))
    }

    pub fn uses_network(&self) -> bool {
        self.functions
            .iter()
            .any(|function| function.effects.network)
            || self.uses_type(|kind| matches!(kind, Type::Socket | Type::Listener))
    }

    pub fn uses_tls(&self) -> bool {
        self.uses_type(|kind| matches!(kind, Type::ClientTls | Type::ServerTls))
    }

    pub fn stages_files(&self) -> bool {
        self.functions.iter().any(|f| f.effects.staged_files)
    }

    pub fn uses_upload(&self) -> bool {
        self.uses_type(|kind| *kind == Type::Upload)
    }
    pub fn uses_http(&self) -> bool {
        self.uses_type(|kind| matches!(kind, Type::HttpClient | Type::HttpReply | Type::WebSocket))
            || self
                .definitions
                .iter()
                .any(|definition| definition.name.starts_with("dever.http."))
    }

    fn uses_type(&self, predicate: impl Fn(&Type) -> bool + Copy) -> bool {
        let contains = |kind: &Type| {
            contains_type(
                kind,
                &self.definitions,
                |index| &self.functions[index].signature.outputs,
                predicate,
            )
        };
        self.functions.iter().any(|function| {
            function.locals.iter().any(|local| contains(&local.kind))
                || function
                    .signature
                    .outputs
                    .iter()
                    .any(|field| contains(&field.kind))
        }) || (0..self.definitions.len()).any(|index| contains(&Type::Named(index)))
    }

    pub fn comparable(&self, kind: &Type) -> bool {
        !self.sensitive(kind)
            && !resource(kind, &self.definitions, |index| {
                &self.functions[index].signature.outputs
            })
    }
    pub fn sensitive(&self, kind: &Type) -> bool {
        sensitive(kind, &self.definitions, |index| {
            &self.functions[index].signature.outputs
        })
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub cron: Option<String>,
    pub name: String,
    pub target: String,
    pub inputs: Vec<Field>,
    pub database: String,
    pub retries: i64,
    pub timeout_ms: i64,
    pub long: bool,
    pub span: Span,
}

/// 具名查询持有双方言原文及已检查的具体记录合同。
#[derive(Clone, Debug)]
pub struct ModelSql {
    pub name: String,
    pub span: Span,
    pub inputs: Vec<Field>,
    pub output: Type,
    pub record: usize,
    pub sqlite: String,
    pub postgres: String,
    pub readonly: bool,
    pub dependencies: Vec<usize>,
}
