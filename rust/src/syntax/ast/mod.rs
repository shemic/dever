//! 普通定义与规则表的语法节点；名称和类型含义由检查器确定。

mod expression;

use crate::syntax::source::Span;
pub use expression::*;

#[derive(Clone, Debug)]
pub struct TypeRef {
    pub parameters: Vec<String>,
    pub name: String,
    pub handler: Option<Box<Handler>>,
    pub arguments: Vec<TypeRef>,
    pub nullable: bool,
    pub bounds: Vec<Bound>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Handler {
    pub inputs: Vec<Field>,
    pub outputs: Vec<Field>,
}

#[derive(Clone, Debug)]
pub struct Bound {
    pub operator: String,
    pub value: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub modifiers: Vec<(String, Option<Expression>)>,
    pub name: String,
    pub kind: TypeRef,
    pub private: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub display_name: Option<String>,
    pub name: String,
    pub fields: Vec<Field>,
    pub error: bool,
    pub label: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeBody {
    Record(Vec<Field>),
    Choice(Vec<Variant>),
}

#[derive(Clone, Debug)]
pub struct TypeDeclaration {
    pub display_name: Option<String>,
    pub global: bool,
    pub name: String,
    pub body: TypeBody,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Declaration {
    External {
        ecosystem: String,
        entry: String,
        files: Vec<String>,
        libraries: Vec<String>,
        capabilities: Vec<String>,
        span: Span,
    },
    Relation {
        name: String,
        target: String,
        span: Span,
    },
    Rest {
        model: String,
        span: Span,
    },
    Http(HttpEntry),
    Sql {
        name: String,
        inputs: Vec<Field>,
        outputs: Vec<Field>,
        value: Expression,
        span: Span,
    },
    Job(Job),
    Schedule {
        name: String,
        cron: String,
        target: String,
        span: Span,
    },
    Migration {
        name: String,
        steps: Vec<MigrationStep>,
        span: Span,
    },
    Seed {
        rows: Vec<Expression>,
        span: Span,
    },
    Index {
        unique: bool,
        fields: Vec<String>,
        span: Span,
    },
    Database {
        name: String,
        span: Span,
    },
    Type(TypeDeclaration),
    Function(Function),
    Constant(Constant),
    Setting(Field),
    AdapterSetting(TypeDeclaration),
    Command {
        long: bool,
        name: String,
        target: String,
        span: Span,
    },
}

impl Declaration {
    pub fn span(&self) -> Span {
        match self {
            Self::External { span, .. } => *span,
            Self::Relation { span, .. } => *span,
            Self::Rest { span, .. } => *span,
            Self::Http(value) => value.span,
            Self::Job(value) => value.span,
            Self::Schedule { span, .. } => *span,
            Self::Migration { span, .. } | Self::Sql { span, .. } => *span,
            Self::Seed { span, .. } => *span,
            Self::Index { span, .. } => *span,
            Self::Database { span, .. } => *span,
            Self::Type(value) => value.span,
            Self::Function(value) => value.span,
            Self::Constant(value) => value.span,
            Self::Setting(value) => value.span,
            Self::AdapterSetting(value) => value.span,
            Self::Command { span, .. } => *span,
        }
    }
    pub fn setting(&self) -> Option<Field> {
        match self {
            Self::Setting(field) => Some(field.clone()),
            Self::AdapterSetting(value) => Some(Field {
                modifiers: Vec::new(),
                name: "setting".into(),
                kind: TypeRef {
                    parameters: Vec::new(),
                    name: value.name.clone(),
                    handler: None,
                    arguments: Vec::new(),
                    nullable: false,
                    bounds: Vec::new(),
                    span: value.span,
                },
                private: true,
                span: value.span,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Function {
    pub block: bool,
    pub transaction: bool,
    pub name: String,
    pub inputs: Vec<Field>,
    pub outputs: Vec<Field>,
    pub recover: Option<String>,
    pub fails: Option<TypeRef>,
    pub body: Body,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Constant {
    pub name: String,
    pub kind: Option<TypeRef>,
    pub value: Expression,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Body {
    Worker {
        ecosystem: String,
        entry: String,
        files: Vec<String>,
        libraries: Vec<String>,
        capabilities: Vec<String>,
    },
    Command {
        entry: String,
        timeout_ms: u64,
        output_limit: usize,
    },
    Statements(Vec<Statement>),
    Rule(Rule),
    Flow(Vec<FlowStep>),
    Loop(Loop),
    // Port 声明与静态 handler 签名；绑定实现后直接调用，不生成合同占位函数。
    Contract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Calc,
    Rule,
    Loop,
    Flow,
    Model,
    Port,
    Check,
}

impl StepKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Calc => "calc",
            Self::Rule => "rule",
            Self::Loop => "loop",
            Self::Flow => "flow",
            Self::Model => "data",
            Self::Port => "port",
            Self::Check => "check",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FlowStep {
    pub parallel: Option<String>,
    pub statement: Statement,
    pub kind: Option<StepKind>,
    pub kind_span: Span,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aggregate {
    List,
    Group,
    Index,
    Fold,
    FoldUntil,
    Sum,
    Count,
    First,
    Min,
    Max,
    Any,
    All,
    Do,
}

impl Aggregate {
    pub fn name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Group => "group",
            Self::Index => "index",
            Self::Fold => "fold",
            Self::FoldUntil => "foldUntil",
            Self::Sum => "sum",
            Self::Count => "count",
            Self::First => "first",
            Self::Min => "min",
            Self::Max => "max",
            Self::Any => "any",
            Self::All => "all",
            Self::Do => "do",
        }
    }

    pub fn short_circuit(self) -> bool {
        matches!(self, Self::First | Self::Any | Self::All | Self::FoldUntil)
    }
}

#[derive(Clone, Debug)]
pub struct Loop {
    pub item: String,
    pub item_span: Span,
    pub source: Expression,
    pub parallel: Option<Box<Expression>>,
    pub filters: Vec<Expression>,
    pub take: bool,
    pub sort: bool,
    pub rows: Vec<LoopRow>,
}

#[derive(Clone, Debug)]
pub struct LoopRow {
    pub guard: Option<(Expression, bool)>,
    pub output: Option<String>,
    pub conditions: Vec<Condition>,
    pub take: Option<Expression>,
    pub sort: Option<Expression>,
    pub aggregate: Aggregate,
    pub value: Option<Expression>,
    pub fold: Option<Fold>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Fold {
    pub accumulator: String,
    pub span: Span,
    pub seed: Expression,
}

#[derive(Clone, Debug)]
pub enum Statement {
    Assign {
        target: Expression,
        kind: Option<TypeRef>,
        value: Expression,
        span: Span,
    },
    Check {
        condition: Expression,
        error: Expression,
        span: Span,
    },
    Action(Expression),
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<usize>,
    pub header: Vec<(String, Span)>,
    pub rows: Vec<RuleRow>,
}

#[derive(Clone, Debug)]
pub struct RuleRow {
    pub name: Option<(String, Span)>,
    pub conditions: Vec<Condition>,
    pub results: Vec<Option<Expression>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Condition {
    pub alternatives: Vec<Pattern>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Any,
    Other,
    Literal(Literal),
    Variant(String, Vec<String>),
    Range(Vec<Bound>),
}

#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    pub inputs: Vec<Field>,
    pub target: String,
    pub retries: i64,
    pub timeout_ms: i64,
    pub long: bool,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Public,
    Authenticated,
    Protected,
}

#[derive(Clone, Debug)]
pub struct HttpEntry {
    pub access: Access,
    pub long: bool,
    pub method: String,
    pub name: String,
    pub target: String,
    pub span: Span,
}

/// 源码顺序保留供格式化；执行阶段按 before/结构/after 分组。
#[derive(Clone, Debug)]
pub enum MigrationStep {
    Drop(String),
    Data { before: bool, value: Expression },
}
