//! 具体表达式与局部值身份；赋值产生新版本，所有权分析不依赖源码名称计数。

use super::{
    ApiError, Condition, Definition, Failure, Field, Type,
    numeric::{Number, Range},
};
pub use crate::syntax::ast::Aggregate;
pub use crate::syntax::ast::StepKind;
use crate::syntax::source::Span;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Quotient,
    Remainder,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Negate,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOp {
    AdvanceClock,
    DrainJobs(bool),
    AssertRow(usize),
    Assert,
    AssertEq,
    Secret,
}

pub use super::builtin::{Builtin, Enqueue};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DatabaseOp {
    NotifyChange,
    WaitChange,
    Stream,
    Sql { index: usize, write: bool },
    CreateMany,
    Upsert(usize),
    Create,
    Get,
    First,
    Update(usize),
    UpdateOne,
    Delete(usize),
    Count { all: bool },
    Exists,
    List,
    Page { all: bool },
    PageItems,
    Cursor(Vec<(usize, bool)>),
}

impl DatabaseOp {
    pub(crate) fn builtin(name: &str) -> Option<Self> {
        Some(match name {
            "notifyChange" => Self::NotifyChange,
            "waitChange" => Self::WaitChange,
            "stream" => Self::Stream,
            "createMany" => Self::CreateMany,
            "upsert" => Self::Upsert(0),
            "create" => Self::Create,
            "get" => Self::Get,
            "first" => Self::First,
            "update" => Self::Update(0),
            "delete" => Self::Delete(0),
            "count" => Self::Count { all: false },
            "exists" => Self::Exists,
            "list" => Self::List,
            "page" => Self::Page { all: false },
            "cursor" => Self::Cursor(Vec::new()),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamOp {
    New,
    Ticks,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelOp {
    New,
    Send,
    Receive,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOp {
    Run(usize),
    Parallel(usize),
    Blocking(usize),
    Wait(usize),
    Stop(usize),
    Timeout { target: usize, fallback: usize },
    Race(usize),
    Group,
    GroupRun(usize),
    GroupWait,
    GroupStop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockOp {
    Now,
    Sleep,
    UnixMillis,
    MonotonicNanos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarOp {
    ParseDatetime,
    FormatDatetime,
    ParseDate,
    FormatDate,
    ParseTime,
    FormatTime,
    Duration,
    Add,
    Subtract,
    Difference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonOp {
    Kind,
    IsEmptyObject,
    Document,
    ElementValue,
    Encode,
    Decode(usize),
    FromText,
    ToText,
    AsText,
    AsInteger,
    Property,
    SetProperty,
    String,
    Integer,
    Boolean,
    Null,
    Array,
    Object,
    Parse,
    Stringify,
    DocumentProperty,
    Element,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub value_type: Type,
    pub range: Option<Range>,
    pub known_bool: Option<bool>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExpressionKind {
    Rule {
        selectors: Vec<Expression>,
        rows: Vec<RuleRow>,
    },
    Loop(Box<Loop>),
    Number(Number),
    Text(String),
    QuerySql {
        sqlite: String,
        postgres: String,
    },
    JsonLiteral {
        raw: String,
        values: usize,
        depth: usize,
    },
    Bool(bool),
    Null,
    ApiError(ApiError),
    Variable(usize),
    Setting(usize),
    Field(Box<Expression>, usize),
    Call(usize, Vec<Expression>),
    Builtin(Builtin, Vec<Expression>),
    Unary(Unary, Box<Expression>),
    Binary(Binary, Box<Expression>, Box<Expression>),
    Record(usize, Vec<(usize, Expression)>),
    Variant(usize, usize, Vec<Expression>),
    List(Vec<Expression>),
    Map {
        entries: Vec<(Expression, Expression)>,
        unique_keys: bool,
    },
    Some(Box<Expression>),
    DecimalFromInt(Box<Expression>),
    UpdateField(Box<Expression>, usize, Box<Expression>),
    Fail(Box<Expression>),
    Capture(Box<Capture>),
}

#[derive(Clone, Debug)]
pub struct Capture {
    pub call: Expression,
    pub definition: usize,
    pub success: usize,
    pub errors: Vec<(Failure, usize, bool)>,
}

pub struct Signature {
    pub name: String,
    pub source_name: String,
    pub label: String,
    pub inputs: Vec<Field>,
    pub outputs: Vec<Field>,
    pub span: Span,
}

pub struct Function {
    pub test_trace: bool,
    pub transaction: bool,
    pub effects: super::Effects,
    pub setting_references: Vec<(usize, Span)>,
    pub uses_settings: bool,
    pub adapter_setting: Option<usize>,
    pub constant_references: Vec<(usize, Span)>,
    pub signature: Signature,
    pub locals: Vec<Field>,
    pub body: Body,
    pub failures: BTreeSet<Failure>,
    pub failure_summary: super::FailureSummary,
    pub unknown_failures: bool,
}

pub enum Body {
    Dispatch(super::Dispatch),
    Contract,
    Statements {
        statements: Vec<Statement>,
        outputs: Vec<usize>,
        flow: Option<Vec<FlowStep>>,
    },
    Rule(Vec<RuleRow>),
    Loop(Box<Loop>),
}

pub struct Constant {
    pub name: String,
    pub value: Expression,
    pub span: Span,
    pub references: Vec<(usize, Span)>,
}

#[derive(Clone, Debug)]
pub struct Loop {
    pub source: LoopSource,
    pub parallel: Option<Expression>,
    pub item: usize,
    pub rows: Vec<LoopRow>,
}

#[derive(Clone, Debug)]
pub enum LoopSource {
    SyncStream(Expression),
    Stream(Expression),
    List(Expression),
    Bytes(Expression),
    Range(Expression, Expression),
    Walk {
        seed: Expression,
        state: usize,
        update: Expression,
        definition: usize,
    },
}

#[derive(Clone, Debug)]
pub struct LoopRow {
    pub output: Option<usize>,
    pub filters: Vec<LoopFilter>,
    pub take: Option<Expression>,
    pub sort: Vec<SortKey>,
    pub aggregate: Aggregate,
    pub value: Option<Expression>,
    /// group/index 收集来源元素；该隐式读取也参与最后使用与错误义务分析。
    pub element: Option<Expression>,
    pub fold: Option<Fold>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Fold {
    pub accumulator: usize,
    pub seed: Expression,
}

impl LoopRow {
    pub fn short_circuit(&self) -> bool {
        self.take.is_some() || self.aggregate.short_circuit()
    }

    pub fn takes_none(&self) -> bool {
        self.take.as_ref().is_some_and(|value| {
            value
                .range
                .is_some_and(|range| range.maximum == Number::Int(0))
        })
    }
}

#[derive(Clone, Debug)]
pub struct LoopFilter {
    pub value: Expression,
    pub condition: Condition,
    pub fact: Option<InputFact>,
    pub present: Option<PresentInput>,
    /// 变量直接解构；字段或调用结果需先保存，保证本行只求值一次。
    pub binding_source: Option<usize>,
    pub temporary: bool,
    pub bindings: Vec<Binding>,
}

#[derive(Clone, Debug)]
pub struct SortKey {
    pub value: Expression,
    pub descending: bool,
}

impl Loop {
    pub fn expressions(&self) -> impl Iterator<Item = &Expression> {
        let (first, second) = match &self.source {
            LoopSource::List(value)
            | LoopSource::Bytes(value)
            | LoopSource::Stream(value)
            | LoopSource::SyncStream(value) => (value, None),
            LoopSource::Range(start, end) => (start, Some(end)),
            LoopSource::Walk { seed, update, .. } => (seed, Some(update)),
        };
        std::iter::once(first)
            .chain(second)
            .chain(self.parallel.iter())
            .chain(self.rows.iter().flat_map(|row| {
                row.fold
                    .iter()
                    .map(|fold| &fold.seed)
                    .chain(row.take.iter())
                    .chain(
                        row.filters
                            .iter()
                            .map(|filter| &filter.value)
                            .chain(row.sort.iter().map(|key| &key.value))
                            .chain(row.value.as_ref()),
                    )
                    .chain(row.element.as_ref())
            }))
    }
}

/// 顺序流复用语句分析，仅保留阅读与诊断需要的行信息。
pub struct FlowStep {
    pub parallel: Option<String>,
    pub kind: StepKind,
    pub span: Span,
}

pub enum Statement {
    Assign {
        local: usize,
        value: Expression,
    },
    Check {
        condition: Expression,
        error: Expression,
    },
    NonNull {
        value: Expression,
        local: usize,
        error: Expression,
    },
    Action(Expression),
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub input: usize,
    pub field: usize,
    pub local: usize,
}

#[derive(Clone, Debug)]
pub struct PresentInput {
    pub input: usize,
    pub local: usize,
}

#[derive(Clone, Debug)]
pub struct RuleRow {
    pub name: Option<String>,
    pub conditions: Vec<Condition>,
    pub facts: Vec<InputFact>,
    pub bindings: Vec<Binding>,
    pub present: Vec<PresentInput>,
    pub results: Vec<Expression>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct InputFact {
    pub range: Option<Range>,
    pub boolean: Option<bool>,
    pub present: bool,
    pub absent: bool,
    pub variants: Option<BTreeSet<usize>>,
}

pub struct Command {
    pub tenant_components: Option<Vec<String>>,
    pub long: bool,
    pub name: String,
    pub function: usize,
    pub span: Span,
}

pub struct Setting {
    pub adapter: bool,
    pub name: String,
    pub component: String,
    pub domain: String,
    pub field: Field,
}

pub use crate::syntax::ast::Access as HttpAccess;

#[derive(Clone)]
pub struct HttpEntry {
    pub rest: Option<RestEntry>,
    pub tenant_model: Option<Span>,
    pub access: HttpAccess,
    pub long: bool,
    pub method: String,
    pub path: String,
    pub topic: String,
    pub component: String,
    pub domain: String,
    pub action: String,
    pub function: usize,
    pub span: Span,
}

#[derive(Clone)]
pub struct RestEntry {
    pub search: Option<(usize, usize)>,
    pub record: usize,
    pub detail: bool,
    pub owner: Option<(usize, bool)>,
}

impl HttpEntry {
    pub fn tenant_error(&self) -> String {
        format!(
            "{} {} requires authentication to access a tenant Model",
            self.method, self.path
        )
    }

    pub fn functions(&self) -> impl Iterator<Item = usize> {
        std::iter::once(self.function)
            .chain(self.rest.as_ref().and_then(|r| r.search.map(|(_, f)| f)))
    }
}

pub struct Program {
    pub testing: bool,
    pub http: Vec<HttpEntry>,
    pub jobs: Vec<super::Job>,
    pub settings: Vec<Setting>,
    pub definitions: Vec<Definition>,
    pub functions: Vec<Function>,
    pub commands: Vec<Command>,
    pub order: Vec<usize>,
    pub calls: Vec<Call>,
}

pub struct Call {
    pub caller: usize,
    pub target: usize,
    pub span: Span,
    pub site: Span,
    pub through_handler: bool,
    pub static_arguments: Vec<usize>,
}
